use crate::theme;
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use serde_json::Value;

pub fn rule_selector(rule: &Value, key: &str, length: &str) -> String {
    let prefix = rule[key].as_str().unwrap_or("all");
    match rule[length].as_u64() {
        Some(bits) if !prefix.contains('/') => format!("{prefix}/{bits}"),
        _ => prefix.into(),
    }
}

pub fn value(value: &Value) -> Option<String> {
    match value {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        value => Some(value.to_string()),
    }
}

pub fn family(entry: &Value) -> &'static str {
    match entry["_family"].as_str() {
        Some("-4") => "IPv4",
        Some("-6") => "IPv6",
        _ => "IP",
    }
}

pub fn gateway(route: &Value) -> Option<String> {
    value(&route["gateway"]).or_else(|| value(&route["via"]["host"]))
}

pub fn devices(route: &Value) -> Vec<&str> {
    route["dev"]
        .as_str()
        .into_iter()
        .chain(
            route["nexthops"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|hop| hop["dev"].as_str()),
        )
        .collect()
}

pub fn route_line(route: &Value) -> Line<'static> {
    let mut parts = vec![Span::styled(family(route), theme::MUTED), Span::raw("  ")];
    if let Some(kind) = route["type"].as_str().filter(|kind| *kind != "unicast") {
        parts.extend([disposition(kind), Span::raw(" ")]);
    }
    let destination = route["dst"].as_str().unwrap_or("default");
    parts.push(Span::styled(
        destination.to_string(),
        theme::network_field("dst", destination),
    ));
    field(&mut parts, "via", gateway(route));
    field(&mut parts, "dev", value(&route["dev"]));
    if let Some(hops) = route["nexthops"].as_array() {
        field(&mut parts, "", Some(format!("{} next hops", hops.len())));
    }
    field(
        &mut parts,
        "table",
        Some(value(&route["table"]).unwrap_or("main".into())),
    );
    field(&mut parts, "metric", value(&route["metric"]));
    Line::from(parts)
}

pub fn rule_line(rule: &Value) -> Line<'static> {
    let mut parts = vec![
        Span::styled(family(rule), theme::MUTED),
        Span::raw("  "),
        Span::styled(
            value(&rule["priority"]).unwrap_or("?".into()),
            theme::HEADING,
        ),
    ];
    if rule["not"].as_bool() == Some(true) {
        parts.push(Span::raw("  not"));
    }
    field(
        &mut parts,
        "from",
        Some(rule_selector(rule, "src", "srclen")),
    );
    let destination = rule_selector(rule, "dst", "dstlen");
    if destination != "all" {
        field(&mut parts, "to", Some(destination));
    }
    let mark = value(&rule["fwmark"]).map(|mut mark| {
        if let Some(mask) = value(&rule["fwmask"]) {
            mark.push('/');
            mark.push_str(&mask);
        }
        mark
    });
    field(&mut parts, "fwmark", mark);
    for selector in ["iif", "oif", "ipproto", "sport", "dport", "uidrange"] {
        field(&mut parts, selector, value(&rule[selector]));
    }
    field(&mut parts, "lookup", value(&rule["table"]));
    if let Some(action) = rule["action"].as_str() {
        parts.extend([Span::raw("  "), disposition(action)]);
    }
    if rule["action"] == "goto" {
        field(&mut parts, "priority", value(&rule["goto"]));
    }
    Line::from(parts)
}

fn field(parts: &mut Vec<Span<'static>>, label: &str, value: Option<String>) {
    if let Some(value) = value {
        let style = theme::network_field(label, &value);
        let label = if label.is_empty() {
            "  ".into()
        } else {
            format!("  {label} ")
        };
        parts.extend([
            Span::styled(label, theme::MUTED),
            Span::styled(value, style),
        ]);
    }
}

fn disposition(value: &str) -> Span<'static> {
    let style = if matches!(value, "blackhole" | "unreachable" | "prohibit") {
        Style::default().fg(theme::WARNING)
    } else {
        theme::MUTED
    };
    Span::styled(value.to_string(), style)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn route_field_colors_are_independent_of_which_parameters_are_present() {
        let colors = |entry: &Value| {
            route_line(entry)
                .spans
                .into_iter()
                .filter_map(|span| {
                    span.style
                        .fg
                        .map(|color| (span.content.into_owned(), color))
                })
                .collect::<Vec<_>>()
        };
        for entry in [
            json!({"_family":"-4", "dst":"default", "gateway":"192.0.2.1", "dev":"wlp1s0", "metric":100}),
            json!({"_family":"-4", "dst":"default", "via":{"host":"192.0.2.1"}, "dev":"wlp1s0", "table":55}),
        ] {
            assert_eq!(
                colors(&entry),
                [
                    ("default".into(), theme::ADDRESS.fg.unwrap()),
                    ("192.0.2.1".into(), theme::GATEWAY.fg.unwrap()),
                    ("wlp1s0".into(), theme::INTERFACE.fg.unwrap()),
                ]
            );
        }

        for entry in [
            json!({"_family":"-6", "dst":"fd12::/64", "dev":"wlp1s0", "table":55}),
            json!({"_family":"-6", "dst":"fd12::/64", "dev":"wlp1s0", "nexthops":[{"dev":"a0"},{"dev":"b0"}]}),
        ] {
            assert_eq!(
                colors(&entry),
                [
                    ("fd12::/64".into(), theme::ADDRESS.fg.unwrap()),
                    ("wlp1s0".into(), theme::INTERFACE.fg.unwrap()),
                ]
            );
        }
    }

    #[test]
    fn rule_selectors_use_field_colors_and_drop_actions_still_warn() {
        let entry = json!({"_family":"-6", "priority":12000, "dst":"fd12::", "dstlen":64, "table":"123", "iif":"veth-a"});
        let colors: Vec<_> = rule_line(&entry)
            .spans
            .into_iter()
            .filter_map(|span| {
                span.style
                    .fg
                    .map(|color| (span.content.into_owned(), color))
            })
            .collect();
        assert_eq!(
            colors,
            [
                ("fd12::/64".into(), theme::ADDRESS.fg.unwrap()),
                ("veth-a".into(), theme::INTERFACE.fg.unwrap()),
            ]
        );
        let entry = json!({"_family":"-4", "dst":"192.0.2.0/24", "type":"blackhole"});
        assert!(route_line(&entry)
            .spans
            .iter()
            .any(|span| span.content == "blackhole" && span.style.fg == Some(theme::WARNING)));
    }
}

#[cfg(test)]
mod display_tests {
    use super::*;
    use serde_json::json;

    fn line_text(line: Line<'_>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect()
    }

    #[test]
    fn route_formatting_exposes_non_unicast_and_multipath_without_inventing_a_gateway() {
        let unreachable = line_text(route_line(
            &json!({"_family":"-6","type":"unreachable","dst":"fd00::/64"}),
        ));
        assert!(unreachable.contains("IPv6  unreachable fd00::/64"));
        assert!(unreachable.contains("table main"));
        assert!(!unreachable.contains(" via "));

        let multipath = line_text(route_line(&json!({
            "_family":"-4","dst":"default","table":44,"metric":12,
            "nexthops":[{"gateway":"192.0.2.1","dev":"eth0"},{"gateway":"192.0.2.2","dev":"eth1"}],
        })));
        assert!(multipath.contains("2 next hops"));
        assert!(multipath.contains("table 44"));
        assert!(multipath.contains("metric 12"));
    }

    #[test]
    fn nested_via_and_policy_goto_render_structured_fields() {
        let route = json!({"_family":"-4","via":{"family":"inet6","host":"fd00::1"},"dev":"eth0"});
        assert_eq!(gateway(&route).as_deref(), Some("fd00::1"));
        let rule = line_text(rule_line(&json!({
            "_family":"-4","priority":8,"src":"all","not":true,"fwmark":"0x2",
            "fwmask":"0xff","iif":"eth0","action":"goto","goto":20,
        })));
        for item in ["not", "fwmark 0x2/0xff", "iif eth0", "goto", "priority 20"] {
            assert!(rule.contains(item), "{item:?} missing from {rule}");
        }
        assert!(!rule.contains("lookup"));
    }

    #[test]
    fn selectors_accept_kernel_prefix_lengths_without_duplication() {
        let entry = json!({"src":"192.0.2.0/24","srclen":24,"dst":"fd00::","dstlen":64});
        assert_eq!(rule_selector(&entry, "src", "srclen"), "192.0.2.0/24");
        assert_eq!(rule_selector(&entry, "dst", "dstlen"), "fd00::/64");
        assert_eq!(rule_selector(&json!({}), "src", "srclen"), "all");
    }
}
