use serde::Serialize;
use std::{
    env,
    fs::OpenOptions,
    io::{self, Write},
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    path::Path,
};

/// Write a new JSON export. The TUI runs as root, so give the caller ownership
/// when sudo supplied an invoking user. Never replace an existing file or symlink.
pub(super) fn save(path: &Path, data: &impl Serialize) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(data)?;
    let owner = env::var("SUDO_UID")
        .ok()
        .and_then(|uid| uid.parse::<libc::uid_t>().ok())
        .zip(
            env::var("SUDO_GID")
                .ok()
                .and_then(|gid| gid.parse::<libc::gid_t>().ok()),
        );

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&json)?;
    file.write_all(b"\n")?;
    if let Some((uid, gid)) = owner.filter(|_| crate::privilege::is_root()) {
        // This descriptor still refers to the newly created file, even if the path changed.
        if unsafe { libc::fchown(file.as_raw_fd(), uid, gid) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(super) fn document(app: &crate::App, choice: u8) -> serde_json::Value {
    use crate::{explorer::Node, CanvasFocus};
    use serde_json::json;
    let scoped = choice != 0;
    let focus = match (&app.canvas_focus, scoped) {
        (_, false) => CanvasFocus::Overview,
        (CanvasFocus::Overview, true) => CanvasFocus::Namespace {
            name: app.scope().name.clone(),
            process: app.scope().current,
        },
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
    let selected = if app.canvas_deselected {
        serde_json::Value::Null
    } else {
        match &app.selected {
            Node::Namespace => json!({"type":"namespace", "data": app.scope()}),
            Node::OtherNamespace(name) => {
                json!({"type":"namespace", "data": app.snapshot.scopes.iter().find(|s| s.name == *name)})
            }
            Node::NamespaceGroup(name) => json!({"type":"namespace_group", "name": name}),
            Node::Link(name) => {
                json!({"type":"interface", "scope":app.scope().name, "data":app.scope().links.iter().find(|l| l.name == *name)})
            }
            Node::Connection(edge) => json!({"type":"connection", "data":edge}),
            Node::Route(index) => {
                json!({"type":"route", "scope":app.scope().name, "data":app.scope().routes.get(*index)})
            }
            Node::Rule(index) => {
                json!({"type":"rule", "scope":app.scope().name, "data":app.scope().rules.get(*index)})
            }
            _ => serde_json::Value::Null,
        }
    };
    if choice == 2 {
        return json!({"format_version":1, "scope":"selected", "selected":selected});
    }
    if choice == 3 {
        return json!({"format_version":1, "scope":"scoped traffic", "packet_transfers":transfers, "packet_transfer_note":"Inferred from interface counter deltas; not packet capture."});
    }
    json!({"format_version":1, "scope":if scoped {"scoped"} else {"global"}, "inventory":{"scopes":scopes,"edges":edges,"warnings":app.snapshot.warnings}, "selected":selected, "packet_transfers":transfers, "packet_transfer_note":"Inferred from interface counter deltas; not packet capture."})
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
