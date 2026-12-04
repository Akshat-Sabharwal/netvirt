//! One opt-in capture point, with bounded in-memory history across capture sessions.
use crate::model::Scope;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::{
    collections::VecDeque,
    io::{self, BufReader, Read},
    net::{Ipv4Addr, Ipv6Addr},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
    thread::{self, JoinHandle},
};

// Interactive capture and the recording view each get half of the packet cache.
const CACHE_BYTES: usize = 512 * 1024 * 1024;
const SNAPLEN: usize = 262_144;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Endpoint {
    pub namespace: String,
    pub interface: String,
}

#[derive(Clone)]
pub(super) struct Source {
    pub observed: Endpoint,
    pub peer: Option<Endpoint>,
    pub process_namespace: bool,
    pub ifindex: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Direction {
    In,
    Out,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Packet {
    pub id: u64,
    pub timestamp_utc: String,
    pub unix_seconds: u32,
    pub nanoseconds: u32,
    pub direction: Direction,
    pub observed: Endpoint,
    pub observed_ifindex: i64,
    pub observed_process_namespace: bool,
    pub sending_endpoint: Option<Endpoint>,
    pub receiving_endpoint: Option<Endpoint>,
    pub veth_peer_inferred: bool,
    pub link_type: u16,
    pub original_length: u32,
    pub captured_length: usize,
    pub metadata: Metadata,
    #[serde(
        rename = "frame_hex",
        serialize_with = "serialize_hex",
        deserialize_with = "deserialize_hex"
    )]
    bytes: Vec<u8>,
}

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Metadata {
    pub protocol: std::borrow::Cow<'static, str>,
    pub ethertype: Option<u16>,
    pub vlan_ids: Vec<u16>,
    pub source_mac: Option<String>,
    pub destination_mac: Option<String>,
    pub source_ip: Option<String>,
    pub destination_ip: Option<String>,
    pub ip_protocol: Option<u8>,
    pub hop_limit: Option<u8>,
    pub ip_traffic_class: Option<u8>,
    pub ipv4_id: Option<u16>,
    pub source_port: Option<u16>,
    pub destination_port: Option<u16>,
    pub tcp_flags: Option<u16>,
    pub tcp_sequence: Option<u32>,
    pub tcp_acknowledgment: Option<u32>,
    pub tcp_window: Option<u16>,
    pub udp_length: Option<u16>,
    pub icmp_type: Option<u8>,
    pub icmp_code: Option<u8>,
    pub arp_operation: Option<u16>,
}

impl Packet {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    fn heap_bytes(&self) -> usize {
        let endpoints = [
            Some(&self.observed),
            self.sending_endpoint.as_ref(),
            self.receiving_endpoint.as_ref(),
        ];
        let endpoint_bytes: usize = endpoints
            .into_iter()
            .flatten()
            .map(|end| end.namespace.capacity() + end.interface.capacity())
            .sum();
        let meta = &self.metadata;
        let address_bytes: usize = [
            &meta.source_mac,
            &meta.destination_mac,
            &meta.source_ip,
            &meta.destination_ip,
        ]
        .into_iter()
        .flatten()
        .map(String::capacity)
        .sum();
        self.bytes.capacity()
            + self.timestamp_utc.capacity()
            + endpoint_bytes
            + address_bytes
            + meta.vlan_ids.capacity() * size_of::<u16>()
            + meta.protocol.len()
    }
}

#[cfg(test)]
pub(super) fn test_packet(bytes: Vec<u8>) -> Packet {
    Packet {
        id: 0,
        timestamp_utc: "2024-01-01T00:00:00.000000000Z".into(),
        unix_seconds: 1_704_067_200,
        nanoseconds: 0,
        direction: Direction::In,
        observed: Endpoint {
            namespace: "lab".into(),
            interface: "veth0".into(),
        },
        observed_ifindex: 2,
        observed_process_namespace: false,
        sending_endpoint: None,
        receiving_endpoint: None,
        veth_peer_inferred: false,
        link_type: 1,
        original_length: bytes.len() as u32,
        captured_length: bytes.len(),
        metadata: Metadata::default(),
        bytes,
    }
}

fn timestamp(seconds: u32, nanoseconds: u32) -> String {
    let seconds = seconds as libc::time_t;
    let mut utc: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::gmtime_r(&seconds, &mut utc) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{nanoseconds:09}Z",
        utc.tm_year + 1900,
        utc.tm_mon + 1,
        utc.tm_mday,
        utc.tm_hour,
        utc.tm_min,
        utc.tm_sec
    )
}

fn serialize_hex<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(HEX[(byte >> 4) as usize] as char);
        hex.push(HEX[(byte & 15) as usize] as char);
    }
    serializer.serialize_str(&hex)
}

fn deserialize_hex<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
    let hex = String::deserialize(deserializer)?;
    if hex.len() % 2 != 0 || hex.len() > SNAPLEN * 2 || !hex.is_ascii() {
        return Err(serde::de::Error::custom("invalid frame length"));
    }
    (0..hex.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&hex[index..index + 2], 16).map_err(serde::de::Error::custom)
        })
        .collect()
}

fn decode(link: u16, frame: &[u8]) -> Metadata {
    let mut m = Metadata {
        protocol: "Unknown".into(),
        ..Metadata::default()
    };
    let (mut kind, mut start) = match link {
        1 if frame.len() >= 14 => {
            let mac = |bytes: &[u8]| {
                bytes
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<Vec<_>>()
                    .join(":")
            };
            m.protocol = "Ethernet".into();
            m.destination_mac = Some(mac(&frame[..6]));
            m.source_mac = Some(mac(&frame[6..12]));
            (u16::from_be_bytes([frame[12], frame[13]]), 14)
        }
        101 => (
            match frame.first().map(|byte| byte >> 4) {
                Some(4) => 0x0800,
                Some(6) => 0x86dd,
                _ => 0,
            },
            0,
        ),
        228 => (0x0800, 0),
        229 => (0x86dd, 0),
        113 if frame.len() >= 16 => (u16::from_be_bytes([frame[14], frame[15]]), 16),
        276 if frame.len() >= 20 => (u16::from_be_bytes([frame[0], frame[1]]), 20),
        _ => return m,
    };
    while matches!(kind, 0x8100 | 0x88a8 | 0x9100) {
        let Some(tag) = frame.get(start..start + 4) else {
            return m;
        };
        m.vlan_ids
            .push(u16::from_be_bytes([tag[0], tag[1]]) & 0x0fff);
        kind = u16::from_be_bytes([tag[2], tag[3]]);
        start += 4;
    }
    m.ethertype = Some(kind);
    let ip = &frame[start..];
    let (mut proto, mut offset) = match kind {
        0x0800 if ip.len() >= 20 && ip[0] >> 4 == 4 => {
            m.protocol = "IPv4".into();
            m.source_ip = Some(Ipv4Addr::new(ip[12], ip[13], ip[14], ip[15]).to_string());
            m.destination_ip = Some(Ipv4Addr::new(ip[16], ip[17], ip[18], ip[19]).to_string());
            m.hop_limit = Some(ip[8]);
            m.ip_traffic_class = Some(ip[1]);
            m.ipv4_id = Some(u16::from_be_bytes([ip[4], ip[5]]));
            m.ip_protocol = Some(ip[9]);
            let offset = usize::from(ip[0] & 15) * 4;
            if offset < 20 || (u16::from_be_bytes([ip[6], ip[7]]) & 0x1fff) != 0 {
                return m;
            }
            (ip[9], offset)
        }
        0x86dd if ip.len() >= 40 && ip[0] >> 4 == 6 => {
            m.protocol = "IPv6".into();
            let address =
                |bytes: &[u8]| Ipv6Addr::from(<[u8; 16]>::try_from(bytes).unwrap()).to_string();
            m.source_ip = Some(address(&ip[8..24]));
            m.destination_ip = Some(address(&ip[24..40]));
            m.hop_limit = Some(ip[7]);
            m.ip_traffic_class = Some((ip[0] << 4) | (ip[1] >> 4));
            (ip[6], 40)
        }
        0x0806 => {
            m.protocol = "ARP".into();
            if let Some(arp) = ip.get(..8) {
                m.arp_operation = Some(u16::from_be_bytes([arp[6], arp[7]]));
                if arp[2..6] == [0x08, 0x00, 6, 4] && ip.len() >= 28 {
                    m.source_ip = Some(Ipv4Addr::new(ip[14], ip[15], ip[16], ip[17]).to_string());
                    m.destination_ip =
                        Some(Ipv4Addr::new(ip[24], ip[25], ip[26], ip[27]).to_string());
                }
            }
            return m;
        }
        _ => return m,
    };
    if kind == 0x86dd {
        while matches!(proto, 0 | 43 | 44 | 51 | 60) {
            let Some(header) = ip.get(offset..offset + 2) else {
                return m;
            };
            let size = match proto {
                44 => {
                    let Some(fragment) = ip.get(offset..offset + 8) else {
                        return m;
                    };
                    if u16::from_be_bytes([fragment[2], fragment[3]]) & 0xfff8 != 0 {
                        m.ip_protocol = Some(header[0]);
                        return m;
                    }
                    8
                }
                51 => (usize::from(header[1]) + 2) * 4,
                _ => (usize::from(header[1]) + 1) * 8,
            };
            proto = header[0];
            offset += size;
        }
    }
    m.ip_protocol = Some(proto);
    m.protocol = match proto {
        6 => "TCP",
        17 => "UDP",
        1 => "ICMP",
        58 => "ICMPv6",
        47 => "GRE",
        50 => "ESP",
        _ => return m,
    }
    .into();
    let Some(layer) = ip.get(offset..) else {
        return m;
    };
    if matches!(proto, 6 | 17) && layer.len() >= 4 {
        m.source_port = Some(u16::from_be_bytes([layer[0], layer[1]]));
        m.destination_port = Some(u16::from_be_bytes([layer[2], layer[3]]));
    }
    if proto == 6 && layer.len() >= 14 {
        m.tcp_sequence = Some(u32::from_be_bytes(layer[4..8].try_into().unwrap()));
        m.tcp_acknowledgment = Some(u32::from_be_bytes(layer[8..12].try_into().unwrap()));
        m.tcp_flags = Some(u16::from_be_bytes([layer[12] & 1, layer[13]]));
    }
    if proto == 6 && layer.len() >= 16 {
        m.tcp_window = Some(u16::from_be_bytes([layer[14], layer[15]]));
    }
    if proto == 17 && layer.len() >= 8 {
        m.udp_length = Some(u16::from_be_bytes([layer[4], layer[5]]));
    }
    if matches!(proto, 1 | 58) && layer.len() >= 2 {
        m.icmp_type = Some(layer[0]);
        m.icmp_code = Some(layer[1]);
    }
    m
}

fn read_pcap(
    mut read: impl Read,
    source: &Source,
    direction: Option<Direction>,
    mut emit: impl FnMut(Packet),
) -> io::Result<()> {
    fn invalid(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message)
    }
    let mut global = [0; 24];
    read.read_exact(&mut global)?;
    let (little, nano) = match global[..4] {
        [0xd4, 0xc3, 0xb2, 0xa1] => (true, false),
        [0x4d, 0x3c, 0xb2, 0xa1] => (true, true),
        [0xa1, 0xb2, 0xc3, 0xd4] => (false, false),
        [0xa1, 0xb2, 0x3c, 0x4d] => (false, true),
        _ => return Err(invalid("Unexpected capture file format")),
    };
    let word = |bytes: &[u8]| {
        let bytes = bytes.try_into().unwrap();
        if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        }
    };
    let link_type = word(&global[20..24]) as u16;
    let mut header = [0; 16];
    loop {
        if read.read(&mut header[..1])? == 0 {
            return Ok(());
        }
        read.read_exact(&mut header[1..])?;
        let len = word(&header[8..12]) as usize;
        let original_length = word(&header[12..16]);
        let fraction = word(&header[4..8]);
        if len > SNAPLEN
            || len > original_length as usize
            || fraction >= if nano { 1_000_000_000 } else { 1_000_000 }
        {
            return Err(invalid("Invalid packet record"));
        }
        let mut bytes = vec![0; len];
        read.read_exact(&mut bytes)?;
        let (direction, observed_ifindex) = match direction {
            Some(direction) => (direction, source.ifindex),
            None if link_type == 276 && bytes.len() >= 20 => {
                let index = u32::from_be_bytes(bytes[4..8].try_into().unwrap());
                let direction = if bytes[10] == 4 {
                    Direction::Out
                } else {
                    Direction::In
                };
                (direction, i64::from(index))
            }
            None => continue,
        };
        let (sending_endpoint, receiving_endpoint) = match direction {
            Direction::Out => (Some(source.observed.clone()), source.peer.clone()),
            Direction::In => (source.peer.clone(), Some(source.observed.clone())),
        };
        let unix_seconds = word(&header[..4]);
        let nanoseconds = if nano { fraction } else { fraction * 1000 };
        emit(Packet {
            id: 0,
            timestamp_utc: timestamp(unix_seconds, nanoseconds),
            unix_seconds,
            nanoseconds,
            direction,
            observed: source.observed.clone(),
            observed_ifindex,
            observed_process_namespace: source.process_namespace,
            sending_endpoint,
            receiving_endpoint,
            veth_peer_inferred: source.peer.is_some(),
            link_type,
            original_length,
            captured_length: len,
            metadata: decode(link_type, &bytes),
            bytes,
        });
    }
}

pub(super) struct Reader {
    child: Child,
    packet_thread: JoinHandle<()>,
    diagnostics_thread: JoinHandle<String>,
}
impl Reader {
    pub fn launch(
        source: Source,
        direction: Option<Direction>,
        send: SyncSender<Packet>,
        losses: Arc<AtomicU64>,
    ) -> io::Result<Self> {
        let mut command = if source.process_namespace {
            Command::new("tcpdump")
        } else {
            let mut command = Command::new("ip");
            command.args(["netns", "exec", &source.observed.namespace, "tcpdump"]);
            command
        };
        command.args([
            "-p",
            "-U",
            "--immediate-mode",
            "-s",
            "0",
            "--nano",
            "-i",
            &source.observed.interface,
        ]);
        if let Some(direction) = direction {
            command.args([
                "-Q",
                match direction {
                    Direction::In => "in",
                    Direction::Out => "out",
                },
            ]);
        } else {
            command.args(["-y", "LINUX_SLL2"]);
        }
        let mut child = command
            .args(["-w", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let diagnostics_thread = thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = stderr.take(8192).read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        });
        let packet_thread = thread::spawn(move || {
            let _ = read_pcap(BufReader::new(stdout), &source, direction, |packet| {
                if send.try_send(packet).is_err() {
                    losses.fetch_add(1, Ordering::Relaxed);
                }
            });
        });
        Ok(Self {
            child,
            packet_thread,
            diagnostics_thread,
        })
    }

    pub fn exited(&mut self) -> bool {
        self.child.try_wait().ok().flatten().is_some()
    }

    pub fn finish(mut self) -> String {
        // Let tcpdump flush the stream and report kernel drops. It owns no child processes.
        if self.child.try_wait().ok().flatten().is_none() {
            unsafe {
                libc::kill(self.child.id() as libc::pid_t, libc::SIGINT);
            }
            for _ in 0..15 {
                if self.child.try_wait().ok().flatten().is_some() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = self.child.kill();
        }
        let _ = self.child.wait();
        let _ = self.packet_thread.join();
        self.diagnostics_thread.join().unwrap_or_default()
    }
}

pub(super) struct History {
    pub packets: VecDeque<Packet>,
    pub evicted: u64,
    pub kernel_dropped: u64,
    pub notice: String,
    bytes: usize,
    next_id: u64,
    source: Option<Source>,
    readers: Vec<Reader>,
    receiver: Receiver<Packet>,
    sender: SyncSender<Packet>,
    losses: Arc<AtomicU64>,
}

impl Default for History {
    fn default() -> Self {
        let (sender, receiver) = mpsc::sync_channel(128);
        Self {
            packets: VecDeque::new(),
            evicted: 0,
            kernel_dropped: 0,
            notice: String::new(),
            bytes: 0,
            next_id: 1,
            source: None,
            readers: Vec::new(),
            receiver,
            sender,
            losses: Arc::default(),
        }
    }
}

impl History {
    pub fn active(&self) -> Option<&Endpoint> {
        self.source.as_ref().map(|source| &source.observed)
    }

    pub fn start(&mut self, source: Source) -> io::Result<()> {
        self.notice.clear();
        for direction in [Direction::In, Direction::Out] {
            match Reader::launch(
                source.clone(),
                Some(direction),
                self.sender.clone(),
                self.losses.clone(),
            ) {
                Ok(reader) => self.readers.push(reader),
                Err(error) => {
                    self.stop();
                    return Err(error);
                }
            }
        }
        self.source = Some(source);
        Ok(())
    }

    pub fn update_inventory(&mut self, scopes: &[Scope]) {
        let Some(source) = &self.source else { return };
        if scopes
            .iter()
            .find(|scope| {
                scope.name == source.observed.namespace && scope.current == source.process_namespace
            })
            .is_none_or(|scope| {
                scope.available
                    && !scope.links.iter().any(|link| {
                        link.name == source.observed.interface && link.index == source.ifindex
                    })
            })
        {
            self.stop();
            self.notice = "Capture stopped because the interface disappeared or changed".into();
        }
    }

    pub fn queue_dropped(&self) -> u64 {
        self.losses.load(Ordering::Relaxed)
    }

    pub fn poll(&mut self) {
        if self
            .readers
            .iter_mut()
            .any(|reader| reader.child.try_wait().ok().flatten().is_some())
        {
            self.stop();
            if self.notice.is_empty() {
                self.notice = "Capture process exited".into();
            }
        }
        self.drain();
    }

    fn drain(&mut self) {
        for _ in 0..512 {
            let Ok(packet) = self.receiver.try_recv() else {
                break;
            };
            self.remember(packet);
        }
    }

    pub fn remember(&mut self, mut packet: Packet) {
        packet.id = self.next_id;
        self.next_id += 1;
        self.bytes += packet.heap_bytes();
        self.packets.push_back(packet);
        let slots = size_of::<Packet>();
        if self.bytes + self.packets.capacity() * slots > CACHE_BYTES {
            // Free a little headroom to avoid shrinking or evicting on every incoming packet.
            let target = CACHE_BYTES - CACHE_BYTES / 20;
            while self.bytes + self.packets.len() * slots > target {
                let Some(old) = self.packets.pop_front() else {
                    break;
                };
                self.bytes -= old.heap_bytes();
                self.evicted += 1;
            }
            if self.bytes + self.packets.capacity() * slots > CACHE_BYTES {
                self.packets.shrink_to((target - self.bytes) / slots);
            }
        }
    }

    pub fn clear_cache(&mut self) {
        self.evicted += self.packets.len() as u64;
        self.packets = VecDeque::new();
        self.bytes = 0;
    }

    pub fn stop(&mut self) {
        self.source = None;
        for reader in self.readers.drain(..) {
            let diagnostic = reader.finish();
            for line in diagnostic.lines() {
                if let Some(count) = line
                    .ends_with("dropped by kernel")
                    .then(|| line.split_whitespace().next()?.parse::<u64>().ok())
                    .flatten()
                {
                    self.kernel_dropped += count;
                }
                if line.starts_with("tcpdump:")
                    || line.starts_with("exec of")
                    || line.starts_with("Cannot")
                {
                    self.notice = line
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .take(180)
                        .collect();
                }
            }
        }
        self.drain();
    }
}

impl Drop for History {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Source {
    pub fn new(scope: &Scope, link: &crate::model::Link, peer: Option<Endpoint>) -> Self {
        Self {
            observed: Endpoint {
                namespace: scope.name.clone(),
                interface: link.name.clone(),
            },
            peer,
            process_namespace: scope.current,
            ifindex: link.index,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_the_captured_interface_stops_capture() {
        let mut scope = Scope {
            name: "lab".into(),
            available: true,
            links: vec![crate::model::Link {
                name: "eth0".into(),
                index: 7,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut history = History::default();
        history
            .source
            .replace(Source::new(&scope, &scope.links[0], None));
        history.update_inventory(std::slice::from_ref(&scope));
        assert!(history.active().is_some());
        scope.links[0].index = 8;
        history.update_inventory(&[scope]);
        assert!(history.active().is_none());
        assert!(history.notice.contains("interface disappeared or changed"));
    }

    #[test]
    fn pcap_preserves_exact_bytes_and_decodes_vlan_udp_and_peer_direction() {
        let mut frame = vec![0; 18 + 20 + 8 + 3];
        frame[..6].copy_from_slice(&[0, 1, 2, 3, 4, 5]);
        frame[6..12].copy_from_slice(&[6, 7, 8, 9, 10, 11]);
        frame[12..18].copy_from_slice(&[0x81, 0, 0, 42, 8, 0]);
        frame[18] = 0x45;
        frame[20..22].copy_from_slice(&31u16.to_be_bytes());
        frame[26] = 64;
        frame[27] = 17;
        frame[30..34].copy_from_slice(&[192, 0, 2, 1]);
        frame[34..38].copy_from_slice(&[192, 0, 2, 2]);
        frame[38..44].copy_from_slice(&[0x04, 0xd2, 0, 53, 0, 11]);
        frame[46..49].copy_from_slice(&[0x00, 0xff, 0x1a]);

        let mut pcap = vec![0; 24];
        pcap[..4].copy_from_slice(&[0x4d, 0x3c, 0xb2, 0xa1]);
        pcap[20..24].copy_from_slice(&1u32.to_le_bytes());
        for field in [
            1_700_000_000u32,
            123_456_789,
            frame.len() as u32,
            frame.len() as u32,
        ] {
            pcap.extend_from_slice(&field.to_le_bytes());
        }
        pcap.extend_from_slice(&frame);
        let observed = Endpoint {
            namespace: "lab.blue".into(),
            interface: "eth0".into(),
        };
        let peer = Endpoint {
            namespace: "lab.orange".into(),
            interface: "eth0".into(),
        };
        let source = Source {
            observed: observed.clone(),
            peer: Some(peer.clone()),
            process_namespace: false,
            ifindex: 42,
        };
        let mut captured = None;
        read_pcap(pcap.as_slice(), &source, Some(Direction::In), |packet| {
            captured = Some(packet)
        })
        .unwrap();
        let packet = captured.unwrap();
        assert_eq!(packet.bytes(), frame);
        assert_eq!(packet.timestamp_utc, "2023-11-14T22:13:20.123456789Z");
        assert_eq!(packet.sending_endpoint, Some(peer));
        assert_eq!(packet.receiving_endpoint, Some(observed));
        assert_eq!(packet.metadata.protocol, "UDP");
        assert_eq!(packet.metadata.vlan_ids, [42]);
        assert_eq!(packet.metadata.source_ip.as_deref(), Some("192.0.2.1"));
        assert_eq!(packet.metadata.destination_port, Some(53));
        let json = serde_json::to_value(packet).unwrap();
        assert!(json["frame_hex"].as_str().unwrap().ends_with("00ff1a"));
        assert_eq!(json["captured_length"], frame.len());
    }
}
