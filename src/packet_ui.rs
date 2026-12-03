use crate::{
    completion::{self, Candidate},
    export,
    model::Scope,
    packet::{Direction, Endpoint, History, Packet},
    packet_journal::Journal,
    theme,
};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::{
    layout::Rect,
    text::Line,
    widgets::{Paragraph, Wrap},
    Frame,
};
use serde::Serialize;
use std::{ffi::CString, path::Path};

#[derive(Default)]
enum Field {
    #[default]
    List,
    Filter,
    Advanced,
    Path,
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
    path: String,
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
            path: "packets.json".into(),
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
    RefreshJournal,
    Saved(String),
}

#[derive(Default)]
pub(super) struct HitAreas {
    fields: Vec<(Rect, usize)>,
    choices: Vec<(Rect, String)>,
}

#[derive(Default)]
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
struct Document<'a> {
    format_version: u8,
    source: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<String>,
    filter: &'a str,
    sort: Sort,
    evicted: u64,
    queue_dropped: u64,
    kernel_dropped_reported: u64,
    packets: Vec<&'a Packet>,
}

impl Browser {
    pub fn click(&mut self, point: ratatui::layout::Position, hits: &HitAreas) {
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

    pub fn journal() -> Self {
        Self {
            path: "scope-packets.json".into(),
            ..Self::default()
        }
    }

    pub fn journal_filter(&mut self) -> Filter {
        self.row = 0;
        self.page = None;
        self.frozen = None;
        Filter::parse(&self.filter).unwrap_or_default()
    }

    pub fn input(&mut self) -> Option<&mut String> {
        match self.field {
            Field::Filter => Some(&mut self.filter_values[self.filter_field]),
            Field::Advanced => Some(&mut self.filter_edit),
            Field::Path => Some(&mut self.path),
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
        journal: Option<&Journal>,
        scopes: &[Scope],
    ) -> Vec<Candidate> {
        let key = FILTER_FIELDS[self.filter_field].0;
        let (before, prefix) = completion::token(&self.filter_values[self.filter_field]);
        filter_candidates(
            &format!("{key}={}", shell_words::quote(&prefix)),
            history,
            journal,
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
        journal: Option<&Journal>,
        scopes: &[Scope],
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
            (Field::Filter, KeyCode::Up | KeyCode::Down | KeyCode::BackTab) => {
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
            (Field::Filter, KeyCode::Tab) => {
                let candidates = self.guided_choices(history, journal, scopes);
                if !self
                    .completion
                    .apply(&mut self.filter_values[self.filter_field], |_| candidates)
                {
                    self.filter_field = (self.filter_field + 1) % FILTER_FIELDS.len();
                }
                return Request::Stay;
            }
            (Field::Advanced, KeyCode::Tab) => {
                self.completion.apply(&mut self.filter_edit, |input| {
                    filter_candidates(input, history, journal, scopes)
                });
                self.message.clear();
                return Request::Stay;
            }
            (Field::Path, KeyCode::Tab) => {
                self.completion.apply(&mut self.path, completion::paths);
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
                    return if journal.is_some() {
                        Request::RefreshJournal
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
                KeyCode::Enter => {
                    let result = self.save(history, journal);
                    self.message = match result {
                        Ok(()) => {
                            self.field = Field::List;
                            return Request::Saved(self.path.clone());
                        }
                        Err(error) => format!("Export failed: {error}"),
                    };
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
            KeyCode::F(4) => {
                self.field = Field::Path;
                self.message.clear();
            }
            KeyCode::Char('/') => self.begin_filter(false),
            KeyCode::F(5) => self.begin_filter(true),
            KeyCode::Tab if self.page.is_some() => self.bytes_only = !self.bytes_only,
            KeyCode::Enter => {
                if self.page.take().is_none() {
                    if let Ok(records) = filtered(history, &self.filter, self.sort) {
                        if let Some(packet) =
                            records.get(self.row.min(records.len().saturating_sub(1)))
                        {
                            self.frozen = Some(packet.id);
                            self.page = Some(0);
                            self.bytes_only = false;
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
                if let Some(page) = self.page {
                    let total = self
                        .detail(history)
                        .map_or(1, |packet| packet.bytes().len().div_ceil(64).max(1));
                    self.page = Some(page.saturating_add_signed(movement).min(total - 1));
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

    fn detail<'a>(&self, history: &'a History) -> Option<&'a Packet> {
        let id = self.frozen?;
        history.packets.iter().find(|packet| packet.id == id)
    }

    fn save(&self, history: &History, journal: Option<&Journal>) -> Result<(), String> {
        let mut archive = Vec::new();
        let packets = if let Some(journal) = journal {
            let filter = Filter::parse(&self.filter)?;
            journal
                .records(|packet| {
                    if filter.matches(&packet) {
                        archive.push(packet);
                    }
                })
                .map_err(|error| error.to_string())?;
            let mut packets: Vec<_> = archive.iter().collect();
            sort_records(&mut packets, self.sort);
            packets
        } else {
            filtered(history, &self.filter, self.sort)?
        };
        export::save(
            Path::new(&self.path),
            &Document {
                format_version: 1,
                source: if journal.is_some() {
                    "scope_journal"
                } else {
                    "manual_capture"
                },
                scope: journal.map(Journal::scope_label),
                selection: journal.and_then(Journal::component_label),
                filter: &self.filter,
                sort: self.sort,
                evicted: if journal.is_some() {
                    0
                } else {
                    history.evicted
                },
                queue_dropped: journal
                    .map_or_else(|| history.queue_dropped(), Journal::queue_dropped),
                kernel_dropped_reported: history.kernel_dropped,
                packets,
            },
        )
        .map_err(|error| error.to_string())
    }
}

fn filter_candidates(
    input: &str,
    history: &History,
    journal: Option<&Journal>,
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
            .filter(|scope| journal.is_none_or(|journal| journal.includes_scope(scope)))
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
                .filter(|scope| journal.is_none_or(|journal| journal.includes_scope(scope))),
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
    journal: Option<&Journal>,
    scopes: &[Scope],
) -> HitAreas {
    let body = area;
    if matches!(browser.field, Field::Filter) {
        return draw_filter(frame, body, browser, history, journal, scopes);
    }
    if body.height < 4 {
        return HitAreas::default();
    }
    let row = |offset| Rect::new(body.x, body.y + offset, body.width, 1);
    let status = if let Some(journal) = journal {
        if journal.enabled() {
            format!(
                "Journal on · {} namespace listeners · {}",
                journal.listeners(),
                journal.scope_label()
            )
        } else {
            "Journal paused".into()
        }
    } else {
        history.active().map_or_else(
            || "Capture stopped".into(),
            |source| format!("Capturing {}/{}", source.namespace, source.interface),
        )
    };
    let records = filtered(history, &browser.filter, browser.sort);
    let matches = records.as_ref().map_or(0, |items| items.len());
    let count = if journal.is_some() {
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
    let toggle = if journal.is_some() {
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
        Field::Path => format!(
            "Save: {}▏",
            tail(&browser.path, body.width.saturating_sub(7))
        ),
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
    } else if let Some(journal) = journal.filter(|j| !j.notice.is_empty()) {
        &journal.notice
    } else if !history.notice.is_empty() {
        &history.notice
    } else if matches!(browser.field, Field::Path) {
        "Enter saves matching records · Tab completes the path · Ctrl-U clears"
    } else if matches!(browser.field, Field::Advanced) {
        "Tab completes · Enter applies · Esc cancels"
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
            .unwrap_or_else(|| filter_candidates(&browser.filter_edit, history, journal, scopes));
        let selected = browser
            .completion
            .selected(&browser.filter_edit)
            .unwrap_or(0);
        completion::menu(frame, results, &choices, selected);
        return HitAreas::default();
    }
    if let Some(page) = browser.page {
        let mut lines = Vec::new();
        if let Some(packet) = browser.detail(history) {
            lines.push(Line::styled(packet.timestamp_utc.as_str(), theme::HEADING));
            if !browser.bytes_only {
                lines.push(Line::raw(summary(packet, false)));
                lines.push(Line::raw(format!(
                    "Link type {} · captured {}/{} bytes",
                    packet.link_type, packet.captured_length, packet.original_length
                )));
                let meta = &packet.metadata;
                if let (Some(source), Some(destination)) = (&meta.source_mac, &meta.destination_mac)
                {
                    lines.push(Line::raw(format!("MAC {source} → {destination}")));
                }
                if let Some(ttl) = meta.hop_limit {
                    lines.push(Line::raw(format!(
                        "TTL/hop limit {ttl} · VLAN tags {:?}",
                        meta.vlan_ids
                    )));
                }
                if let (Some(flags), Some(seq), Some(ack)) =
                    (meta.tcp_flags, meta.tcp_sequence, meta.tcp_acknowledgment)
                {
                    lines.push(Line::raw(format!(
                        "TCP flags {flags:#05x} · seq {seq} · ack {ack}"
                    )));
                } else if let (Some(kind), Some(code)) = (meta.icmp_type, meta.icmp_code) {
                    lines.push(Line::raw(format!("ICMP type {kind} · code {code}")));
                } else if let Some(length) = meta.udp_length {
                    lines.push(Line::raw(format!("UDP length {length}")));
                } else if let Some(operation) = meta.arp_operation {
                    lines.push(Line::raw(format!("ARP operation {operation}")));
                }
            }
            let start = page * 64;
            lines.push(Line::styled(
                format!("Bytes at offset {start}  ·  ↑/↓ page  ·  Tab toggles headers"),
                theme::MUTED,
            ));
            for (index, chunk) in packet
                .bytes()
                .get(start..)
                .unwrap_or_default()
                .chunks(16)
                .take(4)
                .enumerate()
            {
                lines.push(Line::raw(format!(
                    "{:06x}  {}",
                    start + index * 16,
                    chunk
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                )));
            }
        } else {
            lines.push(Line::raw("This packet is no longer retained."));
        }
        frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), results);
        return HitAreas::default();
    }

    match records {
        Ok(records) if records.is_empty() => frame.render_widget(
            Line::raw(if journal.is_some() {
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
                frame.render_widget(
                    Line::styled(
                        line,
                        if index == selected {
                            theme::SELECTED
                        } else {
                            Default::default()
                        },
                    ),
                    row(start + (index - first) as u16),
                );
            }
        }
        Err(error) => frame.render_widget(Line::raw(error), results),
    }
    HitAreas::default()
}

fn draw_filter(
    frame: &mut Frame,
    area: Rect,
    browser: &Browser,
    history: &History,
    journal: Option<&Journal>,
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
        .unwrap_or_else(|| browser.guided_choices(history, journal, scopes));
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
    } else if area.width >= 65 {
        (
            "↑↓ field · Tab complete · Ctrl-X clear · Enter apply · Esc cancel",
            theme::MUTED,
        )
    } else {
        ("↑↓ field · Tab · Enter · Esc", theme::MUTED)
    };
    frame.render_widget(Line::styled(note, style), row(area.height - 1));
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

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
