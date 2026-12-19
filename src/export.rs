use serde::Serialize;
use std::{
    env,
    fs::OpenOptions,
    io::{self, BufWriter, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
};

pub(super) const TRAFFIC_OPTIONS: [(&str, &str, &str); 6] = [
    (
        "Filtered packets",
        "Current filter, scope, and sort",
        "packets.json",
    ),
    (
        "Packet history archive",
        "Entire recording as JSON Lines",
        "packet-history.jsonl",
    ),
    (
        "Global inventory",
        "All namespaces and links",
        "network-export.json",
    ),
    (
        "Scoped inventory",
        "Current scope and descendants",
        "scope-export.json",
    ),
    (
        "Selected object",
        "Current component and activity",
        "selection-export.json",
    ),
    (
        "Counter activity",
        "Scoped connections and counters",
        "counter-export.json",
    ),
];

/// Write a new JSON export. The TUI runs as root, so give the caller ownership
/// when sudo supplied an invoking user. Never replace an existing file or symlink.
pub(super) fn save(path: &Path, data: &impl Serialize) -> io::Result<()> {
    write_new(path, |out| {
        serde_json::to_writer_pretty(&mut *out, data)?;
        out.write_all(b"\n")
    })
}

pub(super) fn write_new(
    path: &Path,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let owner = env::var("SUDO_UID")
        .ok()
        .and_then(|uid| uid.parse::<libc::uid_t>().ok())
        .zip(
            env::var("SUDO_GID")
                .ok()
                .and_then(|gid| gid.parse::<libc::gid_t>().ok()),
        );

    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    let mut out = BufWriter::new(file);
    write(&mut out)?;
    out.flush()?;
    if let Some((uid, gid)) = owner.filter(|_| crate::privilege::is_root()) {
        // This descriptor still refers to the newly created file, even if the path changed.
        if unsafe { libc::fchown(out.get_ref().as_raw_fd(), uid, gid) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) fn document(app: &crate::App, choice: u8) -> serde_json::Value {
    use crate::{explorer::Node, CanvasFocus};
    use serde_json::json;
    const COUNTER_NOTE: &str = "Inferred from interface counter deltas; not packet capture.";
    if choice == 2 {
        let selected = selected_object(app);
        let packets: Vec<_> = app
            .traffic
            .transfers()
            .filter(|transfer| {
                !app.canvas_deselected
                    && match &app.selected {
                        Node::Connection(edge) => *edge == transfer.edge,
                        Node::Link(name) => {
                            let edge = &transfer.edge;
                            let scope = &app.scope().name;
                            (edge.a_scope == *scope && edge.a == *name)
                                || (edge.b_scope == *scope && edge.b == *name)
                        }
                        _ => false,
                    }
            })
            .collect();
        return json!({
            "format_version": 1,
            "scope": "selected",
            "selected": selected,
            "packet_transfers": packets,
            "packet_transfer_note": COUNTER_NOTE
        });
    }

    let scoped = choice != 0;
    let focus = match (&app.canvas_focus, scoped) {
        (_, false) => CanvasFocus::Overview,
        (CanvasFocus::Overview, true) => app.namespace_focus(app.ns),
        (focus, true) => focus.clone(),
    };
    let scopes: Vec<_> = app
        .snapshot
        .scopes
        .iter()
        .filter(|scope| focus.contains(scope))
        .collect();
    let contains = |name: &str| scopes.iter().any(|scope| scope.name == name);
    let edges: Vec<_> = app
        .snapshot
        .edges
        .iter()
        .filter(|edge| contains(&edge.a_scope) || contains(&edge.b_scope))
        .collect();
    let transfers: Vec<_> = app
        .traffic
        .transfers()
        .filter(|transfer| contains(&transfer.edge.a_scope) || contains(&transfer.edge.b_scope))
        .collect();
    if choice == 3 {
        return json!({
            "format_version": 1,
            "scope": "scoped traffic",
            "packet_transfers": transfers,
            "packet_transfer_note": COUNTER_NOTE
        });
    }
    let groups: Vec<_> = app
        .folders
        .names
        .iter()
        .filter(|name| match &focus {
            CanvasFocus::Overview => true,
            CanvasFocus::Group(root)
            | CanvasFocus::Namespace {
                name: root,
                process: false,
            } => *name == root || crate::namespaces::is_child(name, root),
            CanvasFocus::Namespace { process: true, .. } | CanvasFocus::Host(_) => false,
        })
        .collect();
    json!({
        "format_version": 1,
        "scope": if scoped {"scoped"} else {"global"},
        "inventory": {
            "scopes": scopes,
            "edges": edges,
            "groups": groups,
            "warnings": app.snapshot.warnings
        },
        "packet_transfers": transfers,
        "packet_transfer_note": COUNTER_NOTE
    })
}

fn selected_object(app: &crate::App) -> serde_json::Value {
    use crate::explorer::Node;
    use serde_json::json;
    if app.canvas_deselected {
        return serde_json::Value::Null;
    }
    let scope = app.scope();
    match &app.selected {
        Node::Namespace => {
            json!({"type":if app.scope().host {"host"} else {"namespace"}, "data": app.scope()})
        }
        Node::OtherNamespace(name) => {
            let scope = app.snapshot.scopes.iter().find(|s| s.name == *name);
            json!({"type":if scope.is_some_and(|s| s.host) {"host"} else {"namespace"}, "data": scope})
        }
        Node::NamespaceGroup(name) => json!({"type":"namespace_group", "name": name}),
        Node::Link(name) => {
            json!({"type":"interface", "scope":scope.name, "data":scope.links.iter().find(|l| l.name == *name)})
        }
        Node::Links => json!({"type":"interfaces", "scope":scope.name, "data":scope.links}),
        Node::Addresses => {
            let addresses: Vec<_> = scope
                .links
                .iter()
                .map(|link| json!({"interface": link.name, "addresses": link.addresses}))
                .collect();
            json!({"type":"addresses", "scope":scope.name, "data":addresses})
        }
        Node::Connection(edge) => json!({"type":"connection", "data":edge}),
        Node::Routes => json!({"type":"routes", "scope":scope.name, "data":scope.routes}),
        Node::Route(index) => {
            json!({"type":"route", "scope":scope.name, "data":scope.routes.get(*index)})
        }
        Node::Rules => json!({"type":"rules", "scope":scope.name, "data":scope.rules}),
        Node::Rule(index) => {
            json!({"type":"rule", "scope":scope.name, "data":scope.rules.get(*index)})
        }
        _ => serde_json::Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_json_without_overwriting() {
        let path = std::env::temp_dir().join(format!(
            "vis-virt-net-export-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        save(&path, &serde_json::json!({"value": 1})).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(&path).unwrap()).unwrap()
                ["value"],
            1
        );
        assert_eq!(
            save(&path, &serde_json::json!({"value": 2}))
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
        std::fs::remove_file(path).unwrap();
    }
}
