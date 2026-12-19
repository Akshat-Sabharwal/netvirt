use crate::{
    completion::{self, Candidate},
    export,
    model::Scope,
    packet::{Direction, Endpoint, History, Packet},
    recording::{RecordedPackets, Recording},
    theme,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    text::Line,
    widgets::{Paragraph, Wrap},
    Frame,
};
use serde::Serialize;
use std::{
    ffi::CString,
    io::{self, Write},
    path::Path,
};

#[derive(Default)]
enum Field {
    #[default]
    List,
    Filter,
    Advanced,
}

const FILTER_FIELDS: [(&str, &str); 7] = [
    ("type", "Protocol"),
    ("from", "Sender"),
    ("to", "Receiver"),
    ("observed", "Interface"),
    ("direction", "Direction"),
    ("after", "From (UTC)"),
    ("before", "Until (UTC)"),
];

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "snake_case")]
enum Sort {
    #[default]
    Newest,
    Oldest,
    Sender,
    Receiver,
    Protocol,
}

impl Sort {
    fn next(self) -> Self {
        match self {
            Self::Newest => Self::Oldest,
            Self::Oldest => Self::Sender,
            Self::Sender => Self::Receiver,
            Self::Receiver => Self::Protocol,
            Self::Protocol => Self::Newest,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
            Self::Sender => "Sender",
            Self::Receiver => "Receiver",
            Self::Protocol => "Protocol",
        }
    }
}

pub(super) struct Browser {
    filter: String,
    filter_edit: String,
    filter_values: [String; FILTER_FIELDS.len()],
    filter_field: usize,
    field: Field,
    sort: Sort,
    row: usize,
    page: Option<usize>,
    frozen: Option<u64>,
    bytes_only: bool,
    completion: completion::Cycle,
    pub(super) message: String,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            filter: String::new(),
            filter_edit: String::new(),
            filter_values: Default::default(),
            filter_field: 0,
            field: Field::List,
            sort: Sort::Newest,
            row: 0,
            page: None,
            frozen: None,
            bytes_only: false,
            completion: completion::Cycle::default(),
            message: String::new(),
        }
    }
}

pub(super) enum Request {
    Stay,
    Close,
    Toggle,
    RefreshRecording,
}

#[derive(Default)]
pub(super) struct HitAreas {
    fields: Vec<(Rect, usize)>,
    choices: Vec<(Rect, String)>,
    pub detail_rows: usize,
    detail_max_scroll: usize,
    summary_tab: Rect,
    pub page_bytes: usize,
    bytes_tab: Rect,
    packets: Vec<(Rect, usize, u64)>,
}

#[derive(Clone, Default)]
pub(super) struct Filter {
    from: Vec<String>,
    to: Vec<String>,
    types: Vec<String>,
    observed: Vec<String>,
    direction: Option<Direction>,
    after: Option<u64>,
    before: Option<u64>,
}

impl Filter {
    pub fn parse(input: &str) -> Result<Self, String> {
        let mut filter = Self::default();
        for term in shell_words::split(input).map_err(|_| "Check filter quoting")? {
            let (key, value) = term.split_once('=').ok_or("Use field=value filters")?;
            if value.is_empty() {
                return Err(format!("Enter a value for {key}"));
            }
            match key {
                "from" => filter.from.push(value.into()),
                "to" => filter.to.push(value.into()),
                "type" => filter.types.push(value.into()),
                "observed" => filter.observed.push(value.into()),
                "direction" if value.eq_ignore_ascii_case("in") => {
                    filter.direction = Some(Direction::In)
                }
                "direction" if value.eq_ignore_ascii_case("out") => {
                    filter.direction = Some(Direction::Out)
                }
                "direction" => return Err("Use direction=in or direction=out".into()),
                "after" => filter.after = Some(parse_time(value)?),
                "before" => filter.before = Some(parse_time(value)?),
                _ => return Err(format!("Unknown filter: {key}")),
            }
        }
        if matches!((filter.after, filter.before), (Some(after), Some(before)) if after >= before) {
            return Err("Add an after time earlier than before".into());
        }
        Ok(filter)
    }

    pub fn matches(&self, packet: &Packet) -> bool {
        let matches = |terms: &[String],
                       endpoint: Option<&Endpoint>,
                       ip: Option<&str>,
                       mac: Option<&str>,
                       port: Option<u16>| {
            terms.iter().all(|term| {
                endpoint.is_some_and(|endpoint| {
                    endpoint.namespace.contains(term)
                        || endpoint.interface.contains(term)
                        || term.split_once('/').is_some_and(|(ns, link)| {
                            endpoint.namespace == ns && endpoint.interface == link
                        })
                }) || ip.is_some_and(|ip| ip == term)
                    || mac.is_some_and(|mac| mac.eq_ignore_ascii_case(term))
                    || term
                        .parse::<u16>()
                        .ok()
                        .is_some_and(|value| Some(value) == port)
            })
        };
        let meta = &packet.metadata;
        let seconds = u64::from(packet.unix_seconds);
        self.after.is_none_or(|time| seconds >= time)
            && self.before.is_none_or(|time| seconds < time)
            && self
                .direction
                .is_none_or(|direction| direction == packet.direction)
            && self.types.iter().all(|term| {
                meta.protocol.eq_ignore_ascii_case(term)
                    || (term.eq_ignore_ascii_case("ipv4") && meta.ethertype == Some(0x0800))
                    || (term.eq_ignore_ascii_case("ipv6") && meta.ethertype == Some(0x86dd))
                    || (term.eq_ignore_ascii_case("vlan") && !meta.vlan_ids.is_empty())
            })
            && matches(&self.observed, Some(&packet.observed), None, None, None)
            && matches(
                &self.from,
                packet.sending_endpoint.as_ref(),
                meta.source_ip.as_deref(),
                meta.source_mac.as_deref(),
                meta.source_port,
            )
            && matches(
                &self.to,
                packet.receiving_endpoint.as_ref(),
                meta.destination_ip.as_deref(),
                meta.destination_mac.as_deref(),
                meta.destination_port,
            )
    }
}

fn parse_time(value: &str) -> Result<u64, String> {
    if let Ok(seconds) = value.parse() {
        return Ok(seconds);
    }
    let error = || format!("Invalid UTC time: {value} (use YYYY-MM-DD or YYYY-MM-DDTHH:MM:SSZ)");
    let input = CString::new(value).map_err(|_| error())?;
    let format = if value.len() == 10 {
        c"%Y-%m-%d"
    } else {
        c"%Y-%m-%dT%H:%M:%SZ"
    };
    // Both libc calls read this initialized structure and the NUL-terminated input.
    let mut broken: libc::tm = unsafe { std::mem::zeroed() };
    let end = unsafe { libc::strptime(input.as_ptr(), format.as_ptr(), &mut broken) };
    if end.is_null() || unsafe { *end } != 0 {
        return Err(error());
    }
    let time = unsafe { libc::timegm(&mut broken) };
    let normalized = if value.len() == 10 {
        format!(
            "{:04}-{:02}-{:02}",
            broken.tm_year + 1900,
            broken.tm_mon + 1,
            broken.tm_mday
        )
    } else {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            broken.tm_year + 1900,
            broken.tm_mon + 1,
            broken.tm_mday,
            broken.tm_hour,
            broken.tm_min,
            broken.tm_sec
        )
    };
    if normalized != value {
        return Err(error());
    }
    u64::try_from(time).map_err(|_| error())
}

fn endpoint_key(endpoint: Option<&Endpoint>) -> (&str, &str) {
    endpoint.map_or(("", ""), |endpoint| {
        (&endpoint.namespace, &endpoint.interface)
    })
}

fn filtered<'a>(history: &'a History, query: &str, sort: Sort) -> Result<Vec<&'a Packet>, String> {
    let filter = Filter::parse(query)?;
    let mut records: Vec<_> = history
        .packets
        .iter()
        .filter(|p| filter.matches(p))
        .collect();
    sort_records(&mut records, sort);
    Ok(records)
}

fn sort_records(records: &mut [&Packet], sort: Sort) {
    records.sort_by(|a, b| {
        let primary = match sort {
            Sort::Sender => endpoint_key(a.sending_endpoint.as_ref())
                .cmp(&endpoint_key(b.sending_endpoint.as_ref()))
                .then(a.metadata.source_ip.cmp(&b.metadata.source_ip)),
            Sort::Receiver => endpoint_key(a.receiving_endpoint.as_ref())
                .cmp(&endpoint_key(b.receiving_endpoint.as_ref()))
                .then(a.metadata.destination_ip.cmp(&b.metadata.destination_ip)),
            Sort::Protocol => a.metadata.protocol.cmp(&b.metadata.protocol),
            _ => std::cmp::Ordering::Equal,
        };
        let stamp = |packet: &Packet| (packet.unix_seconds, packet.nanoseconds);
        primary.then_with(|| {
            if matches!(sort, Sort::Oldest) {
                stamp(a).cmp(&stamp(b))
            } else {
                stamp(b).cmp(&stamp(a))
            }
        })
    });
}

#[derive(Serialize)]
struct Document {
    format_version: u8,
    source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<String>,
    filter: String,
    sort: Sort,
    evicted: u64,
    queue_dropped: u64,
    kernel_dropped_reported: u64,
}

impl Browser {
    pub fn click(&mut self, point: ratatui::layout::Position, hits: &HitAreas) {
        if self.page.is_some() {
            if (!self.bytes_only && hits.bytes_tab.contains(point))
                || (self.bytes_only && hits.summary_tab.contains(point))
            {
                self.toggle_detail();
            }
            return;
        }
        if let Some((_, row, id)) = hits
            .packets
            .iter()
            .find(|(area, _, _)| area.contains(point))
        {
            self.open_detail(*row, *id);
            return;
        }
        if !matches!(self.field, Field::Filter) {
            return;
        }
        if let Some((_, value)) = hits.choices.iter().find(|(area, _)| area.contains(point)) {
            self.filter_values[self.filter_field].clone_from(value);
        } else if let Some((_, index)) = hits.fields.iter().find(|(area, _)| area.contains(point)) {
            self.filter_field = *index;
        }
        self.completion.reset();
        self.message.clear();
    }
    pub fn editing(&self) -> bool {
        !matches!(self.field, Field::List)
    }

    pub fn showing_detail(&self) -> bool {
        self.page.is_some()
    }

    pub fn recording_filter(&mut self) -> Filter {
        self.row = 0;
        self.page = None;
        self.frozen = None;
        Filter::parse(&self.filter).unwrap_or_default()
    }

    pub fn input(&mut self) -> Option<&mut String> {
        match self.field {
            Field::Filter => Some(&mut self.filter_values[self.filter_field]),
            Field::Advanced => Some(&mut self.filter_edit),
            Field::List => None,
        }
    }

    fn begin_filter(&mut self, advanced: bool) {
        self.field = if advanced {
            Field::Advanced
        } else {
            Field::Filter
        };
        self.filter_edit.clone_from(&self.filter);
        self.filter_values = Default::default();
        for term in shell_words::split(&self.filter).unwrap_or_default() {
            if let Some((key, value)) = term.split_once('=') {
                if let Some(index) = FILTER_FIELDS.iter().position(|(name, _)| *name == key) {
                    let target = &mut self.filter_values[index];
                    if !target.is_empty() {
                        target.push(' ');
                    }
                    target.push_str(&shell_words::quote(value));
                }
            }
        }
        self.filter_field = 0;
        self.completion.reset();
        self.page = None;
        self.message.clear();
    }

    fn filter_draft(&self) -> Result<String, String> {
        let mut terms = Vec::new();
        for ((key, _), values) in FILTER_FIELDS.iter().zip(&self.filter_values) {
            for value in shell_words::split(values).map_err(|_| "Check filter quoting")? {
                terms.push(format!("{key}={}", shell_words::quote(&value)));
            }
        }
        Ok(terms.join(" "))
    }

    fn guided_choices(
        &self,
        history: &History,
        recording: Option<&Recording>,
        scopes: &[Scope],
    ) -> Vec<Candidate> {
        let key = FILTER_FIELDS[self.filter_field].0;
        let (before, prefix) = completion::token(&self.filter_values[self.filter_field]);
        filter_candidates(
            &format!("{key}={}", shell_words::quote(&prefix)),
            history,
            recording,
            scopes,
        )
        .into_iter()
        .map(|choice| Candidate {
            value: format!("{before}{}", shell_words::quote(&choice.label)),
            label: choice.label,
        })
        .collect()
    }

    pub fn key(
        &mut self,
        key: KeyEvent,
        history: &History,
        recording: Option<&Recording>,
        scopes: &[Scope],
        hits: &HitAreas,
    ) -> Request {
        match (&self.field, key.code) {
            (Field::Filter, KeyCode::Char('x'))
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.filter_values = Default::default();
                self.completion.reset();
                self.message.clear();
                return Request::Stay;
            }
            (Field::Filter, KeyCode::Up | KeyCode::Down) => {
                let increment = if key.code == KeyCode::Down {
                    1
                } else {
                    FILTER_FIELDS.len() - 1
                };
                self.filter_field = (self.filter_field + increment) % FILTER_FIELDS.len();
                self.completion.reset();
                self.message.clear();
                return Request::Stay;
            }
            (Field::Filter, KeyCode::Tab | KeyCode::BackTab) => {
                let candidates = self.guided_choices(history, recording, scopes);
                self.completion.apply(
                    &mut self.filter_values[self.filter_field],
                    key.code == KeyCode::BackTab,
                    |_| candidates,
                );
                return Request::Stay;
            }
            (Field::Advanced, KeyCode::Tab | KeyCode::BackTab) => {
                self.completion.apply(
                    &mut self.filter_edit,
                    key.code == KeyCode::BackTab,
                    |input| filter_candidates(input, history, recording, scopes),
                );
                self.message.clear();
                return Request::Stay;
            }
            _ => self.completion.reset(),
        }
        if key.code == KeyCode::Enter && matches!(self.field, Field::Filter | Field::Advanced) {
            let draft = if matches!(self.field, Field::Filter) {
                self.filter_draft()
            } else {
                Ok(self.filter_edit.clone())
            };
            match draft.and_then(|text| Filter::parse(&text).map(|_| text)) {
                Ok(text) => {
                    self.filter = text;
                    self.field = Field::List;
                    self.row = 0;
                    self.message.clear();
                    return if recording.is_some() {
                        Request::RefreshRecording
                    } else {
                        Request::Stay
                    };
                }
                Err(error) => {
                    self.message = error;
                    return Request::Stay;
                }
            }
        }
        if let Some(input) = self.input() {
            match key.code {
                KeyCode::Esc => {
                    self.field = Field::List;
                    self.message.clear();
                }
                KeyCode::Backspace => {
                    input.pop();
                    self.message.clear();
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.clear();
                    self.message.clear();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if input.len() < 4096 {
                        input.push(c);
                    }
                    self.message.clear();
                }
                _ => {}
            }
            return Request::Stay;
        }

        match key.code {
            KeyCode::Esc if self.page.take().is_some() => {}
            KeyCode::Esc => return Request::Close,
            KeyCode::F(2) => return Request::Toggle,
            KeyCode::F(3) => {
                self.sort = self.sort.next();
                self.row = 0;
                self.page = None;
            }
            KeyCode::Char('/') => self.begin_filter(false),
            KeyCode::F(5) => self.begin_filter(true),
            KeyCode::Tab | KeyCode::BackTab if self.page.is_some() => self.toggle_detail(),
            KeyCode::Enter => {
                if self.page.take().is_none() {
                    if let Ok(records) = filtered(history, &self.filter, self.sort) {
                        if let Some(packet) =
                            records.get(self.row.min(records.len().saturating_sub(1)))
                        {
                            self.open_detail(self.row.min(records.len() - 1), packet.id);
                        }
                    }
                }
            }
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => {
                let movement = match key.code {
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -10,
                    KeyCode::PageDown => 10,
                    KeyCode::Home => isize::MIN,
                    _ => isize::MAX,
                };
                if let Some(position) = self.page {
                    let (position, last, movement) = if self.bytes_only {
                        let step = hits.page_bytes.max(1);
                        let last = self
                            .detail(history)
                            .map_or(0, |p| p.bytes().len().saturating_sub(1) / step);
                        (position / step, last, movement.clamp(-1, 1))
                    } else {
                        let rows = hits.detail_rows.max(1);
                        let movement = match key.code {
                            KeyCode::PageUp => -(rows as isize),
                            KeyCode::PageDown => rows as isize,
                            _ => movement,
                        };
                        let last = hits.detail_max_scroll;
                        (position, last, movement)
                    };
                    let position = match key.code {
                        KeyCode::Home => 0,
                        KeyCode::End => last,
                        _ => position.saturating_add_signed(movement).min(last),
                    };
                    self.page = Some(
                        position
                            * if self.bytes_only {
                                hits.page_bytes.max(1)
                            } else {
                                1
                            },
                    );
                } else {
                    let count = filtered(history, &self.filter, self.sort)
                        .map_or(0, |records| records.len());
                    self.row = self
                        .row
                        .min(count.saturating_sub(1))
                        .saturating_add_signed(movement)
                        .min(count.saturating_sub(1));
                }
            }
            _ => {}
        }
        Request::Stay
    }

    fn toggle_detail(&mut self) {
        self.bytes_only = !self.bytes_only;
        self.page = Some(0);
    }

    fn open_detail(&mut self, row: usize, packet: u64) {
        self.row = row;
        self.frozen = Some(packet);
        self.page = Some(0);
        self.bytes_only = false;
    }

    fn detail<'a>(&self, history: &'a History) -> Option<&'a Packet> {
        let id = self.frozen?;
        history.packets.iter().find(|packet| packet.id == id)
    }

    fn export_document(&self, history: &History, recording: Option<&Recording>) -> Document {
        Document {
            format_version: 1,
            source: if recording.is_some() {
                "scope_history"
            } else {
                "manual_capture"
            },
            scope: recording.map(|recording| recording.scope_label().into()),
            selection: recording.and_then(Recording::component_label),
            filter: self.filter.clone(),
            sort: self.sort,
            evicted: if recording.is_some() {
                0
            } else {
                history.evicted
            },
            queue_dropped: recording
                .map_or_else(|| history.queue_dropped(), Recording::queue_dropped),
            kernel_dropped_reported: history.kernel_dropped,
        }
    }

    pub fn save_capture(&self, path: &Path, history: &History) -> io::Result<()> {
        let records = filtered(history, &self.filter, self.sort).map_err(io::Error::other)?;
        let document = self.export_document(history, None);
        export::write_new(path, |out| {
            stream_packets(out, &document, |write| {
                for packet in records {
                    write(packet)?;
                }
                Ok(())
            })
        })
    }

    pub fn prepare_export(&self, recording: &Recording) -> io::Result<PacketExport> {
        Ok(PacketExport {
            document: self.export_document(&recording.recent, Some(recording)),
            filter: Filter::parse(&self.filter).map_err(io::Error::other)?,
            source: recording.export_source()?,
        })
    }
}

pub(super) struct PacketExport {
    document: Document,
    filter: Filter,
    source: RecordedPackets,
}

impl PacketExport {
    pub fn save(self, path: &Path) -> io::Result<()> {
        let sort = self.document.sort;
        export::write_new(path, |out| {
            stream_packets(out, &self.document, |write| {
                self.source.write_sorted(
                    &self.filter,
                    |packet| {
                        let end = |endpoint, address: &Option<String>| {
                            let (scope, link) = endpoint_key(endpoint);
                            (scope.to_owned(), link.to_owned(), address.clone())
                        };
                        let group = match sort {
                            Sort::Sender => {
                                end(packet.sending_endpoint.as_ref(), &packet.metadata.source_ip)
                            }
                            Sort::Receiver => end(
                                packet.receiving_endpoint.as_ref(),
                                &packet.metadata.destination_ip,
                            ),
                            Sort::Protocol => {
                                (packet.metadata.protocol.to_string(), String::new(), None)
                            }
                            _ => (String::new(), String::new(), None),
                        };
                        let stamp = (packet.unix_seconds, packet.nanoseconds);
                        let stamp = if matches!(sort, Sort::Oldest) {
                            stamp
                        } else {
                            (u32::MAX - stamp.0, u32::MAX - stamp.1)
                        };
                        (group, stamp)
                    },
                    |packet| write(&packet),
                )
            })
        })
    }
}

fn stream_packets(
    out: &mut dyn Write,
    document: &Document,
    packets: impl FnOnce(&mut dyn FnMut(&Packet) -> io::Result<()>) -> io::Result<()>,
) -> io::Result<()> {
    let mut header = serde_json::to_vec_pretty(document)?;
    header.truncate(header.len().saturating_sub(2)); // closing newline and brace
    out.write_all(&header)?;
    out.write_all(b",\n  \"packets\": [")?;
    let mut first = true;
    packets(&mut |packet| {
        if !first {
            out.write_all(b",")?;
        }
        out.write_all(b"\n    ")?;
        serde_json::to_writer(&mut *out, packet)?;
        first = false;
        Ok(())
    })?;
    out.write_all(b"\n  ]\n}\n")
}

fn filter_candidates(
    input: &str,
    history: &History,
    recording: Option<&Recording>,
    scopes: &[Scope],
) -> Vec<Candidate> {
    let (before, token) = completion::token(input);
    let Some((key, prefix)) = token.split_once('=') else {
        let keys = [
            "from=",
            "to=",
            "type=",
            "direction=",
            "observed=",
            "after=",
            "before=",
        ];
        return completion::candidates(&token, keys.map(String::from), |key| {
            format!("{before}{key}")
        });
    };
    let endpoint = |value: &Endpoint| format!("{}/{}", value.namespace, value.interface);
    let mut values = match key {
        "direction" => vec!["in".into(), "out".into()],
        "type" => [
            "TCP", "UDP", "ICMP", "ICMPv6", "ARP", "IPv4", "IPv6", "VLAN", "ESP", "GRE",
        ]
        .map(String::from)
        .into(),
        "from" | "to" | "observed" => scopes
            .iter()
            .filter(|scope| recording.is_none_or(|recording| recording.includes_scope(scope)))
            .flat_map(|scope| {
                let namespace = std::iter::once(scope.name.clone());
                let interfaces = scope
                    .links
                    .iter()
                    .map(|link| format!("{}/{}", scope.name, link.name));
                namespace.chain(interfaces)
            })
            .collect(),
        _ => Vec::new(),
    };
    if matches!(key, "from" | "to") {
        values.extend(completion::addresses(
            scopes
                .iter()
                .filter(|scope| recording.is_none_or(|recording| recording.includes_scope(scope))),
            false,
        ));
    }
    for packet in history.packets.iter().rev().take(1024) {
        let meta = &packet.metadata;
        let add = match key {
            "from" => {
                values.extend(meta.source_ip.iter().chain(&meta.source_mac).cloned());
                values.extend(meta.source_port.map(|port| port.to_string()));
                packet.sending_endpoint.as_ref().map(endpoint)
            }
            "to" => {
                values.extend(
                    meta.destination_ip
                        .iter()
                        .chain(&meta.destination_mac)
                        .cloned(),
                );
                values.extend(meta.destination_port.map(|port| port.to_string()));
                packet.receiving_endpoint.as_ref().map(endpoint)
            }
            "observed" => Some(endpoint(&packet.observed)),
            "type" => Some(meta.protocol.to_string()),
            "after" | "before" => packet.timestamp_utc.get(..10).map(str::to_owned),
            _ => None,
        };
        values.extend(add);
    }
    if matches!(key, "type" | "direction") {
        let lower = prefix.to_ascii_lowercase();
        values.retain(|value| value.to_ascii_lowercase().starts_with(&lower));
        return completion::candidates("", values, |value| format!("{before}{key}={value} "));
    }
    let exact = values.iter().any(|value| value == prefix);
    let replace = |value: &str| format!("{before}{key}={} ", shell_words::quote(value));
    let mut matches = completion::candidates(prefix, values, replace);
    if exact {
        matches.insert(
            0,
            Candidate {
                value: replace(prefix),
                label: prefix.into(),
            },
        );
    }
    matches
}

fn display_end(
    endpoint: Option<&Endpoint>,
    ip: Option<&str>,
    mac: Option<&str>,
    port: Option<u16>,
) -> String {
    let name = endpoint.map(|end| format!("{}/{}", end.namespace, end.interface));
    let address = ip.or(mac).map(|addr| match port {
        Some(port) if addr.contains(':') => format!("[{addr}]:{port}"),
        Some(port) => format!("{addr}:{port}"),
        None => addr.to_string(),
    });
    match (name, address) {
        (Some(name), Some(address)) => format!("{name} ({address})"),
        (Some(value), None) | (None, Some(value)) => value,
        (None, None) => "?".into(),
    }
}

fn summary(packet: &Packet, compact: bool) -> String {
    let meta = &packet.metadata;
    let source = display_end(
        packet.sending_endpoint.as_ref(),
        meta.source_ip.as_deref(),
        meta.source_mac.as_deref(),
        meta.source_port,
    );
    let dest = display_end(
        packet.receiving_endpoint.as_ref(),
        meta.destination_ip.as_deref(),
        meta.destination_mac.as_deref(),
        meta.destination_port,
    );
    let direction = match packet.direction {
        Direction::In => "IN",
        Direction::Out => "OUT",
    };
    if compact {
        format!("{direction} {}  {source} → {dest}", meta.protocol)
    } else {
        format!(
            "{direction} {} {} B  {source} → {dest}",
            meta.protocol, packet.original_length
        )
    }
}

fn tail(input: &str, width: u16) -> String {
    let mut chars: Vec<_> = input.chars().rev().take(usize::from(width)).collect();
    chars.reverse();
    chars.into_iter().collect()
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    browser: &Browser,
    history: &History,
    recording: Option<&Recording>,
    scopes: &[Scope],
) -> HitAreas {
    let body = area;
    if matches!(browser.field, Field::Filter) {
        return draw_filter(frame, body, browser, history, recording, scopes);
    }
    if let Some(position) = browser.page {
        return draw_detail(
            frame,
            body,
            browser.detail(history),
            position,
            browser.bytes_only,
        );
    }
    if body.height < 4 {
        return HitAreas::default();
    }
    let row = |offset| Rect::new(body.x, body.y + offset, body.width, 1);
    let status = if let Some(recording) = recording {
        if recording.enabled() {
            format!(
                "Recording on · {} namespace listeners · {}",
                recording.listeners(),
                recording.scope_label()
            )
        } else {
            "Recording paused".into()
        }
    } else {
        history.active().map_or_else(
            || "Capture stopped".into(),
            |source| format!("Capturing {}/{}", source.namespace, source.interface),
        )
    };
    let records = filtered(history, &browser.filter, browser.sort);
    let matches = records.as_ref().map_or(0, |items| items.len());
    let count = if recording.is_some() {
        format!("{matches} packets")
    } else {
        format!(
            "{} retained · {} skipped",
            history.packets.len(),
            history.evicted + history.kernel_dropped + history.queue_dropped()
        )
    };
    frame.render_widget(
        Line::styled(format!("{status} · {count}"), theme::HEADING),
        row(0),
    );
    let sort = browser.sort.label();
    let toggle = if recording.is_some() {
        "Pause/Resume"
    } else {
        "Capture"
    };
    frame.render_widget(
        Line::styled(
            format!("/ Filter  ·  F3 {sort}  ·  F2 {toggle}  ·  Enter details"),
            theme::MUTED,
        ),
        row(1),
    );
    let input = match browser.field {
        Field::Advanced => format!(
            "Filter: {}▏",
            tail(&browser.filter_edit, body.width.saturating_sub(9))
        ),
        _ if !browser.filter.is_empty() => {
            let count = shell_words::split(&browser.filter)
                .unwrap_or_default()
                .len();
            format!(
                "{count} active {}",
                if count == 1 { "filter" } else { "filters" }
            )
        }
        _ => String::new(),
    };
    let next = 2 + u16::from(!input.is_empty());
    if !input.is_empty() {
        frame.render_widget(Line::styled(input, theme::FOCUSED), row(2));
    }
    let error = !browser.message.is_empty();
    let footer = if error {
        browser.message.as_str()
    } else if let Some(recording) = recording.filter(|j| !j.notice.is_empty()) {
        &recording.notice
    } else if !history.notice.is_empty() {
        &history.notice
    } else if matches!(browser.field, Field::Advanced) {
        "Tab/Shift+Tab complete · Enter applies · Esc cancels"
    } else {
        ""
    };
    frame.render_widget(
        Line::styled(
            footer,
            if error {
                ratatui::style::Style::default().fg(theme::ERROR)
            } else {
                theme::MUTED
            },
        ),
        row(body.height - 1),
    );
    let start = next + u16::from(body.height >= 13);
    let results = Rect::new(
        body.x,
        body.y + start,
        body.width,
        body.height
            .saturating_sub(start + u16::from(!footer.is_empty())),
    );
    if matches!(browser.field, Field::Advanced) {
        let choices = browser
            .completion
            .active(&browser.filter_edit)
            .map(<[_]>::to_vec)
            .unwrap_or_else(|| filter_candidates(&browser.filter_edit, history, recording, scopes));
        let selected = browser
            .completion
            .selected(&browser.filter_edit)
            .unwrap_or(0);
        completion::menu(frame, results, &choices, selected);
        return HitAreas::default();
    }

    let mut hits = HitAreas::default();
    match records {
        Ok(records) if records.is_empty() => frame.render_widget(
            Line::raw(if recording.is_some() {
                "No matching packets in this scope."
            } else {
                "No matching packets. Select an interface or connection and press F2."
            }),
            results,
        ),
        Ok(records) => {
            let selected = browser.row.min(records.len() - 1);
            let first = selected.saturating_sub(usize::from(results.height.saturating_sub(1)));
            for (index, packet) in records
                .iter()
                .enumerate()
                .skip(first)
                .take(usize::from(results.height))
            {
                let time = &packet.timestamp_utc;
                let text = summary(packet, results.width < 84);
                let line = if results.width >= 84 {
                    format!("{}  {text}", time.get(..23).unwrap_or(time))
                } else if results.width >= 58 {
                    format!("{}  {text}", time.get(11..19).unwrap_or(time))
                } else {
                    text
                };
                let bounds = row(start + (index - first) as u16);
                hits.packets.push((bounds, index, packet.id));
                frame.render_widget(
                    Line::styled(
                        line,
                        if index == selected {
                            theme::SELECTED
                        } else {
                            Default::default()
                        },
                    ),
                    bounds,
                );
            }
        }
        Err(error) => frame.render_widget(Line::raw(error), results),
    }
    hits
}

fn detail_lines(packet: &Packet) -> Vec<Line<'static>> {
    let meta = &packet.metadata;
    let heading = |label: &'static str| Line::styled(label, theme::HEADING);
    let property = |label: &'static str, value: String| {
        Line::from(vec![
            ratatui::text::Span::styled(format!("  {label:<11} "), theme::MUTED),
            ratatui::text::Span::raw(value),
        ])
    };
    let link_type = match packet.link_type {
        1 => "Ethernet",
        101 => "Raw IP",
        113 => "Linux cooked",
        276 => "Linux cooked v2",
        _ => "Other",
    };
    let mut lines = vec![
        heading("Capture"),
        property("Time (UTC)", packet.timestamp_utc.clone()),
        property(
            "Observed",
            format!(
                "{}/{}  ·  ifindex {}",
                packet.observed.namespace, packet.observed.interface, packet.observed_ifindex
            ),
        ),
        property(
            "Frame",
            format!(
                "{} / {} bytes",
                packet.captured_length, packet.original_length
            ),
        ),
        property("Link type", format!("{} · {link_type}", packet.link_type)),
        Line::default(),
        heading("Endpoints"),
        property(
            "Source",
            display_end(
                packet.sending_endpoint.as_ref(),
                meta.source_ip.as_deref(),
                meta.source_mac.as_deref(),
                meta.source_port,
            ),
        ),
        property(
            "Destination",
            display_end(
                packet.receiving_endpoint.as_ref(),
                meta.destination_ip.as_deref(),
                meta.destination_mac.as_deref(),
                meta.destination_port,
            ),
        ),
    ];
    if packet.veth_peer_inferred {
        lines.push(property("Peer", "Inferred from the veth connection".into()));
    }
    lines.extend([Line::default(), heading("Decoded headers")]);
    for (name, value) in [
        ("Source MAC", meta.source_mac.clone()),
        ("Dest. MAC", meta.destination_mac.clone()),
        ("EtherType", meta.ethertype.map(|n| format!("0x{n:04x}"))),
        (
            "VLAN",
            (!meta.vlan_ids.is_empty()).then(|| {
                meta.vlan_ids
                    .iter()
                    .map(u16::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            }),
        ),
        ("IP protocol", meta.ip_protocol.map(|n| n.to_string())),
        ("Hop limit", meta.hop_limit.map(|n| n.to_string())),
        (
            "IP class",
            meta.ip_traffic_class.map(|n| format!("0x{n:02x}")),
        ),
        ("IPv4 ID", meta.ipv4_id.map(|n| format!("0x{n:04x}"))),
        ("TCP flags", meta.tcp_flags.map(|n| format!("0x{n:03x}"))),
        ("TCP seq", meta.tcp_sequence.map(|n| n.to_string())),
        ("TCP ACK", meta.tcp_acknowledgment.map(|n| n.to_string())),
        ("TCP window", meta.tcp_window.map(|n| n.to_string())),
        ("UDP length", meta.udp_length.map(|n| n.to_string())),
        ("ICMP type", meta.icmp_type.map(|n| n.to_string())),
        ("ICMP code", meta.icmp_code.map(|n| n.to_string())),
        ("ARP op", meta.arp_operation.map(|n| n.to_string())),
    ] {
        if let Some(value) = value {
            lines.push(property(name, value));
        }
    }
    lines
}

fn draw_detail(
    frame: &mut Frame,
    area: Rect,
    packet: Option<&Packet>,
    position: usize,
    bytes: bool,
) -> HitAreas {
    let mut hits = HitAreas::default();
    if area.height < 3 {
        return hits;
    }
    let row = |offset| Rect::new(area.x, area.y + offset, area.width, 1);
    let Some(packet) = packet else {
        frame.render_widget(
            Line::raw("This packet has left the cache.  Esc returns to packets."),
            row(0),
        );
        return hits;
    };
    let direction = match packet.direction {
        Direction::In => "IN",
        Direction::Out => "OUT",
    };
    frame.render_widget(
        Line::styled(
            format!(
                "{direction} {}    {} bytes",
                packet.metadata.protocol, packet.captured_length
            ),
            theme::FOCUSED,
        ),
        row(0),
    );
    let [summary_tab, bytes_tab, _] = Layout::horizontal([
        Constraint::Length(13),
        Constraint::Length(10),
        Constraint::Min(0),
    ])
    .areas(row(1));
    hits.summary_tab = summary_tab;
    hits.bytes_tab = bytes_tab;
    for (label, active, bounds) in [
        ("Summary", !bytes, summary_tab),
        ("Bytes", bytes, bytes_tab),
    ] {
        let label = if active {
            format!("[ {label} ]")
        } else {
            format!("  {label}")
        };
        frame.render_widget(
            Line::styled(label, if active { theme::FOCUSED } else { theme::MUTED }),
            bounds,
        );
    }
    let visible = usize::from(area.height.saturating_sub(3));
    if bytes {
        let foot = row(area.height - 1);
        let stride = match area.width {
            142.. => 32,
            55.. => 16,
            30.. => 8,
            _ => 4,
        };
        hits.page_bytes = stride * visible;
        let max = packet.bytes().len().saturating_sub(1);
        let page = hits.page_bytes.max(1);
        let offset = position.min(max) / page * page;
        let end = (offset + hits.page_bytes).min(packet.bytes().len());
        for (index, chunk) in packet.bytes()[offset..end].chunks(stride).enumerate() {
            let hex = chunk
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(" ");
            let mut spans = vec![
                ratatui::text::Span::styled(
                    format!("{:06x}  ", offset + index * stride),
                    theme::MUTED,
                ),
                ratatui::text::Span::raw(format!("{hex:<width$}", width = stride * 3 - 1)),
            ];
            if area.width >= 72 {
                let ascii: String = chunk
                    .iter()
                    .map(|&byte| {
                        if (0x20..=0x7e).contains(&byte) {
                            char::from(byte)
                        } else {
                            '·'
                        }
                    })
                    .collect();
                spans.push(ratatui::text::Span::styled(
                    format!("  │{ascii}│"),
                    theme::MUTED,
                ));
            }
            frame.render_widget(Line::from(spans), row(2 + index as u16));
        }
        frame.render_widget(
            Line::styled(
                format!(
                    "Bytes {offset}–{end} / {}   ↑↓ page · Tab/Shift+Tab summary",
                    packet.bytes().len()
                ),
                theme::MUTED,
            ),
            foot,
        );
    } else {
        let details = Paragraph::new(detail_lines(packet)).wrap(Wrap { trim: false });
        hits.detail_rows = visible;
        hits.detail_max_scroll = details.line_count(area.width).saturating_sub(visible);
        let first = position.min(hits.detail_max_scroll) as u16;
        frame.render_widget(
            details.scroll((first, 0)),
            Rect::new(area.x, area.y + 2, area.width, visible as u16),
        );
        frame.render_widget(
            Line::styled("↑↓ Scroll · Tab/Shift+Tab bytes · Esc back", theme::MUTED),
            row(area.height - 1),
        );
    }
    hits
}

fn draw_filter(
    frame: &mut Frame,
    area: Rect,
    browser: &Browser,
    history: &History,
    recording: Option<&Recording>,
    scopes: &[Scope],
) -> HitAreas {
    let mut hits = HitAreas::default();
    if area.height < 3 {
        return hits;
    }
    let row = |offset| Rect::new(area.x, area.y + offset, area.width, 1);
    frame.render_widget(Line::styled("Filter packets", theme::HEADING), row(0));
    let value = &browser.filter_values[browser.filter_field];
    let options = browser
        .completion
        .active(value)
        .map(<[_]>::to_vec)
        .unwrap_or_else(|| browser.guided_choices(history, recording, scopes));
    let suggestion_space = (options.len().min(4) as u16).min((area.height - 3) / 2);
    let field_space = (area.height - 2 - suggestion_space).min(FILTER_FIELDS.len() as u16);
    let first = browser
        .filter_field
        .saturating_sub(usize::from(field_space - 1));
    for (offset, (index, (_, label))) in FILTER_FIELDS
        .iter()
        .enumerate()
        .skip(first)
        .take(usize::from(field_space))
        .enumerate()
    {
        let bounds = row(1 + offset as u16);
        let current = index == browser.filter_field;
        let value = &browser.filter_values[index];
        let cue = if matches!(index, 5 | 6) {
            "YYYY-MM-DD"
        } else {
            "Any"
        };
        let suffix = if current { "▏" } else { "" };
        let text = if value.is_empty() && !current {
            cue
        } else {
            value
        };
        let line = format!(
            "{}{label:<12} {}{suffix}",
            if current { "▸ " } else { "  " },
            tail(text, area.width.saturating_sub(16))
        );
        frame.render_widget(
            Line::styled(
                line,
                if current {
                    theme::FOCUSED
                } else {
                    theme::MUTED
                },
            ),
            bounds,
        );
        hits.fields.push((bounds, index));
    }
    let choices = Rect::new(
        area.x + area.width.min(15),
        area.y + 1 + field_space,
        area.width.saturating_sub(15),
        suggestion_space,
    );
    hits.choices = completion::menu(
        frame,
        choices,
        &options,
        browser.completion.selected(value).unwrap_or(0),
    );
    let (note, style) = if !browser.message.is_empty() {
        (
            browser.message.as_str(),
            ratatui::style::Style::default().fg(theme::ERROR),
        )
    } else if area.width >= 76 {
        (
            "↑↓ field · Tab/Shift+Tab complete · Ctrl-X clear · Enter apply · Esc cancel",
            theme::MUTED,
        )
    } else {
        ("↑↓ field · Tab/Shift+Tab · Enter · Esc", theme::MUTED)
    };
    frame.render_widget(Line::styled(note, style), row(area.height - 1));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_details_wrap_and_hex_paging_uses_the_visible_viewport() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut terminal = Terminal::new(TestBackend::new(105, 20)).unwrap();
        let mut history = History::default();
        history.remember(crate::packet::test_packet(vec![b'A'; 390]));
        let mut browser = Browser::default();
        let mut hits = HitAreas::default();
        browser.key(KeyEvent::from(KeyCode::Enter), &history, None, &[], &hits);
        terminal
            .draw(|f| hits = render(f, f.area(), &browser, &history, None, &[]))
            .unwrap();
        assert!(hits.detail_rows > 0);
        browser.key(KeyEvent::from(KeyCode::Tab), &history, None, &[], &hits);
        terminal
            .draw(|f| hits = render(f, f.area(), &browser, &history, None, &[]))
            .unwrap();
        assert_eq!(hits.page_bytes, 17 * 16);
        browser.key(
            KeyEvent::from(KeyCode::PageDown),
            &history,
            None,
            &[],
            &hits,
        );
        assert_eq!(browser.page, Some(17 * 16));
        terminal
            .draw(|f| hits = render(f, f.area(), &browser, &history, None, &[]))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let line: String = (0..105).map(|x| buffer[(x, 2)].symbol()).collect();
        assert!(line.starts_with("000110") && line.contains("│AAAAAAAAAAAAAAAA│"));
        browser.key(KeyEvent::from(KeyCode::BackTab), &history, None, &[], &hits);
        assert!(!browser.bytes_only && browser.showing_detail());
    }

    #[test]
    fn guided_filter_applies_completed_values_and_cancel_keeps_previous_filter() {
        let mut browser = Browser::default();
        let snapshot = crate::model::demo();
        let history = History::default();
        let press = |browser: &mut Browser, key| {
            browser.key(
                KeyEvent::new(key, KeyModifiers::NONE),
                &history,
                None,
                &snapshot.scopes,
                &HitAreas::default(),
            );
        };
        press(&mut browser, KeyCode::Char('/'));
        for ch in ['i', 'c'] {
            press(&mut browser, KeyCode::Char(ch));
        }
        press(&mut browser, KeyCode::Tab);
        press(&mut browser, KeyCode::Down);
        for ch in "blue/eth-blue".chars() {
            press(&mut browser, KeyCode::Char(ch));
        }
        press(&mut browser, KeyCode::Enter);
        assert_eq!(browser.filter, "type=ICMP from=blue/eth-blue");
        press(&mut browser, KeyCode::Char('/'));
        browser.input().unwrap().clear();
        press(&mut browser, KeyCode::Esc);
        assert_eq!(browser.filter, "type=ICMP from=blue/eth-blue");
    }

    #[test]
    fn filter_completion_cycles_in_both_directions_and_arrows_move_fields() {
        let mut browser = Browser::default();
        let history = History::default();
        let hits = HitAreas::default();
        browser.key(
            KeyEvent::from(KeyCode::Char('/')),
            &history,
            None,
            &[],
            &hits,
        );
        let choices = browser.guided_choices(&history, None, &[]);
        for (key, expected) in [
            (KeyCode::BackTab, &choices.last().unwrap().value),
            (KeyCode::Tab, &choices[0].value),
            (KeyCode::BackTab, &choices.last().unwrap().value),
        ] {
            browser.key(KeyEvent::from(key), &history, None, &[], &hits);
            assert_eq!(browser.filter_field, 0);
            assert_eq!(&browser.filter_values[0], expected);
        }
        browser.key(KeyEvent::from(KeyCode::Down), &history, None, &[], &hits);
        assert_eq!(browser.filter_field, 1);
        browser.key(KeyEvent::from(KeyCode::Esc), &history, None, &[], &hits);
        browser.key(KeyEvent::from(KeyCode::F(5)), &history, None, &[], &hits);
        let choices = filter_candidates("", &history, None, &[]);
        browser.key(KeyEvent::from(KeyCode::BackTab), &history, None, &[], &hits);
        assert_eq!(browser.filter_edit, choices.last().unwrap().value);
        browser.key(KeyEvent::from(KeyCode::Tab), &history, None, &[], &hits);
        assert_eq!(browser.filter_edit, choices[0].value);
    }

    #[test]
    fn completes_filter_keys_values_and_quoted_interfaces() {
        let history = History::default();
        let mut snapshot = crate::model::demo();
        snapshot.scopes[1].name = "lab blue".into();
        let choices = |input| filter_candidates(input, &history, None, &snapshot.scopes);
        assert_eq!(choices("typ")[0].value, "type=");
        assert_eq!(choices("type=icm")[0].value, "type=ICMP ");
        assert_eq!(
            choices("type=TCP from='lab blue/eth")[0].value,
            "type=TCP from='lab blue/eth-blue' "
        );
        assert!(Filter::parse(&choices("type=TCP from='lab blue/eth")[0].value).is_ok());
        assert_eq!(choices("to=10.42.0.2")[0].value, "to=10.42.0.2 ");
    }

    #[test]
    fn filters_validate_utc_dates_and_require_known_fields() {
        assert_eq!(parse_time("2023-11-14T22:13:20Z"), Ok(1_700_000_000));
        assert_eq!(parse_time("2024-02-29"), Ok(1_709_164_800));
        assert!(parse_time("2023-02-29").is_err());
        assert!(parse_time("2025-06-01T02:00:00+02:00").is_err());
        assert!(
            Filter::parse("from='lab blue/eth0' to=192.0.2.1 type=ICMP after=2023-11-14").is_ok()
        );
        assert!(Filter::parse("after=2023-11-14 before=2023-11-13").is_err());
        assert!(Filter::parse("destination=192.0.2.1").is_err());
    }
}
