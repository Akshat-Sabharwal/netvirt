use crate::model::Snapshot;
use std::{
    collections::{hash_map::Entry, HashMap},
    fs::{self, File},
    io::{self, Read},
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::MetadataExt,
    },
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Monitor {
    child: Child,
    events: ChildStdout,
}

impl Monitor {
    fn start(args: &[&str]) -> io::Result<Self> {
        let mut child = Command::new("ip")
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let events = child.stdout.take().expect("monitor stdout is piped");
        let monitor = Self { child, events };
        let fd = monitor.events.as_raw_fd();
        // Only the read end becomes nonblocking. The UI never waits on a monitor.
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(monitor)
    }

    fn changed(&mut self) -> bool {
        self.events
            .read(&mut [0; 8192])
            .is_ok_and(|count| count > 0)
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Registry {
    events: File,
    watch: i32,
}

impl Registry {
    fn new() -> Option<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let mut registry = Self {
            events: unsafe { File::from_raw_fd(fd) },
            watch: -1,
        };
        registry.arm();
        Some(registry)
    }

    fn arm(&mut self) {
        let fd = self.events.as_raw_fd();
        let mask = libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO
            | libc::IN_DELETE_SELF
            | libc::IN_MOVE_SELF;
        let mut watch = unsafe { libc::inotify_add_watch(fd, c"/var/run/netns".as_ptr(), mask) };
        if watch < 0 {
            // iproute2 creates this directory when the first named namespace is registered.
            watch = unsafe { libc::inotify_add_watch(fd, c"/var/run".as_ptr(), mask) };
        }
        if self.watch >= 0 && self.watch != watch {
            unsafe { libc::inotify_rm_watch(fd, self.watch) };
        }
        self.watch = watch;
    }

    fn changed(&mut self) -> bool {
        self.events
            .read(&mut [0; 8192])
            .is_ok_and(|count| count > 0)
    }
}

pub(super) struct NetworkWatch {
    registry: Option<Registry>,
    current: Option<Monitor>,
    named: HashMap<String, NamedMonitor>,
}

struct NamedMonitor {
    handle: Option<(u64, u64)>,
    monitor: Option<Monitor>,
}

const EVENTS: &[&str] = &["monitor", "link", "address", "route", "rule"];

impl NetworkWatch {
    pub fn new() -> Self {
        Self {
            registry: Registry::new(),
            current: Monitor::start(EVENTS).ok(),
            named: HashMap::new(),
        }
    }

    pub fn sync(&mut self, snapshot: &Snapshot) {
        if let Some(registry) = &mut self.registry {
            registry.arm();
        }
        let names: HashMap<_, _> = snapshot
            .scopes
            .iter()
            .filter(|scope| !scope.current && scope.available)
            .map(|scope| {
                let name = scope.name.as_str();
                let handle = fs::metadata(Path::new("/var/run/netns").join(name))
                    .ok()
                    .map(|metadata| (metadata.dev(), metadata.ino()));
                (name, handle)
            })
            .collect();
        // A name can refer to a new kernel namespace after being deleted and reused.
        self.named
            .retain(|name, watcher| names.get(name.as_str()) == Some(&watcher.handle));
        for (name, handle) in names {
            if let Entry::Vacant(entry) = self.named.entry(name.into()) {
                let mut args = vec!["-n", name];
                args.extend_from_slice(EVENTS);
                entry.insert(NamedMonitor {
                    handle,
                    monitor: Monitor::start(&args).ok(),
                });
            }
        }
    }

    pub fn changed(&mut self) -> bool {
        self.current
            .iter_mut()
            .chain(
                self.named
                    .values_mut()
                    .filter_map(|watcher| watcher.monitor.as_mut()),
            )
            .fold(
                self.registry.as_mut().is_some_and(Registry::changed),
                |changed, monitor| monitor.changed() | changed,
            )
    }
}
