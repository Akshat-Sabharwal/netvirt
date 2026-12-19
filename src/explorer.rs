use crate::{
    model::{Edge, Link, Scope, Snapshot},
    theme,
};
use ratatui::{
    style::Style,
    text::{Line, Span},
};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Node {
    Namespace,
    Links,
    Link(String),
    Addresses,
    Routes,
    Route(usize),
    Rules,
    Rule(usize),
    Neighbors,
    OtherNamespace(String),
    NamespaceGroup(String),
    Connection(Edge),
}

pub struct Row {
    pub node: Node,
    pub parent: Option<Node>,
    pub line: Line<'static>,
    pub toggle_column: Option<usize>,
}

struct Branch {
    node: Node,
    label: Line<'static>,
    children: Vec<Branch>,
}

pub fn rows(
    snapshot: &Snapshot,
    scope: &Scope,
    collapsed: &HashSet<Node>,
    folders: &BTreeSet<String>,
    focus: &crate::CanvasFocus,
) -> Vec<Row> {
    let mut root = Branch::new(
        Node::Namespace,
        Line::from(vec![
            Span::styled(scope.name.clone(), theme::HEADING),
            muted(if scope.host {
                "  host"
            } else if scope.current {
                "  process namespace"
            } else {
                "  namespace"
            }),
        ]),
    );
    let mut links = Branch::section(
        Node::Links,
        if scope.host { "Ports" } else { "Interfaces" },
        scope.links.len(),
    );
    links.children = scope
        .links
        .iter()
        .map(|link| interface(snapshot, scope, link))
        .collect();
    let mut routes = Branch::section(Node::Routes, "Routes", scope.routes.len());
    routes.children = scope
        .routes
        .iter()
        .enumerate()
        .map(|(index, entry)| Branch::new(Node::Route(index), crate::routing::route_line(entry)))
        .collect();
    let mut rules = Branch::section(Node::Rules, "Policy rules", scope.rules.len());
    rules.children = scope
        .rules
        .iter()
        .enumerate()
        .map(|(index, entry)| Branch::new(Node::Rule(index), crate::routing::rule_line(entry)))
        .collect();
    let addresses = scope.links.iter().map(|link| link.addresses.len()).sum();
    root.children.extend([
        links,
        Branch::section(Node::Addresses, "IP addresses", addresses),
        routes,
        rules,
    ]);

    let mut other = Branch::section(
        Node::Neighbors,
        if snapshot.scopes.iter().any(|scope| scope.host) {
            "Other devices"
        } else {
            "Other namespaces"
        },
        snapshot
            .scopes
            .iter()
            .filter(|other| other.name != scope.name && focus.contains(other))
            .count(),
    );
    other.children = crate::namespaces::hierarchy(&snapshot.scopes, folders)
        .iter()
        .filter_map(|group| namespace_branch(group, snapshot, scope, focus))
        .collect();

    let mut result = Vec::new();
    root.emit(None, "", None, collapsed, &mut result);
    other.emit(None, "", None, collapsed, &mut result);
    result
}

fn namespace_branch(
    group: &crate::namespaces::Group,
    snapshot: &Snapshot,
    active: &Scope,
    focus: &crate::CanvasFocus,
) -> Option<Branch> {
    let children: Vec<_> = group
        .children
        .iter()
        .filter_map(|child| namespace_branch(child, snapshot, active, focus))
        .collect();
    let candidate = group
        .scope
        .map(|index| &snapshot.scopes[index])
        .filter(|scope| focus.contains(scope));
    if children.is_empty()
        && (candidate.is_some_and(|scope| scope.name == active.name)
            || candidate.is_none() && !focus.contains_group(&group.name))
    {
        return None;
    }
    let (node, annotation) = if let Some(candidate) = candidate {
        let connected = snapshot.edges.iter().any(|edge| {
            (edge.a_scope == active.name && edge.b_scope == candidate.name)
                || (edge.b_scope == active.name && edge.a_scope == candidate.name)
        });
        let annotation = if !candidate.available {
            warning("  inaccessible")
        } else if candidate.name == active.name {
            muted("  active")
        } else if connected {
            muted("  linked")
        } else {
            muted("")
        };
        (Node::OtherNamespace(candidate.name.clone()), annotation)
    } else {
        (Node::NamespaceGroup(group.name.clone()), muted("  group"))
    };
    Some(Branch {
        node,
        label: Line::from(vec![
            Span::raw(if candidate.is_some_and(|scope| scope.host) {
                format!("▣ {}", group.label)
            } else {
                group.label.clone()
            }),
            annotation,
        ]),
        children,
    })
}

pub fn peer<'a>(
    snapshot: &'a Snapshot,
    scope: &str,
    interface: &str,
) -> Option<(&'a str, &'a str)> {
    snapshot
        .edges
        .iter()
        .filter(|edge| edge.kind == "veth")
        .find_map(|edge| {
            if edge.a_scope == scope && edge.a == interface {
                Some((edge.b_scope.as_str(), edge.b.as_str()))
            } else if edge.b_scope == scope && edge.b == interface {
                Some((edge.a_scope.as_str(), edge.a.as_str()))
            } else {
                None
            }
        })
}

fn interface(snapshot: &Snapshot, scope: &Scope, link: &Link) -> Branch {
    let state = if link.admin_up {
        link.operstate.as_str()
    } else {
        "DOWN"
    };
    let status = match state {
        "UP" => "UP   ",
        "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => "DOWN ",
        _ => "?    ",
    };
    let mut label = vec![
        Span::styled(status, theme::link_state(state)),
        Span::raw(link.name.clone()),
    ];
    if let Some((namespace, name)) = peer(snapshot, &scope.name, &link.name) {
        let endpoint = if scope.name == namespace {
            name.to_string()
        } else {
            format!("{namespace} / {name}")
        };
        label.push(muted("  ↔ "));
        label.push(Span::raw(endpoint));
    } else {
        label.push(muted(format!("  {}", link.kind)));
        if link.kind == "veth" {
            label.push(warning("  · peer unresolved"));
        }
    }
    if let Some(master) = &link.master {
        label.push(muted(format!("  · on {master}")));
    }
    Branch::new(Node::Link(link.name.clone()), Line::from(label))
}

impl Branch {
    fn new(node: Node, label: Line<'static>) -> Self {
        Self {
            node,
            label,
            children: Vec::new(),
        }
    }

    fn section(node: Node, name: &str, count: usize) -> Self {
        Self::new(
            node,
            Line::from(vec![
                Span::styled(name.to_string(), theme::HEADING),
                muted(format!("  {count}")),
            ]),
        )
    }

    fn emit(
        self,
        parent: Option<Node>,
        prefix: &str,
        last: Option<bool>,
        collapsed: &HashSet<Node>,
        rows: &mut Vec<Row>,
    ) {
        let is_closed = collapsed.contains(&self.node);
        let connector = match last {
            Some(true) => "└─ ",
            Some(false) => "├─ ",
            None => "",
        };
        let toggle_column = (!self.children.is_empty())
            .then_some(prefix.chars().count() + connector.chars().count());
        let toggle = match toggle_column {
            Some(_) if is_closed => "▸ ",
            Some(_) => "▾ ",
            None => "  ",
        };
        let mut line = vec![muted(format!("{prefix}{connector}")), muted(toggle)];
        line.extend(self.label.spans);
        rows.push(Row {
            node: self.node.clone(),
            parent,
            line: Line::from(line),
            toggle_column,
        });
        if !is_closed {
            let extension = match last {
                Some(true) => "   ",
                Some(false) => "│  ",
                None => "",
            };
            let next = format!("{prefix}{extension}");
            let count = self.children.len();
            for (index, child) in self.children.into_iter().enumerate() {
                child.emit(
                    Some(self.node.clone()),
                    &next,
                    Some(index + 1 == count),
                    collapsed,
                    rows,
                );
            }
        }
    }
}

fn muted(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), theme::MUTED)
}

fn warning(text: impl Into<String>) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(theme::WARNING))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_label_distinguishes_operational_down_from_up_and_unknown() {
        let mut snapshot = crate::model::demo();
        let scope = &mut snapshot.scopes[0];
        let bridge = scope
            .links
            .iter_mut()
            .find(|link| link.name == "br-lab")
            .unwrap();
        assert!(bridge.admin_up);
        bridge.operstate = "LOWERLAYERDOWN".into();
        let graph = rows(
            &snapshot,
            &snapshot.scopes[0],
            &HashSet::new(),
            &BTreeSet::new(),
            &crate::CanvasFocus::Overview,
        );
        for (name, label, state) in [
            ("veth-host", "UP", "UP"),
            ("br-lab", "DOWN", "LOWERLAYERDOWN"),
            ("lo", "?", "UNKNOWN"),
        ] {
            let row = graph
                .iter()
                .find(|row| row.node == Node::Link(name.into()))
                .unwrap();
            assert!(
                row.line
                    .spans
                    .iter()
                    .any(|span| span.content.trim() == label
                        && span.style == theme::link_state(state))
            );
            assert!(row
                .line
                .spans
                .iter()
                .any(|span| span.content == name && span.style.fg.is_none()));
        }
    }

    #[test]
    fn interfaces_are_flat_with_inline_peer_and_bridge_relationships() {
        let snapshot = crate::model::demo();
        let scope = &snapshot.scopes[0];
        let graph = rows(
            &snapshot,
            scope,
            &HashSet::new(),
            &BTreeSet::new(),
            &crate::CanvasFocus::Overview,
        );
        let interfaces: Vec<_> = graph
            .iter()
            .filter(|row| matches!(row.node, Node::Link(_)))
            .collect();

        assert_eq!(interfaces.len(), scope.links.len());
        for row in &interfaces {
            assert_eq!(row.parent, Some(Node::Links));
            assert!(row.toggle_column.is_none());
        }
        let port = interfaces
            .into_iter()
            .find(|row| row.node == Node::Link("veth-lab".into()))
            .unwrap();
        let label = port.line.to_string();
        assert!(label.contains("↔ orange / eth-orange"));
        assert!(label.contains("on br-lab"));
        assert!(!graph
            .iter()
            .any(|row| row.line.to_string().contains("10.42.0.1/24")));
    }
}
