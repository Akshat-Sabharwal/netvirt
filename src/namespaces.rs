use crate::model::Scope;
use std::{
    collections::BTreeSet,
    fs, io,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};

// Bind the presentation to a particular namespace, even if its name is reused.
pub(super) fn host_identity(name: &str) -> io::Result<String> {
    validate_folder(name).map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    let metadata = fs::metadata(Path::new("/var/run/netns").join(name))?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    Ok(format!(
        "{} {} {} {} {}",
        boot.trim(),
        metadata.dev(),
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec(),
    ))
}

pub(super) fn is_host(name: &str) -> bool {
    validate_folder(name).is_ok()
        && fs::read_to_string(crate::state_dir().join("hosts").join(name))
            .is_ok_and(|saved| host_identity(name).is_ok_and(|identity| saved == identity))
}

pub(super) fn save_host(name: &str, identity: &str) -> io::Result<()> {
    if host_identity(name)? != identity {
        return Err(io::Error::other(
            "The network namespace changed during host creation",
        ));
    }
    let hosts = crate::state_dir().join("hosts");
    fs::create_dir_all(&hosts)?;
    fs::write(hosts.join(name), identity)
}

#[derive(Default)]
pub(super) struct Folders {
    pub names: BTreeSet<String>,
    directory: Option<PathBuf>,
}

impl Folders {
    pub fn persistent(directory: impl Into<PathBuf>) -> Self {
        Self {
            names: BTreeSet::new(),
            directory: Some(directory.into()),
        }
    }

    pub fn refresh(&mut self) -> io::Result<()> {
        if let Some(directory) = &self.directory {
            self.names = read_folders(directory)?;
        }
        Ok(())
    }

    pub fn edit(&mut self, name: &str, create: bool) -> Result<(), String> {
        validate_folder(name)?;
        if let Some(directory) = &self.directory {
            if create {
                fs::create_dir_all(directory).and_then(|()| {
                    fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .mode(0o600)
                        .open(directory.join(name))
                        .map(drop)
                })
            } else {
                fs::remove_file(directory.join(name))
            }
            .map_err(|error| format!("Namespace group {name}: {error}"))?;
        } else if (create && self.names.contains(name)) || (!create && !self.names.contains(name)) {
            return Err(if create {
                "The namespace group already exists"
            } else {
                "No saved group with that name"
            }
            .into());
        }
        if create {
            self.names.insert(name.into());
        } else {
            self.names.remove(name);
        }
        Ok(())
    }
}

fn read_folders(directory: &Path) -> io::Result<BTreeSet<String>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error),
    };
    let mut names = BTreeSet::new();
    for entry in entries {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Ok(name) = entry.file_name().into_string() {
                if validate_folder(&name).is_ok() {
                    names.insert(name);
                }
            }
        }
    }
    Ok(names)
}

pub(super) fn validate_folder(name: &str) -> Result<(), String> {
    if name.len() <= 255
        && name.split('.').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        Ok(())
    } else {
        Err("Use letters, digits, hyphens, or underscores within each group name".into())
    }
}

/// A prefix can have a real Linux namespace, children, or both.
#[derive(Clone)]
pub(super) struct Group {
    pub name: String,
    pub label: String,
    pub scope: Option<usize>,
    pub children: Vec<Group>,
    literal: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Choice {
    Namespace(usize),
    Group(String),
}

pub(super) fn hierarchy(scopes: &[Scope], folders: &BTreeSet<String>) -> Vec<Group> {
    let mut roots = Vec::new();
    for (index, scope) in scopes.iter().enumerate() {
        if scope.current || scope.name.split('.').any(str::is_empty) {
            roots.push(Group {
                name: scope.name.clone(),
                label: scope.name.clone(),
                scope: Some(index),
                children: Vec::new(),
                literal: true,
            });
        } else {
            insert(&mut roots, "", &scope.name, Some(index), scope.host);
        }
    }
    for name in folders {
        insert(&mut roots, "", name, None, false);
    }
    roots
}

fn insert(groups: &mut Vec<Group>, prefix: &str, name: &str, index: Option<usize>, host: bool) {
    let (label, rest) = name.split_once('.').unwrap_or((name, ""));
    let full = if prefix.is_empty() {
        label.into()
    } else {
        format!("{prefix}.{label}")
    };
    let literal = host && rest.is_empty();
    let position = groups
        .iter()
        .position(|group| !literal && !group.literal && group.name == full)
        .unwrap_or_else(|| {
            groups.push(Group {
                name: full.clone(),
                label: label.into(),
                scope: None,
                children: Vec::new(),
                literal,
            });
            groups.len() - 1
        });
    let group = &mut groups[position];
    if rest.is_empty() {
        if index.is_some() {
            group.scope = index;
        }
    } else {
        insert(&mut group.children, &full, rest, index, host);
    }
}

impl Group {
    pub fn choice(&self) -> Choice {
        self.scope
            .map_or_else(|| Choice::Group(self.name.clone()), Choice::Namespace)
    }
    pub fn for_scope(groups: &[Self], index: usize) -> Option<Self> {
        groups.iter().find_map(|group| {
            if group.scope == Some(index) {
                Some(group.clone())
            } else {
                Self::for_scope(&group.children, index)
            }
        })
    }

    pub fn find(groups: &[Self], name: &str) -> Option<Self> {
        groups.iter().find_map(|group| {
            if group.name == name && group.scope.is_none() {
                return Some(group.clone());
            }
            Self::find(&group.children, name)
        })
    }

    pub fn visit(&self, depth: usize, f: &mut impl FnMut(&Self, usize)) {
        f(self, depth);
        for child in &self.children {
            child.visit(depth + 1, f);
        }
    }
}

pub(super) fn is_child(name: &str, parent: &str) -> bool {
    !name.split('.').any(str::is_empty)
        && name
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_markers_survive_reopening_and_removal_leaves_other_markers() {
        let dir = std::env::temp_dir().join(format!(
            "netvirt-groups-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut first = Folders::persistent(&dir);
        first.edit("lab", true).unwrap();
        first.edit("lab.routers", true).unwrap();
        assert!(first.edit("../escape", true).is_err());
        let mut reopened = Folders::persistent(&dir);
        reopened.refresh().unwrap();
        assert_eq!(reopened.names, first.names);
        assert!(reopened.edit("lab", true).is_err());
        reopened.edit("lab", false).unwrap();
        first.refresh().unwrap();
        assert_eq!(first.names, BTreeSet::from(["lab.routers".into()]));
        first.edit("lab.routers", false).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn grouping_keeps_the_process_namespace_and_empty_segments_literal() {
        let scopes = [
            Scope {
                name: "current".into(),
                current: true,
                ..Scope::default()
            },
            Scope {
                name: "current.lab".into(),
                ..Scope::default()
            },
            Scope {
                name: "current..literal".into(),
                ..Scope::default()
            },
        ];
        let roots = hierarchy(&scopes, &BTreeSet::new());
        assert_eq!(roots.len(), 3);
        assert_eq!(roots[0].scope, Some(0));
        assert!(roots[0].children.is_empty());
        assert_eq!(roots[1].scope, None);
        assert_eq!(roots[1].children[0].scope, Some(1));
        assert_eq!(roots[2].label, "current..literal");
    }
}
