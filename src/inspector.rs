use crate::{
    explorer::{self, Node},
    model::{Link, Scope},
    routing, theme, App,
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use serde_json::Value;

pub(super) struct Description {
    pub lines: Vec<Line<'static>>,
    pub route_rows: Vec<(usize, usize)>,
}

pub(super) fn describe(app: &App) -> Description {
    let mut route_rows = Vec::new();
    let scope = app.scope();
    let lines = match &app.selected {
        Node::Namespace => namespace_details(scope, app),
        Node::OtherNamespace(name) => app
            .snapshot
            .scopes
            .iter()
            .find(|scope| scope.name == *name)
            .map(|scope| namespace_details(scope, app))
            .unwrap_or_default(),
        Node::NamespaceGroup(name) => {
            let mut lines = heading("Namespace group", name);
            lines.extend(
                app.snapshot
                    .scopes
                    .iter()
                    .filter(|scope| {
                        !scope.current && crate::namespaces::is_child(&scope.name, name)
                    })
                    .map(|scope| Line::raw(scope.name.clone())),
            );
            lines.extend(
                app.folders
                    .names
                    .iter()
                    .filter(|folder| crate::namespaces::is_child(folder, name))
                    .map(|folder| Line::styled(format!("▸ {folder}"), theme::MUTED)),
            );
            lines
        }
        Node::Connection(edge) => {
            let mut lines = heading(crate::diagram::relationship_label(edge), "Connection");
            if app.raw {
                lines.extend(json_lines(edge));
            } else {
                let (a, b) = match edge.kind.as_str() {
                    "bridge" => ("Port", "Bridge"),
                    "vlan" => ("VLAN", "Parent"),
                    "master" => ("Interface", "Master"),
                    _ => ("Endpoint A", "Endpoint B"),
                };
                lines.extend([
                    property(a, format!("{} / {}", edge.a_scope, edge.a)),
                    property(b, format!("{} / {}", edge.b_scope, edge.b)),
                ]);
            }
            captured_packets(&mut lines, app, |endpoint| {
                (endpoint.namespace == edge.a_scope && endpoint.interface == edge.a)
                    || (edge.kind == "veth"
                        && endpoint.namespace == edge.b_scope
                        && endpoint.interface == edge.b)
            });
            activity(&mut lines, app, |candidate| candidate == edge);
            lines
        }
        Node::Links => {
            let mut lines = heading("Interfaces", &scope.name);
            lines.extend(scope.links.iter().map(|link| {
                let state = if link.admin_up { "UP" } else { "DOWN" };
                let mut line = property(&link.name, &link.kind);
                line.spans.extend([
                    Span::styled(" · ", theme::MUTED),
                    Span::styled(state, theme::link_state(state)),
                ]);
                line
            }));
            lines
        }
        Node::Link(name) => scope
            .links
            .iter()
            .find(|link| link.name == *name)
            .map(|link| link_details(app, scope, link, &mut route_rows))
            .unwrap_or_default(),
        Node::Addresses => {
            let mut lines = heading("IP addresses", &scope.name);
            for link in &scope.links {
                if link.addresses.is_empty() {
                    continue;
                }
                section(&mut lines, &link.name);
                lines.extend(
                    link.addresses
                        .iter()
                        .map(|address| Line::from(field_value("local", address))),
                );
            }
            if lines.len() == 3 {
                lines.push(Line::raw("No addresses reported"));
            }
            lines
        }
        Node::Routes => config_list(scope, true, app.raw, &mut route_rows),
        Node::Rules => config_list(scope, false, app.raw, &mut route_rows),
        Node::Route(index) => scope
            .routes
            .get(*index)
            .map(|entry| route_details(entry, &scope.name, app.raw))
            .unwrap_or_default(),
        Node::Rule(index) => scope
            .rules
            .get(*index)
            .map(|entry| rule_details(entry, &scope.name, app.raw))
            .unwrap_or_default(),
        Node::Neighbors => {
            let mut lines = heading(
                "Other namespaces",
                "Select a namespace to inspect it. Enter opens its topology.",
            );
            lines.extend(
                app.snapshot
                    .scopes
                    .iter()
                    .filter(|other| other.name != scope.name)
                    .map(|other| {
                        property(
                            &other.name,
                            if other.available {
                                "available"
                            } else {
                                "inaccessible"
                            },
                        )
                    }),
            );
            lines
        }
    };
    Description { lines, route_rows }
}

fn heading(title: &str, subtitle: &str) -> Vec<Line<'static>> {
    vec![
        Line::styled(title.to_string(), theme::HEADING),
        Line::styled(subtitle.to_string(), theme::MUTED),
        Line::raw(""),
    ]
}

fn namespace_details(scope: &Scope, app: &App) -> Vec<Line<'static>> {
    let mut lines = heading("Network namespace", &scope.name);
    if app.raw {
        lines.extend(json_lines(scope));
        return lines;
    }
    lines.extend([
        property("Handle", if scope.current { "process" } else { "named" }),
        property("Interfaces", scope.links.len().to_string()),
        property("Routes", scope.routes.len().to_string()),
        property("Policy rules", scope.rules.len().to_string()),
    ]);
    if let Some(error) = &scope.error {
        lines.push(Line::raw(""));
        lines.push(Line::styled(
            error.clone(),
            Style::default().fg(theme::ERROR),
        ));
    }
    for warning in scope.warnings.iter().chain(&app.snapshot.warnings) {
        lines.push(Line::styled(
            warning.clone(),
            Style::default().fg(theme::WARNING),
        ));
    }
    lines
}

fn link_details(
    app: &App,
    scope: &Scope,
    link: &Link,
    route_rows: &mut Vec<(usize, usize)>,
) -> Vec<Line<'static>> {
    let mut lines = heading(&link.name, &format!("{} · {}", scope.name, link.kind));
    if app.raw {
        lines.extend(json_lines(&link.raw));
        return lines;
    }
    captured_packets(&mut lines, app, |endpoint| {
        endpoint.namespace == scope.name && endpoint.interface == link.name
    });
    activity(&mut lines, app, |edge| {
        (edge.a_scope == scope.name && edge.a == link.name)
            || (edge.b_scope == scope.name && edge.b == link.name)
    });
    let admin = if link.admin_up { "UP" } else { "DOWN" };
    lines.extend([
        property_value("Admin", Span::styled(admin, theme::link_state(admin))),
        property_value(
            "Operational",
            Span::styled(link.operstate.clone(), theme::link_state(&link.operstate)),
        ),
    ]);
    properties(
        &mut lines,
        &link.raw,
        &[("Index", "ifindex"), ("MAC", "address"), ("MTU", "mtu")],
    );
    if let Some(alias) = &link.alias {
        lines.push(property("Alias", alias));
    }
    if let Some(master) = &link.master {
        lines.push(property("Master", master));
    }
    let attributes = &link.raw["linkinfo"]["info_data"];
    if link.kind == "bridge" {
        if let Some(state) = attributes["stp_state"].as_u64() {
            lines.push(property(
                "Spanning tree",
                if state == 0 { "Disabled" } else { "Enabled" },
            ));
        }
    } else if link.kind == "vlan" {
        if let Some(parent) = &link.peer_name {
            lines.push(property("Parent", parent));
        }
        properties(
            &mut lines,
            attributes,
            &[("VLAN ID", "id"), ("Tag protocol", "protocol")],
        );
    } else if link.kind == "veth" {
        if let Some((remote, port)) = explorer::peer(&app.snapshot, &scope.name, &link.name) {
            lines.push(property("Peer", format!("{remote} / {port}")));
            lines.push(Line::styled(
                "Enter in the topology opens the peer.",
                theme::MUTED,
            ));
        } else {
            lines.push(Line::from(vec![
                Span::styled("Peer         ", theme::MUTED),
                Span::styled("unresolved", Style::default().fg(theme::WARNING)),
            ]));
        }
    }
    if !link.addresses.is_empty() {
        section(&mut lines, "Addresses");
        lines.extend(
            link.addresses
                .iter()
                .cloned()
                .map(|address| Line::from(field_value("local", address))),
        );
    }
    if link.kind == "bridge" {
        let mut ports = scope
            .links
            .iter()
            .filter(|port| port.master.as_deref() == Some(&link.name))
            .peekable();
        if ports.peek().is_some() {
            section(&mut lines, "Bridge ports");
            lines.extend(ports.map(|port| Line::raw(port.name.clone())));
        }
    }
    let mut routes = scope
        .routes
        .iter()
        .enumerate()
        .filter(|(_, route)| routing::devices(route).contains(&link.name.as_str()))
        .peekable();
    if routes.peek().is_some() {
        section(&mut lines, "Routes on this interface");
        for (index, route) in routes {
            push_route(&mut lines, route_rows, index, route);
        }
    }
    lines
}

fn captured_packets(
    lines: &mut Vec<Line<'static>>,
    app: &App,
    matches: impl Fn(&crate::packet::Endpoint) -> bool,
) {
    let recent: Vec<_> = app
        .packets
        .packets
        .iter()
        .rev()
        .filter(|packet| matches(&packet.observed))
        .take(3)
        .collect();
    if recent.is_empty() && !app.packets.active().is_some_and(matches) {
        lines.push(Line::styled(
            "F6 opens packet capture and history",
            theme::MUTED,
        ));
        return;
    }
    section(lines, "Captured packets · F6 for details");
    if recent.is_empty() {
        lines.push(Line::raw("Waiting for packets"));
    }
    lines.extend(
        recent
            .into_iter()
            .map(|packet| Line::raw(crate::packet_ui::summary(packet))),
    );
}

fn activity(
    lines: &mut Vec<Line<'static>>,
    app: &App,
    matches: impl Fn(&crate::model::Edge) -> bool,
) {
    if !app.snapshot.edges.iter().any(&matches) {
        return;
    }
    section(lines, "Packet activity · counter estimates");
    let wall_time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let now = std::time::Instant::now();
    let mut shown = std::collections::HashSet::new();
    for transfer in app
        .traffic
        .transfers()
        .rev()
        .filter(|t| {
            let current_index = |scope: &str, name: &str| {
                app.snapshot
                    .scopes
                    .iter()
                    .find(|s| s.name == scope)
                    .and_then(|s| s.links.iter().find(|l| l.name == name))
                    .map(|l| l.index)
            };
            matches(&t.edge)
                && current_index(&t.edge.a_scope, &t.edge.a) == Some(t.a_ifindex)
                && current_index(&t.edge.b_scope, &t.edge.b) == Some(t.b_ifindex)
                && wall_time.saturating_sub(t.observed_at_unix_ms) <= 5_000
        })
        .filter(|t| shown.insert(&t.edge))
        .take(3)
    {
        let edge = &transfer.edge;
        let progress = app.traffic.progress(edge, now);
        for (index, (from, from_link, to, to_link, count)) in [
            (
                &edge.a_scope,
                &edge.a,
                &edge.b_scope,
                &edge.b,
                transfer.a_to_b_packets,
            ),
            (
                &edge.b_scope,
                &edge.b,
                &edge.a_scope,
                &edge.a,
                transfer.b_to_a_packets,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut line = Line::raw(format!(
                "{from} / {from_link} → {to} / {to_link}: {count} packets"
            ));
            if let Some(progress) = progress[index] {
                let cells = 5;
                let cursor = (progress * cells as f32) as usize;
                let track: String = (0..cells)
                    .map(|index| if index == cursor { '•' } else { '─' })
                    .collect();
                line.spans
                    .insert(0, Span::styled(format!("{track}  "), theme::FOCUSED));
            }
            lines.push(line);
        }
    }
    if shown.is_empty() {
        lines.push(Line::styled(
            "Idle · no recent observed transfers",
            theme::MUTED,
        ));
    }
}

fn config_list(
    scope: &Scope,
    routes: bool,
    raw: bool,
    route_rows: &mut Vec<(usize, usize)>,
) -> Vec<Line<'static>> {
    let (title, entries, object) = if routes {
        ("Routing tables", &scope.routes, "route")
    } else {
        ("Routing policy rules", &scope.rules, "rule")
    };
    let mut lines = heading(title, &scope.name);
    if let Some(error) = &scope.error {
        lines.push(Line::styled(
            error.clone(),
            Style::default().fg(theme::ERROR),
        ));
        return lines;
    }
    for warning in scope
        .warnings
        .iter()
        .filter(|warning| warning.contains(&format!(" {object}:")))
    {
        lines.push(Line::styled(
            warning.clone(),
            Style::default().fg(theme::WARNING),
        ));
    }
    if entries.is_empty() {
        lines.push(Line::raw("No entries reported"));
    } else if raw {
        lines.extend(json_lines(entries));
    } else {
        for (family, label) in [("-4", "IPv4"), ("-6", "IPv6")] {
            let group = entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| entry["_family"] == family);
            if group.clone().next().is_some() {
                section(&mut lines, label);
                for (index, entry) in group {
                    if routes {
                        push_route(&mut lines, route_rows, index, entry);
                    } else {
                        lines.push(routing::rule_line(entry));
                    }
                }
            }
        }
    }
    lines
}

fn push_route(
    lines: &mut Vec<Line<'static>>,
    route_rows: &mut Vec<(usize, usize)>,
    index: usize,
    route: &Value,
) {
    route_rows.push((lines.len(), index));
    let mut label = routing::route_line(route);
    label.spans.insert(0, Span::styled("↗ ", theme::MUTED));
    lines.push(label);
}

fn route_details(entry: &Value, scope: &str, raw: bool) -> Vec<Line<'static>> {
    let target = entry["dst"].as_str().unwrap_or("default");
    let mut lines = heading(target, &format!("{scope} · route"));
    if raw {
        lines.extend(json_lines(entry));
        return lines;
    }
    lines[0] = Line::from(field_value("dst", target));
    lines.extend([
        property("Family", routing::family(entry)),
        property(
            "Table",
            routing::value(&entry["table"]).unwrap_or("main".into()),
        ),
    ]);
    if let Some(gateway) = routing::gateway(entry) {
        lines.push(property_value("Gateway", field_value("via", gateway)));
    }
    properties(
        &mut lines,
        entry,
        &[
            ("Interface", "dev"),
            ("Source", "prefsrc"),
            ("Metric", "metric"),
            ("Protocol", "protocol"),
            ("Type", "type"),
            ("Scope", "scope"),
            ("Next hop ID", "nhid"),
        ],
    );
    if let Some(hops) = entry["nexthops"].as_array() {
        section(&mut lines, "Next hops");
        for hop in hops {
            let address = routing::gateway(hop).map_or_else(
                || Span::styled("direct", theme::MUTED),
                |gateway| field_value("via", gateway),
            );
            let device = hop["dev"]
                .as_str()
                .map_or_else(|| Span::raw("—"), |device| field_value("dev", device));
            lines.push(Line::from(vec![
                address,
                Span::styled("  dev ", theme::MUTED),
                device,
            ]));
        }
    }
    lines
}

fn rule_details(entry: &Value, scope: &str, raw: bool) -> Vec<Line<'static>> {
    let mut lines = heading("Routing policy rule", scope);
    if raw {
        lines.extend(json_lines(entry));
        return lines;
    }
    lines.push(property("Family", routing::family(entry)));
    properties(&mut lines, entry, &[("Priority", "priority")]);
    lines.push(property_value(
        "From",
        field_value("src", routing::rule_selector(entry, "src", "srclen")),
    ));
    lines.push(property_value(
        "To",
        field_value("dst", routing::rule_selector(entry, "dst", "dstlen")),
    ));
    properties(
        &mut lines,
        entry,
        &[
            ("Lookup table", "table"),
            ("Action", "action"),
            ("Input", "iif"),
            ("Output", "oif"),
            ("Mark", "fwmark"),
            ("Mask", "fwmask"),
            ("Protocol", "ipproto"),
            ("Source port", "sport"),
            ("Dest. port", "dport"),
            ("UID range", "uidrange"),
            ("Invert", "not"),
            ("Goto", "goto"),
        ],
    );
    lines
}

fn properties(lines: &mut Vec<Line<'static>>, value: &Value, fields: &[(&str, &str)]) {
    lines.extend(fields.iter().filter_map(|(label, key)| {
        routing::value(&value[*key]).map(|value| property_value(label, field_value(key, value)))
    }));
}

fn field_value(key: &str, value: impl Into<String>) -> Span<'static> {
    let value = value.into();
    let style = theme::network_field(key, &value);
    Span::styled(value, style)
}

fn property(label: &str, value: impl Into<String>) -> Line<'static> {
    property_value(label, Span::raw(value.into()))
}

fn property_value(label: &str, value: Span<'static>) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<13}"), theme::MUTED),
        value,
    ])
}

fn section(lines: &mut Vec<Line<'static>>, label: &str) {
    lines.push(Line::raw(""));
    lines.push(Line::styled(label.to_string(), theme::HEADING));
}

fn json_lines(value: &impl serde::Serialize) -> Vec<Line<'static>> {
    serde_json::to_string_pretty(value)
        .unwrap_or_default()
        .lines()
        .map(|line| Line::raw(line.to_string()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn route_details_match_list_field_colors_for_direct_gateway_and_multipath_routes() {
        fn color(lines: &[Line<'_>], value: &str) -> Option<ratatui::style::Color> {
            lines
                .iter()
                .flat_map(|line| &line.spans)
                .find(|span| span.content == value)
                .unwrap()
                .style
                .fg
        }

        for entry in [
            json!({"dst":"192.0.2.0/24","dev":"wlp1s0","prefsrc":"192.0.2.2"}),
            json!({"dst":"192.0.2.0/24","dev":"wlp1s0","prefsrc":"192.0.2.2","gateway":"192.0.2.1"}),
        ] {
            let details = route_details(&entry, "lab", false);
            let list = [routing::route_line(&entry)];
            assert_eq!(color(&details, "wlp1s0"), theme::INTERFACE.fg);
            assert_eq!(color(&details, "wlp1s0"), color(&list, "wlp1s0"));
            assert_eq!(
                color(&details, "192.0.2.0/24"),
                color(&list, "192.0.2.0/24")
            );
            assert_eq!(color(&details, "192.0.2.2"), theme::ADDRESS.fg);
        }
        let entry = json!({"dst":"default","nexthops":[
            {"via":{"host":"fd00::1"},"dev":"wlp1s0"}, {"dev":"eth1"}
        ],"metric":12});
        let details = route_details(&entry, "lab", false);
        assert_eq!(color(&details, "wlp1s0"), theme::INTERFACE.fg);
        assert_eq!(color(&details, "eth1"), theme::INTERFACE.fg);
        assert_eq!(color(&details, "fd00::1"), theme::GATEWAY.fg);
        assert_eq!(color(&details, "12"), None);
    }
}
