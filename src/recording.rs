//! The on-disk packet history follows the workspace scope independently of manual capture.
use crate::{
    model::{Scope, Snapshot},
    namespaces,
    packet::{Direction, Endpoint, History, Packet, Reader, Source},
    packet_ui::Filter,
    CanvasFocus,
};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap, HashSet},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender},
        Arc,
    },
};

const PATH: &str = "/var/lib/vis-virt-net/packet-history.jsonl";
const LEGACY_PATH: &str = "/var/lib/vis-virt-net/packet-journal.jsonl";
const SORT_RUN_RECORDS: usize = 65_536;
static NEXT_SCRATCH_FILE: AtomicU64 = AtomicU64::new(0);
type Namespace = (String, bool);

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Component {
    Namespace { name: String, process: bool },
    Host(String),
    Group(String),
    Interfaces(Vec<Endpoint>),
}

impl Component {
    pub fn label(&self) -> String {
        match self {
            Self::Namespace { name, .. } | Self::Group(name) | Self::Host(name) => name.clone(),
            Self::Interfaces(ends) => ends
                .iter()
                .map(|end| format!("{}/{}", end.namespace, end.interface))
                .collect::<Vec<_>>()
                .join(" ↔ "),
        }
    }

    fn matches(&self, packet: &Packet) -> bool {
        match self {
            Self::Namespace { name, process } => {
                *process == packet.observed_process_namespace
                    && (*process
                        || *name == packet.observed.namespace
                        || namespaces::is_child(&packet.observed.namespace, name))
            }
            Self::Group(root) => {
                !packet.observed_process_namespace
                    && namespaces::is_child(&packet.observed.namespace, root)
            }
            Self::Host(name) => {
                !packet.observed_process_namespace && packet.observed.namespace == *name
            }
            Self::Interfaces(ends) => ends.contains(&packet.observed),
        }
    }
}

#[derive(Clone)]
struct RecordingView {
    scope: CanvasFocus,
    component: Option<Component>,
    interface_indexes: Vec<(Namespace, i64)>,
    filter: Filter,
}

impl RecordingView {
    fn includes(&self, packet: &Packet) -> bool {
        matches_scope(&self.scope, packet)
            && self.component.as_ref().is_none_or(|item| {
                item.matches(packet)
                    || (packet.observed.interface.starts_with("if#")
                        && self
                            .interface_indexes
                            .iter()
                            .any(|((name, process), index)| {
                                *name == packet.observed.namespace
                                    && *process == packet.observed_process_namespace
                                    && *index == packet.observed_ifindex
                            }))
            })
    }
}

pub(super) struct Recording {
    file: Option<File>,
    path: PathBuf,
    enabled: bool,
    size: u64,
    view: Option<RecordingView>,
    pub recent: History,
    readers: HashMap<Namespace, Reader>,
    failed: HashSet<Namespace>,
    tx: SyncSender<Packet>,
    rx: Receiver<Packet>,
    losses: Arc<AtomicU64>,
    pub notice: String,
}

impl Default for Recording {
    fn default() -> Self {
        let (tx, rx) = mpsc::sync_channel(256);
        Self {
            file: None,
            path: if !Path::new(PATH).exists() && Path::new(LEGACY_PATH).exists() {
                LEGACY_PATH.into()
            } else {
                PATH.into()
            },
            enabled: false,
            size: 0,
            view: None,
            recent: History::default(),
            readers: HashMap::new(),
            failed: HashSet::new(),
            tx,
            rx,
            losses: Arc::default(),
            notice: String::new(),
        }
    }
}

fn open_append(path: &Path) -> io::Result<File> {
    fs::create_dir_all(path.parent().expect("recording has a parent"))?;
    let mut file = OpenOptions::new()
        .read(true)
        .append(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "recording is not a regular file",
        ));
    }
    // A single writer keeps each record contiguous and prevents duplicate captures from two instances.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == -1 {
        return Err(io::Error::last_os_error());
    }
    if file.metadata()?.len() != 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut tail = [0];
        file.read_exact(&mut tail)?;
        if tail[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }
    Ok(file)
}

impl Recording {
    pub fn enable(&mut self) {
        self.notice.clear();
        self.failed.clear();
        if self.file.is_none() {
            match open_append(&self.path).and_then(|file| {
                let size = file.metadata()?.len();
                Ok((file, size))
            }) {
                Ok((file, size)) => {
                    self.file = Some(file);
                    self.size = size;
                }
                Err(error) => {
                    self.notice = format!("Cannot open recording: {error}");
                    return;
                }
            }
        }
        self.enabled = true;
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn listeners(&self) -> usize {
        self.readers.len()
    }

    pub fn scope_label(&self) -> &str {
        match self.view.as_ref().map(|view| &view.scope) {
            Some(
                CanvasFocus::Namespace { name, .. }
                | CanvasFocus::Group(name)
                | CanvasFocus::Host(name),
            ) => name,
            _ => "All",
        }
    }

    pub fn component_label(&self) -> Option<String> {
        self.view.as_ref()?.component.as_ref().map(Component::label)
    }

    pub fn view_matches(&self, scope: &CanvasFocus, component: Option<&Component>) -> bool {
        self.view
            .as_ref()
            .is_some_and(|view| &view.scope == scope && view.component.as_ref() == component)
    }

    pub fn includes_scope(&self, scope: &Scope) -> bool {
        self.view
            .as_ref()
            .is_some_and(|view| view.scope.contains(scope))
    }

    pub fn queue_dropped(&self) -> u64 {
        self.losses.load(Ordering::Relaxed)
    }

    pub fn pause(&mut self, snapshot: &Snapshot) {
        self.enabled = false;
        self.stop_readers();
        self.drain(snapshot);
        if let Some(file) = &self.file {
            let _ = file.sync_data();
            // Release the lock even if a just-forked child still holds a descriptor.
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
        }
        self.file = None;
    }

    fn stop_readers(&mut self) {
        for (_, reader) in self.readers.drain() {
            reader.finish();
        }
    }

    pub fn poll(
        &mut self,
        snapshot: &Snapshot,
        focus: &CanvasFocus,
        traffic: Option<&CanvasFocus>,
    ) {
        if !self.enabled {
            return;
        }
        self.drain(snapshot);
        if !self.enabled {
            return;
        }
        let captures = |scope: &Scope| {
            focus.contains(scope)
                || traffic.is_some_and(|scope_filter| scope_filter.contains(scope))
        };
        let targets: HashSet<_> = snapshot
            .scopes
            .iter()
            .filter(|scope| captures(scope))
            .map(|scope| (scope.name.clone(), scope.current))
            .collect();
        self.failed.retain(|key| targets.contains(key));
        let stopped: Vec<_> = self
            .readers
            .iter_mut()
            .filter_map(|(key, reader)| {
                let exited = reader.exited();
                (!targets.contains(key) || exited).then_some((key.clone(), exited))
            })
            .collect();
        for (key, failed) in stopped {
            let diagnostics = self.readers.remove(&key).unwrap().finish();
            if failed {
                let line = diagnostics
                    .lines()
                    .next()
                    .unwrap_or("capture process exited");
                self.notice = format!(
                    "{}: {}",
                    key.0,
                    line.chars()
                        .filter(|ch| !ch.is_control())
                        .take(160)
                        .collect::<String>()
                );
                self.failed.insert(key);
            }
        }
        self.drain(snapshot);
        if !self.enabled {
            return;
        }
        for scope in snapshot
            .scopes
            .iter()
            .filter(|scope| scope.available && captures(scope))
        {
            let key = (scope.name.clone(), scope.current);
            if self.readers.contains_key(&key) || self.failed.contains(&key) {
                continue;
            }
            let source = Source {
                observed: Endpoint {
                    namespace: scope.name.clone(),
                    interface: "any".into(),
                },
                peer: None,
                process_namespace: scope.current,
                ifindex: -1,
            };
            match Reader::launch(source, None, self.tx.clone(), self.losses.clone()) {
                Ok(reader) => {
                    self.readers.insert(key, reader);
                }
                Err(error) => {
                    self.notice = format!("{}: {error}", scope.name);
                    self.failed.insert(key);
                }
            }
        }
    }

    fn drain(&mut self, snapshot: &Snapshot) {
        for _ in 0..512 {
            let Ok(mut packet) = self.rx.try_recv() else {
                break;
            };
            enrich(&mut packet, snapshot);
            let Some(file) = &mut self.file else { continue };
            // The file offset provides a unique record identity across restarts.
            packet.id = self.size;
            let result: io::Result<()> = (|| {
                let mut line = serde_json::to_vec(&packet)?;
                line.push(b'\n');
                file.write_all(&line)?;
                self.size += line.len() as u64;
                Ok(())
            })();
            if let Err(error) = result {
                self.notice = format!("Recording paused: {error}");
                self.enabled = false;
                self.file = None;
                self.stop_readers();
                while self.rx.try_recv().is_ok() {}
                break;
            }
            if self
                .view
                .as_ref()
                .is_some_and(|view| view.includes(&packet) && view.filter.matches(&packet))
            {
                self.recent.remember(packet);
            }
        }
    }

    pub fn open_view(
        &mut self,
        scope: CanvasFocus,
        component: Option<Component>,
        filter: Filter,
        snapshot: &Snapshot,
    ) {
        self.recent = History::default();
        let interface_indexes = match &component {
            Some(Component::Interfaces(ends)) => ends
                .iter()
                .filter_map(|end| {
                    let namespace = snapshot
                        .scopes
                        .iter()
                        .find(|namespace| namespace.name == end.namespace)?;
                    let interface = namespace
                        .links
                        .iter()
                        .find(|link| link.name == end.interface)?;
                    Some(((namespace.name.clone(), namespace.current), interface.index))
                })
                .collect(),
            _ => Vec::new(),
        };
        let view = RecordingView {
            scope,
            component,
            interface_indexes,
            filter,
        };
        if let Err(error) = scan(&self.path, |packet| {
            if view.includes(&packet) && view.filter.matches(&packet) {
                self.recent.remember(packet);
            }
        }) {
            self.notice = format!("Cannot read recording: {error}");
        }
        self.view = Some(view);
    }

    #[cfg(test)]
    pub fn records(&self, mut emit: impl FnMut(Packet)) -> io::Result<()> {
        let Some(view) = &self.view else {
            return Ok(());
        };
        scan(&self.path, |packet| {
            if view.includes(&packet) {
                emit(packet);
            }
        })
    }

    pub fn export_source(&self) -> io::Result<RecordedPackets> {
        let file = open_read(&self.path)?;
        let size = file
            .as_ref()
            .map_or(Ok(0), |file| file.metadata().map(|meta| meta.len()))?;
        Ok(RecordedPackets {
            file,
            size,
            view: self.view.clone(),
        })
    }
}

pub(super) struct RecordedPackets {
    file: Option<File>,
    size: u64,
    view: Option<RecordingView>,
}

impl RecordedPackets {
    pub fn archive(self, out: &mut dyn Write) -> io::Result<()> {
        if let Some(file) = self.file {
            io::copy(&mut file.take(self.size), out)?;
        }
        Ok(())
    }

    pub fn write_sorted<K: Ord + Serialize + DeserializeOwned>(
        self,
        filter: &Filter,
        key: impl FnMut(&Packet) -> K,
        write: impl FnMut(Packet) -> io::Result<()>,
    ) -> io::Result<()> {
        self.write_sorted_runs(filter, key, write, SORT_RUN_RECORDS)
    }

    fn write_sorted_runs<K: Ord + Serialize + DeserializeOwned>(
        self,
        filter: &Filter,
        mut key: impl FnMut(&Packet) -> K,
        mut write: impl FnMut(Packet) -> io::Result<()>,
        run_size: usize,
    ) -> io::Result<()> {
        let (Some(file), Some(view)) = (self.file, self.view) else {
            return Ok(());
        };
        let mut input = BufReader::new(file);
        let mut line = String::new();
        let mut index = Vec::new();
        let mut runs = Vec::new();
        let mut offset = 0;
        // Index observation offsets and sort keys. Keep frame data out of the sort index.
        while offset < self.size {
            let read = input.read_line(&mut line)? as u64;
            if read == 0 || offset + read > self.size {
                break;
            }
            if let Ok(packet) = serde_json::from_str::<Packet>(&line) {
                if view.includes(&packet) && filter.matches(&packet) {
                    index.push((key(&packet), offset));
                    if index.len() >= run_size {
                        runs.push(spill_index(&mut index)?);
                    }
                }
            }
            offset += read;
            line.clear();
        }
        let mut emit = |offset| {
            input.seek(SeekFrom::Start(offset))?;
            line.clear();
            input.read_line(&mut line)?;
            write(serde_json::from_str(&line)?)
        };
        if runs.is_empty() {
            index.sort_unstable();
            for (_, offset) in index {
                emit(offset)?;
            }
            return Ok(());
        }
        if !index.is_empty() {
            runs.push(spill_index(&mut index)?);
        }
        let mut next = BinaryHeap::new();
        let mut scratch = String::new();
        for (id, run) in runs.iter_mut().enumerate() {
            if let Some(entry) = read_index::<K>(run, &mut scratch)? {
                next.push(Reverse((entry, id)));
            }
        }
        while let Some(Reverse(((_, offset), id))) = next.pop() {
            emit(offset)?;
            if let Some(entry) = read_index::<K>(&mut runs[id], &mut scratch)? {
                next.push(Reverse((entry, id)));
            }
        }
        Ok(())
    }
}

fn spill_index<K: Ord + Serialize>(entries: &mut Vec<(K, u64)>) -> io::Result<BufReader<File>> {
    let mut writer = BufWriter::new(scratch_file()?);
    entries.sort_unstable();
    for entry in entries.drain(..) {
        serde_json::to_writer(&mut writer, &entry)?;
        writer.write_all(b"\n")?;
    }
    let mut file = writer.into_inner().map_err(|error| error.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    Ok(BufReader::new(file))
}

fn scratch_file() -> io::Result<File> {
    let dir = std::env::temp_dir();
    if let Ok(file) = OpenOptions::new()
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_TMPFILE)
        .open(&dir)
    {
        return Ok(file);
    }
    for _ in 0..8 {
        let id = NEXT_SCRATCH_FILE.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("vis-virt-net-sort-{}-{id}", std::process::id()));
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => {
                fs::remove_file(path)?;
                return Ok(file);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("Could not create an export sort file"))
}

fn read_index<K: DeserializeOwned>(
    run: &mut BufReader<File>,
    line: &mut String,
) -> io::Result<Option<(K, u64)>> {
    line.clear();
    if run.read_line(line)? == 0 {
        return Ok(None);
    }
    Ok(Some(serde_json::from_str(line)?))
}

impl Drop for Recording {
    fn drop(&mut self) {
        self.stop_readers();
    }
}

fn open_read(path: &Path) -> io::Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "recording is not a regular file",
        ));
    }
    Ok(Some(file))
}

fn scan(path: &Path, mut emit: impl FnMut(Packet)) -> io::Result<()> {
    let Some(file) = open_read(path)? else {
        return Ok(());
    };
    for line in BufReader::new(file).lines() {
        // A power loss may leave an incomplete last record. Preserve it and load valid lines.
        if let Ok(packet) = serde_json::from_str::<Packet>(&line?) {
            emit(packet);
        }
    }
    Ok(())
}

fn matches_scope(focus: &CanvasFocus, packet: &Packet) -> bool {
    let name = &packet.observed.namespace;
    let process = packet.observed_process_namespace;
    match focus {
        CanvasFocus::Overview => true,
        CanvasFocus::Group(root) => !process && namespaces::is_child(name, root),
        CanvasFocus::Host(root) => !process && root == name,
        CanvasFocus::Namespace { process: true, .. } => process,
        CanvasFocus::Namespace {
            name: root,
            process: false,
        } => !process && (root == name || namespaces::is_child(name, root)),
    }
}

fn enrich(packet: &mut Packet, snapshot: &Snapshot) {
    let link = snapshot
        .scopes
        .iter()
        .find(|scope| {
            scope.name == packet.observed.namespace
                && scope.current == packet.observed_process_namespace
        })
        .and_then(|scope: &Scope| {
            scope
                .links
                .iter()
                .find(|link| link.index == packet.observed_ifindex)
        });
    packet.observed.interface = link.map_or_else(
        || format!("if#{}", packet.observed_ifindex),
        |link| link.name.clone(),
    );
    let peer = snapshot
        .edges
        .iter()
        .filter(|edge| edge.kind == "veth")
        .find_map(|edge| {
            if edge.a_scope == packet.observed.namespace && edge.a == packet.observed.interface {
                Some(Endpoint {
                    namespace: edge.b_scope.clone(),
                    interface: edge.b.clone(),
                })
            } else if edge.b_scope == packet.observed.namespace
                && edge.b == packet.observed.interface
            {
                Some(Endpoint {
                    namespace: edge.a_scope.clone(),
                    interface: edge.a.clone(),
                })
            } else {
                None
            }
        });
    packet.veth_peer_inferred = peer.is_some();
    match packet.direction {
        Direction::In => {
            packet.sending_endpoint = peer;
            packet.receiving_endpoint = Some(packet.observed.clone());
        }
        Direction::Out => {
            packet.sending_endpoint = Some(packet.observed.clone());
            packet.receiving_endpoint = peer;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(namespace: &str) -> Packet {
        serde_json::from_value(json!({
            "id": 0, "timestamp_utc": "2023-11-14T22:13:20.000000000Z",
            "unix_seconds": 1_700_000_000, "nanoseconds": 0, "direction": "out",
            "observed": {"namespace": namespace, "interface": "any"},
            "observed_ifindex": 9, "observed_process_namespace": false,
            "veth_peer_inferred": false, "link_type": 276, "original_length": 1,
            "captured_length": 1, "metadata": crate::packet::Metadata::default(),
            "frame_hex": "a5"
        }))
        .unwrap()
    }

    fn temp_root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "vis-virt-net-recording-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[test]
    fn recording_appends_past_the_previous_limit() {
        let root = temp_root();
        fs::create_dir_all(&root).unwrap();
        let path = root.join("packets.jsonl");
        let limit = 64 * 1024 * 1024;
        let mut file = File::create(&path).unwrap();
        file.seek(SeekFrom::Start(limit)).unwrap();
        file.write_all(b"\n").unwrap();
        drop(file);
        let mut recording = Recording::default();
        recording.path.clone_from(&path);
        recording.enable();
        recording.tx.send(fixture("lab")).unwrap();
        recording.pause(&Snapshot::default());
        assert!(fs::metadata(&path).unwrap().len() > limit + 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reopening_appends_and_historical_descendants_still_match() {
        let root = temp_root();
        let path = root.join("packets.jsonl");
        let scope = CanvasFocus::Namespace {
            name: "lab".into(),
            process: false,
        };
        let empty = Snapshot::default();
        {
            let mut recording = Recording::default();
            recording.path.clone_from(&path);
            recording.enable();
            assert!(recording.enabled(), "{}", recording.notice);
            recording.tx.send(fixture("lab.child")).unwrap();
            recording.tx.send(fixture("laboratory")).unwrap();
            recording.pause(&empty);
        }
        let original = fs::read(&path).unwrap();
        {
            let mut recording = Recording::default();
            recording.path.clone_from(&path);
            recording.enable();
            assert!(recording.enabled(), "{}", recording.notice);
            recording.tx.send(fixture("lab")).unwrap();
            recording.pause(&empty);
            recording.open_view(scope.clone(), None, Filter::default(), &empty);
            assert_eq!(recording.recent.packets.len(), 2);
            let mut labels = Vec::new();
            recording
                .records(|packet| labels.push(packet.observed.namespace))
                .unwrap();
            assert_eq!(labels, ["lab.child", "lab"]);
            let mut sorted = Vec::new();
            recording
                .export_source()
                .unwrap()
                .write_sorted_runs(
                    &Filter::default(),
                    |packet| packet.observed.namespace.clone(),
                    |packet| {
                        sorted.push(packet.observed.namespace);
                        Ok(())
                    },
                    1,
                )
                .unwrap();
            assert_eq!(sorted, ["lab", "lab.child"]);
            recording.open_view(
                scope,
                Some(Component::Interfaces(vec![Endpoint {
                    namespace: "lab.child".into(),
                    interface: "if#9".into(),
                }])),
                Filter::default(),
                &empty,
            );
            assert_eq!(recording.recent.packets.len(), 1);
            let mut labels = Vec::new();
            recording
                .records(|packet| labels.push(packet.observed.namespace))
                .unwrap();
            assert_eq!(labels, ["lab.child"]);
            recording.recent.clear_cache();
            let mut archive = Vec::new();
            recording
                .export_source()
                .unwrap()
                .archive(&mut archive)
                .unwrap();
            assert_eq!(archive, fs::read(&path).unwrap());
        }
        assert!(fs::read(&path).unwrap().starts_with(&original));
        fs::remove_dir_all(root).unwrap();
    }
}
