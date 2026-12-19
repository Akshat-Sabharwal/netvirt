use crate::model::Scope;
use ratatui::{layout::Rect, text::Line, Frame};

/// A completion replaces the current token without changing earlier arguments.
#[derive(Clone)]
pub(super) struct Candidate {
    pub value: String,
    pub label: String,
}

#[derive(Default)]
pub(super) struct Cycle {
    last: String,
    choices: Vec<Candidate>,
    index: usize,
}

impl Cycle {
    pub fn apply(
        &mut self,
        input: &mut String,
        reverse: bool,
        choices: impl FnOnce(&str) -> Vec<Candidate>,
    ) -> bool {
        self.apply_at(input, None, reverse, choices)
    }

    pub fn apply_at(
        &mut self,
        input: &mut String,
        first: Option<usize>,
        reverse: bool,
        choices: impl FnOnce(&str) -> Vec<Candidate>,
    ) -> bool {
        let active = !self.choices.is_empty() && self.last == *input;
        if !active {
            self.choices = choices(input);
        }
        let count = self.choices.len();
        if count == 0 {
            return false;
        }
        self.index = match first {
            Some(index) => index % count,
            None if active => crate::cycle_index(self.index, reverse, count),
            None if reverse => count - 1,
            None => 0,
        };
        let Some(choice) = self.choices.get(self.index) else {
            return false;
        };
        input.clone_from(&choice.value);
        self.last.clone_from(input);
        if self.choices.len() == 1 {
            self.reset();
        }
        true
    }

    pub fn active(&self, input: &str) -> Option<&[Candidate]> {
        (self.choices.len() > 1 && self.last == input).then_some(&self.choices)
    }

    pub fn reset(&mut self) {
        self.choices.clear();
    }

    pub fn selected(&self, input: &str) -> Option<usize> {
        self.active(input).map(|_| self.index)
    }
}

pub(super) fn menu(
    frame: &mut Frame,
    area: Rect,
    choices: &[Candidate],
    selected: usize,
) -> Vec<(Rect, String)> {
    let first = selected.saturating_sub(usize::from(area.height.saturating_sub(1)));
    choices
        .iter()
        .enumerate()
        .skip(first)
        .take(usize::from(area.height))
        .map(|(index, choice)| {
            let row = Rect::new(area.x, area.y + (index - first) as u16, area.width, 1);
            let active = index == selected;
            let style = if active {
                crate::theme::SELECTED
            } else {
                crate::theme::MUTED
            };
            frame.render_widget(
                Line::styled(
                    format!("{} {}", if active { "▸" } else { " " }, choice.label),
                    style,
                ),
                row,
            );
            (row, choice.value.clone())
        })
        .collect()
}

pub(super) fn candidates(
    prefix: &str,
    values: impl IntoIterator<Item = String>,
    replace: impl Fn(&str) -> String,
) -> Vec<Candidate> {
    let mut values: Vec<_> = values
        .into_iter()
        .filter(|value| value.starts_with(prefix) && value != prefix)
        .collect();
    values.sort_unstable();
    values.dedup();
    values
        .into_iter()
        .take(128)
        .map(|label| Candidate {
            value: replace(&label),
            label,
        })
        .collect()
}

/// Editors append at the end. Find the last token while respecting quotes and escapes.
pub(super) fn token(input: &str) -> (&str, String) {
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    for (index, ch) in input.char_indices() {
        if escaped {
            escaped = false;
        } else if ch == '\\' && quote != Some('\'') {
            escaped = true;
        } else if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
        } else if matches!(ch, '\'' | '"') {
            quote = Some(ch);
        } else if ch.is_whitespace() {
            start = index + ch.len_utf8();
        }
    }
    let part = &input[start..];
    let prefix = shell_words::split(part)
        .ok()
        .and_then(|mut words| words.pop())
        .unwrap_or_else(|| part.replace(['\'', '"'], ""));
    (&input[..start], prefix)
}

pub(super) fn paths(input: &str) -> Vec<Candidate> {
    let (parent, prefix) = input
        .rsplit_once('/')
        .map_or(("", input), |(dir, name)| (&input[..dir.len() + 1], name));
    let Ok(entries) = std::fs::read_dir(if parent.is_empty() { "." } else { parent }) else {
        return Vec::new();
    };
    candidates(
        prefix,
        entries.flatten().filter_map(|entry| {
            let mut name = entry.file_name().into_string().ok()?;
            if name.starts_with('.') && !prefix.starts_with('.') {
                return None;
            }
            if entry.path().is_dir() {
                name.push('/');
            }
            Some(name)
        }),
        |name| format!("{parent}{name}"),
    )
}

const PROGRAMS: &[&str] = &["ip", "bridge", "tc", "nft", "ping", "ping6", "sysctl"];
const IP_OBJECTS: &[&str] = &[
    "address", "link", "route", "rule", "neigh", "netns", "monitor",
];

pub(super) fn native(input: &str, current: &Scope, scopes: &[&Scope]) -> Vec<Candidate> {
    let (before, prefix) = token(input);
    let Ok(words) = shell_words::split(before) else {
        return Vec::new();
    };
    let list = |values: &[&str]| {
        values
            .iter()
            .map(|value| value.to_string())
            .collect::<Vec<_>>()
    };
    let named = || {
        scopes
            .iter()
            .filter(|scope| !scope.current)
            .map(|scope| scope.name.clone())
            .collect()
    };
    let namespace = words
        .windows(2)
        .find(|pair| matches!(pair[0].as_str(), "-n" | "-netns"))
        .map(|pair| pair[1].as_str());
    let scope = scopes.iter().copied().find(|scope| {
        namespace.map_or_else(
            || scope.name == current.name && scope.current == current.current,
            |name| scope.name == name && !scope.current,
        )
    });
    let interfaces = || {
        scope
            .into_iter()
            .flat_map(|scope| &scope.links)
            .map(|link| link.name.clone())
            .collect()
    };
    let last = words.last().map(String::as_str);
    let program = words.first().map(String::as_str);
    let options: Vec<String> = match program {
        None => list(PROGRAMS),
        Some("ip") => {
            let (objects, _, _) = crate::system::ip_options(&words[1..]);
            match (objects.first().map(String::as_str), last) {
                (_, Some("-n" | "-netns" | "netns"))
                    if objects.len() != 1 || last != Some("netns") =>
                {
                    named()
                }
                (_, Some("dev" | "iif" | "oif" | "master")) => interfaces(),
                (None, _) if prefix.starts_with('-') => {
                    list(&["-4", "-6", "-br", "-d", "-j", "-n", "-s"])
                }
                (None, _) => list(IP_OBJECTS),
                (Some("netns"), _) if objects.len() == 1 => {
                    list(&["list", "add", "delete", "exec", "list-id"])
                }
                (Some("netns"), Some("delete" | "exec")) => named(),
                (Some("link"), _) if objects.len() == 1 => list(&["show", "add", "delete", "set"]),
                (Some("address"), _) if objects.len() == 1 => {
                    list(&["show", "add", "delete", "replace"])
                }
                (Some("route" | "neigh"), _) if objects.len() == 1 => {
                    list(&["show", "add", "delete", "replace", "get"])
                }
                (Some("rule"), _) if objects.len() == 1 => list(&["show", "add", "delete"]),
                (Some("monitor"), _) if objects.len() == 1 => {
                    list(&["link", "address", "route", "rule", "neigh"])
                }
                (Some("link"), Some("type")) => {
                    list(&["veth", "bridge", "dummy", "vlan", "vrf", "vxlan"])
                }
                (Some("link"), Some("link")) => interfaces(),
                (Some("link"), Some("set" | "show" | "delete")) => {
                    let mut values: Vec<_> = interfaces();
                    values.extend(list(&["dev", "type"]));
                    values
                }
                (_, Some("table")) => routing_tables(scope.into_iter()),
                (_, Some("via" | "src")) => addresses(scope.into_iter(), false),
                (Some(_), _) => list(&["dev", "via", "table", "scope", "metric", "up", "down"]),
            }
        }
        Some("bridge") if words.len() == 1 => list(&["link", "fdb", "vlan", "mdb", "monitor"]),
        Some("tc") if words.len() == 1 => list(&["qdisc", "class", "filter", "chain"]),
        Some("bridge" | "tc") if last == Some("dev") => interfaces(),
        Some("bridge" | "tc") => list(&["show", "add", "delete", "replace", "dev"]),
        Some("nft") if words.len() == 1 => {
            list(&["list", "add", "delete", "insert", "replace", "flush"])
        }
        Some("nft") => list(&[
            "ruleset", "table", "tables", "chain", "chains", "rule", "set",
        ]),
        Some("ping" | "ping6") if last == Some("-I") => interfaces(),
        Some("ping" | "ping6") if prefix.starts_with('-') => {
            list(&["-4", "-6", "-c", "-I", "-n", "-W"])
        }
        Some("ping" | "ping6") => addresses(scopes.iter().copied(), false),
        Some("sysctl") => list(&["-w", "net.ipv4.ip_forward", "net.ipv6.conf.all.forwarding"]),
        _ => Vec::new(),
    };
    let exact = options.iter().any(|option| option == &prefix);
    let mut matches = candidates(&prefix, options, |value| {
        format!("{before}{} ", shell_words::quote(value))
    });
    if exact {
        matches.insert(
            0,
            Candidate {
                value: format!("{before}{} ", shell_words::quote(&prefix)),
                label: prefix,
            },
        );
    }
    matches
}

pub(super) fn addresses<'a>(scopes: impl Iterator<Item = &'a Scope>, cidr: bool) -> Vec<String> {
    scopes
        .flat_map(|scope| &scope.links)
        .flat_map(|link| &link.addresses)
        .map(|address| {
            if cidr {
                address.clone()
            } else {
                address.split('/').next().unwrap_or(address).into()
            }
        })
        .collect()
}

pub(super) fn routing_tables<'a>(scopes: impl Iterator<Item = &'a Scope>) -> Vec<String> {
    let mut tables = vec!["main".into(), "local".into(), "default".into()];
    for scope in scopes {
        for entry in scope.routes.iter().chain(&scope.rules) {
            if let Some(table) = entry["table"].as_str() {
                tables.push(table.into());
            } else if let Some(table) = entry["table"].as_u64() {
                tables.push(table.to_string());
            }
        }
    }
    tables
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_quoted_token_and_keeps_previous_words() {
        assert_eq!(
            token("type=TCP from='lab router/et"),
            ("type=TCP ", "from=lab router/et".into())
        );
        assert_eq!(token("ip route "), ("ip route ", String::new()));
    }

    #[test]
    fn native_completion_uses_explicit_namespace_and_cycles_matches() {
        let snapshot = crate::model::demo();
        let scopes: Vec<_> = snapshot.scopes.iter().collect();
        let complete = |text: &str| native(text, scopes[0], &scopes);
        assert_eq!(complete("ip -n bl")[0].value, "ip -n blue ");
        assert_eq!(
            complete("ip -n blue link show dev et")[0].value,
            "ip -n blue link show dev eth-blue "
        );
        assert!(complete("ip -n blue link show dev veth").is_empty());

        let mut text = "ip route ".into();
        let mut cycle = Cycle::default();
        assert!(cycle.apply(&mut text, false, complete));
        let first = text.clone();
        assert!(cycle.apply(&mut text, false, complete));
        assert_ne!(text, first);
        assert!(text.starts_with("ip route "));
        assert!(cycle.apply(&mut text, true, complete));
        assert_eq!(text, first);
        assert!(cycle.apply(&mut text, true, complete));
        assert_eq!(text, complete("ip route ").last().unwrap().value);
    }
}
