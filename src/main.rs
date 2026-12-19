mod action_ui;
mod actions;
mod completion;
mod diagram;
mod explorer;
mod export;
mod guides;
mod inspector;
mod model;
mod namespaces;
mod packet;
mod packet_ui;
mod privilege;
mod recording;
mod routing;
mod system;
mod theme;
mod traffic;
mod ui;
mod watch;
mod workspace;
use action_ui::{Next, Wizard};
use actions::Verb;
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use explorer::{Node, Row};
use model::{Scope, Snapshot};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Position, Rect},
    Terminal,
};
use std::{
    collections::HashSet,
    env, io,
    os::unix::process::CommandExt,
    path::Path,
    sync::{
        mpsc::{self, Receiver, Sender},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};
use system::NamespaceChange;
use watch::NetworkWatch;
use workspace::{Axis, Dock, Preset, View, Workspace};

const PACKET_CACHE_INTERVAL: Duration = Duration::from_secs(4 * 60 * 60);

fn state_dir() -> &'static Path {
    static DIRECTORY: OnceLock<&'static Path> = OnceLock::new();
    DIRECTORY.get_or_init(|| {
        let current = Path::new("/var/lib/netvirt");
        let legacy = Path::new("/var/lib/vis-virt-net");
        if !current.exists() && legacy.exists() {
            legacy
        } else {
            current
        }
    })
}

enum Done {
    Snapshot(Snapshot),
    Output(String, bool, Option<NamespaceChange>),
}

struct CommandJob {
    args: Vec<String>,
    create_host: bool,
}

struct Worker {
    refresh: Sender<()>,
    commands: Sender<CommandJob>,
    results: Receiver<Done>,
    threads: [thread::JoinHandle<()>; 2],
}

impl Worker {
    fn start() -> Self {
        let (refresh, observations) = mpsc::channel();
        let (commands, jobs) = mpsc::channel::<CommandJob>();
        let (done, results) = mpsc::channel();

        // Observe other terminals even while a command is running.
        let inventory_done = done.clone();
        let observer = thread::spawn(move || {
            while observations.recv().is_ok() {
                if inventory_done
                    .send(Done::Snapshot(system::inventory()))
                    .is_err()
                {
                    break;
                }
            }
        });
        let runner = thread::spawn(move || {
            while let Ok(CommandJob { args, create_host }) = jobs.recv() {
                let shown = shell_words::join(&args);
                let timeout = Duration::from_secs(25);
                let result = if create_host {
                    system::create_host(&args, timeout)
                } else {
                    system::run(&args, timeout)
                };
                let success = result.is_ok();
                let change = success.then(|| system::namespace_change(&args)).flatten();
                let text = match result {
                    Ok(s) if s.is_empty() => "Completed successfully.".into(),
                    Ok(s) | Err(s) => s,
                };
                if done
                    .send(Done::Output(format!("$ {shown}\n{text}"), success, change))
                    .is_err()
                {
                    break;
                }
            }
        });
        Self {
            refresh,
            commands,
            results,
            threads: [observer, runner],
        }
    }

    fn finish(self) {
        system::stop_worker_commands();
        drop(self.refresh);
        drop(self.commands);
        drop(self.results);
        for thread in self.threads {
            let _ = thread.join();
        }
    }
}

enum Mode {
    Normal,
    LayoutPicker {
        cursor: usize,
    },
    MovePane {
        target: usize,
        dock: Dock,
    },
    PaneScope {
        view: View,
        cursor: usize,
        local: bool,
    },
    Theme {
        role: usize,
        channel: usize,
    },
    PanePicker {
        pane: usize,
        item: usize,
        add: bool,
    },
    NamespacePicker,
    Shortcuts {
        scroll: usize,
    },
    Guides,
    Actions(Wizard),
    Command(String),
    TrafficExport {
        path: String,
        choice: usize,
    },
}

struct PaneDrag {
    source: usize,
    start: Position,
    pointer: Option<(Position, bool)>,
}
impl CanvasFocus {
    fn name(&self) -> &str {
        match self {
            Self::Overview => "All",
            Self::Group(name) | Self::Host(name) | Self::Namespace { name, .. } => name,
        }
    }

    fn contains(&self, scope: &Scope) -> bool {
        match self {
            Self::Overview => true,
            Self::Group(name) => !scope.current && namespaces::is_child(&scope.name, name),
            Self::Host(name) => scope.host && !scope.current && scope.name == *name,
            Self::Namespace { name, process } => {
                if *process {
                    scope.current && scope.name == *name
                } else {
                    !scope.current
                        && (scope.name == *name || namespaces::is_child(&scope.name, name))
                }
            }
        }
    }

    fn contains_group(&self, group: &str) -> bool {
        match self {
            Self::Overview => true,
            Self::Host(_) | Self::Namespace { process: true, .. } => false,
            Self::Namespace { name, .. } | Self::Group(name) => {
                name == group || namespaces::is_child(group, name)
            }
        }
    }
}

struct App {
    snapshot: Snapshot,
    ns: usize,
    selected: Node,
    canvas_deselected: bool,
    traffic_selection: bool,
    explorer: Vec<Row>,
    explorer_scroll: usize,
    collapsed: HashSet<Node>,
    output_scroll: u16,
    picker: usize,
    picker_group: Option<String>,
    picker_all: bool,
    scroll: u16,
    raw: bool,
    workspace: Workspace,
    guides: guides::Guide,
    diagram: diagram::Diagram,
    folders: namespaces::Folders,
    canvas_focus: CanvasFocus,
    topology_override: Option<CanvasFocus>,
    explorer_override: Option<CanvasFocus>,
    inspector_override: Option<CanvasFocus>,
    traffic: traffic::Traffic,
    packets: packet::History,
    packet_browser: packet_ui::Browser,
    recording: recording::Recording,
    recording_browser: packet_ui::Browser,
    next_packet_cleanup: Instant,
    export_result: Option<Receiver<(String, io::Result<()>)>>,
    traffic_manual: bool,
    traffic_scope: Option<CanvasFocus>,
    traffic_follow_selection: bool,
    pane_move: Option<PaneDrag>,
    resize_origin: Option<Workspace>,
    completion: completion::Cycle,
    command_choice: Option<usize>,
    camera: Option<diagram::Camera>,
    canvas_drag: Option<CanvasDrag>,
    reveal_diagram: bool,
    mode: Mode,
    palette: theme::Palette,
    select_created: Option<String>,
    output: String,
    status: String,
    toast: Option<(String, Instant)>,
    busy: bool,
    refreshing: bool,
    refresh_due: Instant,
    watch: Option<NetworkWatch>,
    network_changed: bool,
    initial_scope: Option<String>,
    demo: bool,
    worker: Worker,
    refresh_after_command: bool,
    pending_command_status: Option<&'static str>,
    hit: ui::HitAreas,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum CanvasFocus {
    #[default]
    Overview,
    Namespace {
        name: String,
        process: bool,
    },
    Host(String),
    Group(String),
}

struct CanvasDrag {
    button: MouseButton,
    last: Position,
    moved: bool,
}

impl App {
    fn new(snapshot: Snapshot, demo: bool, initial_scope: Option<String>, worker: Worker) -> Self {
        let folders = namespaces::Folders::default();
        let diagram = diagram::Diagram::new(
            &snapshot,
            diagram::Zoom::default(),
            &folders.names,
            diagram::ScopeView::All,
        );
        let mut app = Self {
            snapshot,
            ns: 0,
            selected: Node::Namespace,
            canvas_deselected: false,
            traffic_selection: false,
            explorer: Vec::new(),
            explorer_scroll: 0,
            collapsed: default_collapsed(),
            output_scroll: 0,
            picker: 0,
            picker_group: None,
            picker_all: false,
            scroll: 0,
            raw: false,
            workspace: Workspace::default(),
            guides: guides::Guide::default(),
            diagram,
            folders,
            canvas_focus: CanvasFocus::default(),
            topology_override: None,
            explorer_override: None,
            inspector_override: None,
            traffic: traffic::Traffic::default(),
            packets: packet::History::default(),
            packet_browser: packet_ui::Browser::default(),
            recording: recording::Recording::default(),
            recording_browser: packet_ui::Browser::default(),
            next_packet_cleanup: Instant::now() + PACKET_CACHE_INTERVAL,
            export_result: None,
            traffic_manual: false,
            traffic_scope: None,
            traffic_follow_selection: true,
            pane_move: None,
            resize_origin: None,
            completion: completion::Cycle::default(),
            command_choice: None,
            camera: None,
            canvas_drag: None,
            reveal_diagram: true,
            mode: Mode::Normal,
            palette: if demo || cfg!(test) {
                theme::Palette::default()
            } else {
                theme::Palette::load().unwrap_or_default()
            },
            select_created: None,
            output: String::new(),
            status: String::new(),
            toast: None,
            busy: false,
            refreshing: false,
            refresh_due: Instant::now(),
            watch: None,
            network_changed: false,
            initial_scope,
            demo,
            worker,
            refresh_after_command: false,
            pending_command_status: None,
            hit: ui::HitAreas::default(),
        };
        if demo {
            if let Some(index) = app.initial_scope.take().and_then(|name| {
                app.snapshot
                    .scopes
                    .iter()
                    .position(|scope| scope.name == name)
            }) {
                app.ns = index;
                app.pin_scope(index);
                app.reset_canvas();
            }
        }
        app.rebuild_explorer();
        app
    }

    fn scope(&self) -> &Scope {
        &self.snapshot.scopes[self.ns.min(self.snapshot.scopes.len() - 1)]
    }
    fn link_name(&self) -> &str {
        if self.canvas_deselected {
            return "";
        }
        let name = match &self.selected {
            Node::Link(name) => name,
            Node::Connection(edge) if edge.a_scope == self.scope().name => &edge.a,
            Node::Connection(edge) if edge.b_scope == self.scope().name => &edge.b,
            _ => return "",
        };
        self.scope()
            .links
            .iter()
            .find(|link| link.name == *name)
            .map(|link| link.name.as_str())
            .unwrap_or("")
    }

    fn toast(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.toast = Some((self.status.clone(), Instant::now() + Duration::from_secs(4)));
    }

    fn refresh(&mut self, manual: bool) {
        if self.demo || self.refreshing {
            return;
        }
        if manual {
            self.status = "Refreshing inventory…".into();
        }
        self.refreshing = self.worker.refresh.send(()).is_ok();
    }

    fn execute(&mut self, args: Vec<String>) -> bool {
        self.execute_job(args, false)
    }

    fn execute_job(&mut self, args: Vec<String>, create_host: bool) -> bool {
        if self.demo {
            self.toast("Demo mode · network commands are disabled");
            return false;
        }
        if self.busy {
            self.toast("Another command is running");
            return false;
        }
        let command = shell_words::join(&args);
        self.status = format!("Running: {command}");
        self.output = format!("$ {command}\nRunning…");
        self.scroll = 0;
        self.busy = self
            .worker
            .commands
            .send(CommandJob { args, create_host })
            .is_ok();
        if !self.busy {
            self.toast("Command worker unavailable");
        }
        self.busy
    }

    fn poll(&mut self) {
        if Instant::now() >= self.next_packet_cleanup {
            self.clear_packet_caches();
            self.next_packet_cleanup = Instant::now() + PACKET_CACHE_INTERVAL;
        }
        if let Some(result) = self.export_result.as_ref().map(Receiver::try_recv) {
            match result {
                Ok((path, result)) => {
                    self.export_result = None;
                    self.report_export(&path, result);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.export_result = None;
                    self.toast("Export worker stopped");
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        self.packets.poll();
        if self
            .toast
            .as_ref()
            .is_some_and(|(_, deadline)| Instant::now() >= *deadline)
        {
            let (message, _) = self.toast.take().unwrap();
            if self.status == message {
                self.status.clear();
            }
        }
        self.network_changed |= self.watch.as_mut().is_some_and(NetworkWatch::changed);
        while let Ok(done) = self.worker.results.try_recv() {
            match done {
                Done::Snapshot(snapshot) => {
                    self.update_snapshot(snapshot);
                    if !self.refresh_after_command {
                        if let Some(status) = self.pending_command_status.take() {
                            self.busy = false;
                            self.select_new_namespace();
                            self.toast(status);
                        }
                        self.select_created = None;
                    }
                    self.refreshing = false;
                    self.refresh_due = if self.refresh_after_command {
                        Instant::now()
                    } else {
                        Instant::now() + Duration::from_secs(1)
                    };
                    self.refresh_after_command = false;
                    if self.status == "Refreshing inventory…" {
                        self.status = "Inventory updated".into();
                    }
                }
                Done::Output(output, success, change) => {
                    self.output = output;
                    self.output_scroll = 0;
                    self.pending_command_status = Some(if success {
                        "Command finished"
                    } else {
                        "Command failed · see Output"
                    });
                    self.status = "Updating inventory after command…".into();
                    self.refresh_after_command = self.refreshing;
                    self.refresh_due = Instant::now();
                    match change {
                        Some(NamespaceChange::Created(name)) => {
                            self.select_created = Some(name);
                        }
                        Some(NamespaceChange::Deleted(name))
                            if !self.scope().current && self.scope().name == name =>
                        {
                            self.return_to_process_namespace();
                        }
                        _ => {}
                    }
                }
            }
        }
        if self.workspace.views.contains(&View::Traffic) && !self.traffic_manual {
            self.refresh_recording_view(false);
        }
        if self.recording.enabled() {
            self.recording.poll(
                &self.snapshot,
                &self.canvas_focus,
                self.traffic_scope.as_ref(),
            );
        }
        if !self.refreshing && (self.network_changed || Instant::now() >= self.refresh_due) {
            self.network_changed = false;
            self.refresh(false);
        }
    }

    fn clear_packet_caches(&mut self) {
        self.packets.clear_cache();
        self.recording.recent.clear_cache();
    }

    fn update_snapshot(&mut self, snapshot: Snapshot) {
        let previous = self.scope();
        let scope_id = (previous.name.clone(), previous.current);
        let pending_choice = self
            .snapshot
            .scopes
            .get(self.picker)
            .map(|scope| scope.name.clone());
        let previous_entry = match self.selected {
            Node::Route(i) => previous.routes.get(i).cloned(),
            Node::Rule(i) => previous.rules.get(i).cloned(),
            _ => None,
        };

        self.traffic
            .update(&self.snapshot, &snapshot, Instant::now());
        self.packets.update_inventory(&snapshot.scopes);
        self.snapshot = snapshot;
        if let Err(error) = self.folders.refresh() {
            self.status = format!("Could not load namespace groups: {error}");
        }
        if let Some(watch) = &mut self.watch {
            watch.sync(&self.snapshot);
        }
        let scope = self.snapshot.scopes.iter().position(|scope| {
            scope.current == scope_id.1 && (scope.current || scope.name == scope_id.0)
        });
        if let Some(name) = self.initial_scope.take() {
            if let Some(index) = self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.name == name)
            {
                self.ns = index;
                self.pin_scope(index);
                self.camera = None;
            } else {
                self.ns = scope.unwrap_or(0);
            }
        } else if let Some(scope) = scope {
            self.ns = scope;
        } else {
            let pending = self.editing();
            self.return_to_process_namespace();
            if pending {
                self.status = format!(
                    "Namespace {} disappeared. Pending input was closed.",
                    scope_id.0
                );
            }
        }
        if let Some(name) = pending_choice {
            self.picker = self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.name == name)
                .unwrap_or(self.ns);
        }
        if self
            .picker_group
            .as_ref()
            .is_some_and(|name| !self.group_exists(name))
        {
            self.picker_group = None;
        }
        self.selected = match self.selected {
            Node::Route(_) => previous_entry
                .and_then(|entry| self.scope().routes.iter().position(|route| *route == entry))
                .map(Node::Route)
                .unwrap_or(Node::Routes),
            Node::Rule(_) => previous_entry
                .and_then(|entry| self.scope().rules.iter().position(|rule| *rule == entry))
                .map(Node::Rule)
                .unwrap_or(Node::Rules),
            _ => self.selected.clone(),
        };
        self.rebuild_explorer();
        self.rebuild_diagram();
    }

    fn editing(&self) -> bool {
        matches!(self.mode, Mode::Actions(_) | Mode::Command(_))
    }

    fn return_to_process_namespace(&mut self) {
        let index = self
            .snapshot
            .scopes
            .iter()
            .position(|scope| scope.current)
            .unwrap_or(0);
        self.switch_after_change(index);
    }

    fn select_new_namespace(&mut self) {
        let Some(name) = &self.select_created else {
            return;
        };
        if let Some(index) = self
            .snapshot
            .scopes
            .iter()
            .position(|scope| !scope.current && scope.name == *name)
        {
            let kind = if self.snapshot.scopes[index].host {
                "host"
            } else {
                "namespace"
            };
            self.status = format!("Selected {kind} {name}");
            self.select_created = None;
            self.switch_after_change(index);
        }
    }

    fn switch_after_change(&mut self, index: usize) {
        if self.editing() {
            self.mode = Mode::Normal;
        }
        if matches!(self.mode, Mode::NamespacePicker) {
            self.picker = index;
            self.picker_all = false;
            self.picker_group = None;
        }
        if !self.canvas_focus.contains(&self.snapshot.scopes[index]) {
            let focus = if self.snapshot.scopes[index].current {
                None
            } else {
                Some(self.namespace_focus(index))
            };
            self.set_shared_scope(focus);
        }
        self.select_scope(index, None);
    }

    fn rebuild_explorer(&mut self) {
        self.explorer = explorer::rows(
            &self.snapshot,
            self.scope(),
            &self.collapsed,
            &self.folders.names,
            self.pane_scope(View::Explorer),
        );
        let present = match &self.selected {
            Node::Connection(edge) => self.snapshot.edges.contains(edge),
            Node::NamespaceGroup(name) => self.group_exists(name),
            node => self.explorer.iter().any(|row| row.node == *node),
        };
        if !present {
            self.canvas_deselected = true;
            self.selected = Node::Namespace;
            self.scroll = 0;
        }
    }

    fn explorer_index(&self) -> usize {
        self.explorer
            .iter()
            .position(|row| row.node == self.selected)
            .unwrap_or(0)
    }

    fn select_node(&mut self, node: Node) {
        self.canvas_deselected = false;
        self.traffic_selection = true;
        self.selected = node;
        self.scroll = 0;
        self.reveal_diagram = true;
        let section = match self.selected {
            Node::Route(_) => Some(Node::Routes),
            Node::Rule(_) => Some(Node::Rules),
            _ => None,
        };
        let opened_section = section.is_some_and(|section| self.collapsed.remove(&section));
        let opened_root = matches!(
            self.selected,
            Node::Addresses | Node::Routes | Node::Rules | Node::Route(_) | Node::Rule(_)
        ) && self.collapsed.remove(&Node::Namespace);
        if opened_root || opened_section {
            self.rebuild_explorer();
        }
    }

    fn select_scope(&mut self, index: usize, interface: Option<String>) {
        let selected_interface = interface.is_some();
        self.ns = index;
        self.collapsed = default_collapsed();
        self.explorer_scroll = 0;
        self.select_node(interface.map(Node::Link).unwrap_or(Node::Namespace));
        self.traffic_selection = selected_interface;
        self.rebuild_explorer();
    }

    fn open_picker(&mut self) {
        let current = match &self.canvas_focus {
            CanvasFocus::Group(name) => Some(namespaces::Choice::Group(name.clone())),
            _ => Some(namespaces::Choice::Namespace(self.ns)),
        };
        self.picker = self.ns;
        self.set_picker_choice(current);
        self.mode = Mode::NamespacePicker;
    }

    fn picker_choice(&self) -> Option<namespaces::Choice> {
        (!self.picker_all).then(|| {
            self.picker_group
                .as_ref()
                .map_or(namespaces::Choice::Namespace(self.picker), |name| {
                    namespaces::Choice::Group(name.clone())
                })
        })
    }

    fn set_picker_choice(&mut self, choice: Option<namespaces::Choice>) {
        self.picker_all = choice.is_none();
        self.picker_group = match choice {
            Some(namespaces::Choice::Namespace(index)) => {
                self.picker = index;
                None
            }
            Some(namespaces::Choice::Group(name)) => Some(name),
            None => None,
        };
    }

    fn step_namespace_picker(&mut self, delta: i32) {
        self.move_namespace_picker(|index, count| step(index, delta, count));
    }

    fn move_namespace_picker(&mut self, choose: impl FnOnce(usize, usize) -> usize) {
        let mut order = vec![None];
        for group in namespaces::hierarchy(&self.snapshot.scopes, &self.folders.names) {
            group.visit(0, &mut |entry, _| order.push(Some(entry.choice())));
        }
        let current = self.picker_choice();
        let index = order
            .iter()
            .position(|choice| *choice == current)
            .unwrap_or(0);
        if let Some(choice) = order.get(choose(index, order.len())).cloned() {
            self.set_picker_choice(choice);
        }
    }

    fn scroll_shortcuts(&self, scroll: usize, delta: i32) -> usize {
        step(
            scroll.min(self.hit.shortcuts_max_scroll),
            delta,
            self.hit.shortcuts_max_scroll + 1,
        )
    }

    fn open_namespace_choice(&mut self, choice: Option<namespaces::Choice>) {
        let focus = choice.map(|choice| match choice {
            namespaces::Choice::Namespace(index) => self.namespace_focus(index),
            namespaces::Choice::Group(name) => CanvasFocus::Group(name),
        });
        self.set_shared_scope(focus);
    }

    fn toggle_branch(&mut self) {
        if self
            .explorer
            .get(self.explorer_index())
            .is_none_or(|row| row.node != self.selected || row.toggle_column.is_none())
        {
            return;
        }
        if !self.collapsed.remove(&self.selected) {
            self.collapsed.insert(self.selected.clone());
        }
        self.rebuild_explorer();
    }

    fn follow(&mut self) {
        let target = match &self.selected {
            Node::OtherNamespace(namespace) => Some((namespace.clone(), None)),
            Node::Link(name) => explorer::peer(&self.snapshot, &self.scope().name, name)
                .map(|(namespace, link)| (namespace.to_string(), Some(link.to_string()))),
            Node::Route(index) => self.scope().routes.get(*index).and_then(|route| {
                let interface = route["dev"].as_str()?;
                self.scope()
                    .links
                    .iter()
                    .any(|link| link.name == interface)
                    .then(|| (self.scope().name.clone(), Some(interface.to_string())))
            }),
            _ => None,
        };
        if let Some((namespace, link)) = target {
            if let Some(index) = self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.name == namespace)
            {
                self.select_scope(index, link);
            }
        } else {
            self.toggle_branch();
        }
    }

    fn move_selection(&mut self, delta: i32) {
        if self.workspace.focused_view() == View::Explorer {
            let namespace = self.pane_namespace(View::Explorer);
            if namespace != self.ns {
                self.select_scope(namespace, None);
            }
        }
        match self.workspace.focused_view() {
            View::Inspector => {
                self.scroll = (i32::from(self.scroll) + delta).clamp(0, i32::from(u16::MAX)) as u16;
            }
            View::Output => {
                self.output_scroll =
                    (i32::from(self.output_scroll) + delta).clamp(0, i32::from(u16::MAX)) as u16;
            }
            View::Topology => self.pan_canvas(0, delta),
            View::Explorer if !self.explorer.is_empty() => {
                let index = step(self.explorer_index(), delta, self.explorer.len());
                self.select_node(self.explorer[index].node.clone());
            }
            View::Explorer | View::Traffic | View::Guides => {}
        }
    }

    fn diagram_target(&self) -> diagram::Target {
        if let Node::OtherNamespace(name) = &self.selected {
            if let Some(index) = self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.name == *name)
            {
                return diagram::Target::new(index, Node::Namespace);
            }
        }
        if matches!(self.selected, Node::NamespaceGroup(_)) {
            return diagram::Target::new(usize::MAX, self.selected.clone());
        }
        let node = match &self.selected {
            Node::Routes | Node::Rules | Node::Addresses
                if !matches!(self.topology_focus(), CanvasFocus::Overview) =>
            {
                self.selected.clone()
            }
            Node::Rule(_) if !matches!(self.topology_focus(), CanvasFocus::Overview) => Node::Rules,
            Node::Rule(_)
            | Node::Routes
            | Node::Rules
            | Node::Addresses
            | Node::Links
            | Node::Neighbors => Node::Namespace,
            node => node.clone(),
        };
        diagram::Target::new(self.ns, node)
    }

    fn diagram_reveal_target(&self, selected: &diagram::Target) -> diagram::Target {
        let Node::Route(index) = selected.node else {
            return selected.clone();
        };
        let node = self
            .scope()
            .routes
            .get(index)
            .into_iter()
            .flat_map(routing::devices)
            .find(|dev| self.scope().links.iter().any(|link| link.name == *dev))
            .map_or(Node::Namespace, |dev| Node::Link(dev.into()));
        diagram::Target::new(selected.scope, node)
    }

    fn select_diagram(&mut self, target: diagram::Target, reveal: bool) {
        if target.scope != self.ns && target.scope < self.snapshot.scopes.len() {
            self.select_scope(target.scope, None);
        }
        self.select_node(target.node);
        self.reveal_diagram = reveal;
    }

    fn group_exists(&self, name: &str) -> bool {
        !self
            .snapshot
            .scopes
            .iter()
            .any(|scope| !scope.current && scope.name == name)
            && (self.folders.names.contains(name)
                || self
                    .folders
                    .names
                    .iter()
                    .any(|folder| namespaces::is_child(folder, name))
                || self
                    .snapshot
                    .scopes
                    .iter()
                    .any(|scope| !scope.current && namespaces::is_child(&scope.name, name)))
    }

    fn pinned_namespace(&self) -> Option<usize> {
        match self.topology_focus() {
            CanvasFocus::Host(name) => self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.host && scope.name == *name),
            CanvasFocus::Namespace { name, process } => {
                self.snapshot.scopes.iter().position(|scope| {
                    scope.current == *process && (*process || scope.name == *name)
                })
            }
            _ => None,
        }
    }

    fn pin_scope(&mut self, index: usize) {
        self.canvas_focus = self.namespace_focus(index);
    }

    fn namespace_focus(&self, index: usize) -> CanvasFocus {
        let scope = &self.snapshot.scopes[index];
        if scope.host {
            return CanvasFocus::Host(scope.name.clone());
        }
        CanvasFocus::Namespace {
            name: scope.name.clone(),
            process: scope.current,
        }
    }

    fn topology_focus(&self) -> &CanvasFocus {
        self.topology_override
            .as_ref()
            .unwrap_or(&self.canvas_focus)
    }

    fn pane_override(&self, view: View) -> Option<&CanvasFocus> {
        match view {
            View::Topology => self.topology_override.as_ref(),
            View::Traffic => self.traffic_scope.as_ref(),
            View::Explorer => self.explorer_override.as_ref(),
            View::Inspector => self.inspector_override.as_ref(),
            View::Output | View::Guides => None,
        }
    }

    fn pane_scope(&self, view: View) -> &CanvasFocus {
        self.pane_override(view).unwrap_or(&self.canvas_focus)
    }

    fn pane_namespace(&self, view: View) -> usize {
        let focus = self.pane_scope(view);
        if focus.contains(self.scope()) {
            self.ns
        } else {
            self.snapshot
                .scopes
                .iter()
                .position(|scope| focus.contains(scope))
                .unwrap_or(self.ns)
        }
    }

    fn set_shared_scope(&mut self, focus: Option<CanvasFocus>) {
        self.canvas_focus = focus.unwrap_or_default();
        let target = match &self.canvas_focus {
            CanvasFocus::Host(name) => self
                .snapshot
                .scopes
                .iter()
                .position(|scope| scope.host && scope.name == *name),
            CanvasFocus::Namespace { name, process } => {
                self.snapshot.scopes.iter().position(|scope| {
                    scope.current == *process && (*process || scope.name == *name)
                })
            }
            CanvasFocus::Group(_) if !self.canvas_focus.contains(self.scope()) => self
                .snapshot
                .scopes
                .iter()
                .position(|scope| self.canvas_focus.contains(scope)),
            _ => None,
        };
        if let Some(index) = target {
            self.select_scope(index, None);
        }
        self.canvas_deselected = false;
        self.traffic_selection = false;
        if let CanvasFocus::Group(name) = &self.canvas_focus {
            self.select_node(Node::NamespaceGroup(name.clone()));
            self.traffic_selection = false;
        }
        self.reset_canvas();
        if matches!(self.topology_focus(), CanvasFocus::Overview) {
            self.reveal_diagram = false;
        }
    }

    fn canvas_scope_name(&self) -> Option<&str> {
        match self.topology_focus() {
            CanvasFocus::Namespace { .. } | CanvasFocus::Host(_) => self
                .pinned_namespace()
                .map(|index| self.snapshot.scopes[index].name.as_str()),
            CanvasFocus::Group(name) => Some(name),
            CanvasFocus::Overview => None,
        }
    }

    fn scope_view(&self) -> diagram::ScopeView<'_> {
        match self.topology_focus() {
            CanvasFocus::Overview => diagram::ScopeView::All,
            CanvasFocus::Namespace { .. } | CanvasFocus::Host(_) => self
                .pinned_namespace()
                .map_or(diagram::ScopeView::All, diagram::ScopeView::Namespace),
            CanvasFocus::Group(name) => diagram::ScopeView::Group(name),
        }
    }

    fn rebuild_diagram(&mut self) {
        let resolve = |scope: &CanvasFocus| match scope {
            CanvasFocus::Host(name)
                if !self
                    .snapshot
                    .scopes
                    .iter()
                    .any(|scope| scope.host && scope.name == *name) =>
            {
                CanvasFocus::Overview
            }
            CanvasFocus::Namespace { name, process }
                if !self.snapshot.scopes.iter().any(|scope| {
                    scope.current == *process && (*process || scope.name == *name)
                }) =>
            {
                if !*process && self.group_exists(name) {
                    CanvasFocus::Group(name.clone())
                } else {
                    CanvasFocus::Overview
                }
            }
            CanvasFocus::Group(name) if !self.group_exists(name) => self
                .snapshot
                .scopes
                .iter()
                .position(|scope| !scope.current && scope.name == *name)
                .map_or(CanvasFocus::Overview, |index| self.namespace_focus(index)),
            _ => scope.clone(),
        };
        let shared = resolve(&self.canvas_focus);
        let topology = self.topology_override.as_ref().map(resolve);
        let traffic = self.traffic_scope.as_ref().map(resolve);
        let explorer = self.explorer_override.as_ref().map(resolve);
        let inspector = self.inspector_override.as_ref().map(resolve);
        if shared != self.canvas_focus || topology != self.topology_override {
            self.camera = None;
        }
        self.canvas_focus = shared;
        self.topology_override = topology;
        self.traffic_scope = traffic;
        self.explorer_override = explorer;
        self.inspector_override = inspector;
        self.diagram = diagram::Diagram::new(
            &self.snapshot,
            self.diagram.zoom,
            &self.folders.names,
            self.scope_view(),
        );
    }

    fn reset_canvas(&mut self) {
        self.camera = None;
        self.reveal_diagram = true;
        self.rebuild_diagram();
        self.rebuild_explorer();
    }

    fn focus_selection(&mut self) {
        let focus = match self.selected.clone() {
            Node::NamespaceGroup(name) => CanvasFocus::Group(name),
            Node::OtherNamespace(name) => {
                if let Some(index) = self
                    .snapshot
                    .scopes
                    .iter()
                    .position(|scope| scope.name == name)
                {
                    self.select_scope(index, None);
                }
                self.namespace_focus(self.ns)
            }
            _ => self.namespace_focus(self.ns),
        };
        if self.topology_override.is_some() {
            self.topology_override = Some(focus);
        } else {
            self.canvas_focus = focus;
        }
        self.reset_canvas();
    }

    fn toggle_canvas_focus(&mut self) {
        if matches!(self.topology_focus(), CanvasFocus::Overview) {
            self.focus_selection();
        } else {
            self.show_all_namespaces();
        }
    }

    fn show_all_namespaces(&mut self) {
        if self.topology_override.is_some() {
            self.topology_override = Some(CanvasFocus::Overview);
        } else {
            self.canvas_focus = CanvasFocus::Overview;
        }
        self.reset_canvas();
        self.reveal_diagram = false;
    }

    fn wizard(&self, verb: Verb) -> Wizard {
        let scope = self.pane_scope(self.workspace.focused_view());
        let group = if let CanvasFocus::Group(name) = scope {
            Some(name.as_str())
        } else {
            None
        };
        let outside = !scope.contains(self.scope());
        Wizard::new(verb).in_group(group).scoped(
            scope.clone(),
            self.canvas_deselected || outside || matches!(self.selected, Node::Connection(_)),
        )
    }

    fn pan_canvas(&mut self, dx: i32, dy: i32) {
        if let Some(camera) = &mut self.camera {
            self.diagram.pan(camera, self.hit.canvas, dx, dy);
            self.reveal_diagram = false;
        }
    }

    fn zoom_canvas(&mut self, action: diagram::ZoomAction, point: Option<Position>) {
        use diagram::ZoomAction;
        let area = self.hit.canvas;
        if area.is_empty() {
            return;
        }
        let step = match action {
            ZoomAction::Out => -1,
            ZoomAction::In => 1,
            ZoomAction::Fit => {
                self.diagram = diagram::Diagram::fit(
                    &self.snapshot,
                    area,
                    &self.folders.names,
                    self.scope_view(),
                );
                self.camera = Some(self.diagram.centered(area));
                self.reveal_diagram = false;
                return;
            }
        };
        let level = self.diagram.zoom.step(step);
        if level == self.diagram.zoom {
            return;
        }
        let anchor = point
            .unwrap_or_else(|| Position::new(area.x + area.width / 2, area.y + area.height / 2));
        let next = diagram::Diagram::new(
            &self.snapshot,
            level,
            &self.folders.names,
            self.scope_view(),
        );
        let target = self
            .hit
            .diagram
            .at(anchor)
            .and_then(|index| self.diagram.target(index));
        let camera = self.camera.unwrap_or_else(|| self.diagram.centered(area));
        self.camera = Some(next.anchored_camera(&self.diagram, camera, area, anchor, target));
        self.diagram = next;
        self.reveal_diagram = false;
    }

    fn open_pane_picker(&mut self, pane: usize) {
        let item = View::ALL
            .iter()
            .position(|view| *view == self.workspace.views[pane])
            .unwrap_or(0);
        self.mode = Mode::PanePicker {
            pane,
            item,
            add: false,
        };
    }

    fn open_add_pane(&mut self, pane: usize) {
        if self.workspace.missing().is_empty() {
            self.toast("All views are already open");
        } else {
            self.mode = Mode::PanePicker {
                pane,
                item: 0,
                add: true,
            };
        }
    }

    fn pane_choices(&self, add: bool) -> Vec<View> {
        if add {
            self.workspace.missing()
        } else {
            View::ALL.to_vec()
        }
    }

    fn choose_pane(&mut self, pane: usize, item: usize, add: bool) {
        if let Some(view) = self.pane_choices(add).get(item).copied() {
            if add {
                self.workspace
                    .add_beside(pane, view, self.hit.pane_frames[pane]);
            } else {
                self.workspace.set_view(pane, view);
            }
        }
    }

    fn move_menu(&self) -> Option<Rect> {
        let visible = self.hit.pane_frames.iter().filter(|pane| !pane.is_empty());
        (self.workspace.views.len() > 1 && visible.count() == 1).then(|| {
            let height = self.workspace.views.len() as u16 + 2;
            center(self.hit.workspace, 38, height)
        })
    }

    fn move_slots(&self) -> Vec<(usize, Rect)> {
        if let Some(menu) = self.move_menu() {
            let rows = if menu.height >= self.workspace.views.len() as u16 + 2 && menu.width >= 3 {
                menu.inner(ratatui::layout::Margin::new(1, 1))
            } else {
                menu
            };
            return self
                .workspace
                .order()
                .into_iter()
                .take(usize::from(rows.height))
                .enumerate()
                .map(|(i, pane)| (pane, Rect::new(rows.x, rows.y + i as u16, rows.width, 1)))
                .collect();
        }
        self.hit
            .pane_frames
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, area)| !area.is_empty())
            .collect()
    }

    fn pane_drop(&self, source: usize, pointer: Position, swap: bool) -> Option<(usize, Dock)> {
        let slots = self.move_slots();
        let menu = self.move_menu().is_some();
        let (target, bounds) = slots
            .iter()
            .copied()
            .find(|(_, area)| area.contains(pointer))
            .or_else(|| {
                if menu || !self.hit.workspace.contains(pointer) {
                    return None;
                }
                // A divider also belongs to the neighboring pane when docking.
                slots.iter().copied().find(|(pane, area)| {
                    let x = pointer.x.clamp(area.x, area.right() - 1);
                    let y = pointer.y.clamp(area.y, area.bottom() - 1);
                    *pane != source
                        && pointer.x.abs_diff(x).saturating_add(pointer.y.abs_diff(y)) == 1
                })
            })?;
        if source == target {
            return None;
        }
        if swap || menu || self.hit.pane_titles[target].contains(pointer) {
            return Some((target, Dock::Swap));
        }
        let dock = Dock::at(bounds, pointer);
        let dock = if dock != Dock::Swap
            && self
                .workspace
                .docked(source, target, dock, self.hit.workspace)
                .is_none()
        {
            Dock::Swap
        } else {
            dock
        };
        Some((target, dock))
    }

    fn move_pane(&mut self, source: usize, target: usize, dock: Dock) -> bool {
        if let Some(next) = self
            .workspace
            .docked(source, target, dock, self.hit.workspace)
        {
            self.workspace = next;
            true
        } else {
            self.toast("That drop needs more room");
            false
        }
    }

    fn next_move_target(&self, current: usize, reverse: bool) -> usize {
        let order = self.workspace.order();
        let step = if reverse { order.len() - 1 } else { 1 };
        let current = order.iter().position(|pane| *pane == current).unwrap();
        let next = (current + step) % order.len();
        let next = if order[next] == self.workspace.focused {
            (next + step) % order.len()
        } else {
            next
        };
        order[next]
    }

    fn cancel_pane_drag(&mut self) {
        self.pane_move = None;
        if let Some(original) = self.resize_origin.take() {
            self.workspace = original;
        }
        self.workspace.dragging = None;
    }

    fn focus_browser(&mut self) {
        if self.workspace.focused_view() == View::Inspector {
            self.workspace.focus_next(false);
        }
    }

    fn back_in_explorer(&mut self) {
        let row = &self.explorer[self.explorer_index()];
        if row.node != self.selected {
            self.select_node(Node::Namespace);
        } else if !self.collapsed.contains(&self.selected) && row.toggle_column.is_some() {
            self.toggle_branch();
        } else if let Some(parent) = row.parent.clone() {
            self.select_node(parent);
        }
    }

    fn key(&mut self, mut k: event::KeyEvent) -> bool {
        if k.kind == KeyEventKind::Release {
            return false;
        }
        if k.code == KeyCode::Tab && k.modifiers.contains(KeyModifiers::SHIFT) {
            k.code = KeyCode::BackTab;
        }
        self.canvas_drag = None;
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return true;
        }
        if self.pane_move.is_some() || self.resize_origin.is_some() {
            if k.code == KeyCode::Esc {
                self.cancel_pane_drag();
            }
            return false;
        }
        if matches!(self.mode, Mode::Normal) && self.workspace.focused_view() == View::Traffic {
            let browser = self.traffic_browser();
            let divider_key = k.modifiers.contains(KeyModifiers::ALT)
                && matches!(
                    k.code,
                    KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                );
            if k.code == KeyCode::Char('g') && !browser.editing() {
                self.open_pane_scope(View::Traffic);
                return false;
            }
            if k.code == KeyCode::Char('v') && !browser.editing() && !self.traffic_manual {
                self.toggle_traffic_selection();
                return false;
            }
            if !browser.editing() && matches!(k.code, KeyCode::F(4) | KeyCode::Char('e')) {
                self.open_traffic_export();
                return false;
            }
            if browser.editing()
                || (matches!(k.code, KeyCode::Tab | KeyCode::BackTab) && browser.showing_detail())
                || (!divider_key
                    && matches!(
                        k.code,
                        KeyCode::F(2..=3)
                            | KeyCode::F(5)
                            | KeyCode::Char('/')
                            | KeyCode::Enter
                            | KeyCode::Esc
                            | KeyCode::Up
                            | KeyCode::Down
                            | KeyCode::Home
                            | KeyCode::End
                            | KeyCode::PageUp
                            | KeyCode::PageDown
                    ))
            {
                self.traffic_key(k);
                return false;
            }
        }
        if matches!(self.mode, Mode::Normal)
            && self.workspace.focused_view() == View::Guides
            && self.guides.key(k.code, &self.hit.guides)
        {
            return false;
        }
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        if !matches!(
            k.code,
            KeyCode::Tab
                | KeyCode::BackTab
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Char(' ')
                | KeyCode::Null
        ) {
            self.completion.reset();
        }
        let verb = match k.code {
            KeyCode::Char(key) if k.kind == KeyEventKind::Press && k.modifiers.is_empty() => {
                Verb::ALL.into_iter().find(|verb| verb.shortcut() == key)
            }
            _ => None,
        };
        if let Some(verb) = verb.filter(|_| {
            matches!(&mode, Mode::Normal)
                || matches!(&mode, Mode::Actions(wizard) if !wizard.configuring())
        }) {
            self.mode = Mode::Actions(self.wizard(verb));
            return false;
        }
        match mode {
            Mode::Normal => match k.code {
                KeyCode::F(6) => self.show_traffic(true),
                KeyCode::F(7) => self.show_traffic(false),
                KeyCode::Char('q') => return true,
                KeyCode::Char('r') => self.refresh(true),
                KeyCode::Char('n') => self.open_picker(),
                KeyCode::Char('g')
                    if !matches!(self.workspace.focused_view(), View::Output | View::Guides) =>
                {
                    self.open_pane_scope(self.workspace.focused_view())
                }
                KeyCode::Char('p') => self.open_pane_picker(self.workspace.focused),
                KeyCode::Char('L') => self.mode = Mode::LayoutPicker { cursor: 0 },
                KeyCode::Char('M') if self.workspace.views.len() > 1 => {
                    self.mode = Mode::MovePane {
                        target: self.next_move_target(self.workspace.focused, false),
                        dock: Dock::Swap,
                    };
                }
                KeyCode::Char('P') if k.kind == KeyEventKind::Press => {
                    self.open_add_pane(self.workspace.focused)
                }
                KeyCode::Char('X') => self.workspace.close(self.workspace.focused),
                KeyCode::Char('Z') => self.workspace.zoomed = !self.workspace.zoomed,
                KeyCode::Char('C') => {
                    self.mode = Mode::Theme {
                        role: 0,
                        channel: 0,
                    }
                }
                KeyCode::Char('?') => self.mode = Mode::Shortcuts { scroll: 0 },
                KeyCode::F(1) | KeyCode::Char('t') if k.kind == KeyEventKind::Press => {
                    self.mode = Mode::Guides
                }
                KeyCode::Char('j') => {
                    self.raw = !self.raw;
                    self.scroll = 0;
                }
                KeyCode::Char(':') => self.open_command(),
                KeyCode::Tab | KeyCode::BackTab => {
                    self.workspace.focus_next(k.code == KeyCode::BackTab)
                }
                KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down
                    if k.modifiers.contains(KeyModifiers::ALT) =>
                {
                    let axis = if matches!(k.code, KeyCode::Left | KeyCode::Right) {
                        Axis::Columns
                    } else {
                        Axis::Rows
                    };
                    let delta = if matches!(k.code, KeyCode::Left | KeyCode::Up) {
                        -3
                    } else {
                        3
                    };
                    self.workspace.resize_by(self.hit.workspace, axis, delta);
                }
                KeyCode::Up => self.move_selection(-1),
                KeyCode::Down => self.move_selection(1),
                KeyCode::PageUp => self.move_selection(-10),
                KeyCode::PageDown => self.move_selection(10),
                KeyCode::Left | KeyCode::Right
                    if self.workspace.focused_view() == View::Topology =>
                {
                    let dx = if k.code == KeyCode::Left { -3 } else { 3 };
                    self.pan_canvas(dx, 0);
                }
                KeyCode::Char('+' | '=') if self.workspace.focused_view() == View::Topology => {
                    self.zoom_canvas(diagram::ZoomAction::In, None);
                }
                KeyCode::Char('-') if self.workspace.focused_view() == View::Topology => {
                    self.zoom_canvas(diagram::ZoomAction::Out, None);
                }
                KeyCode::Char('0') if self.workspace.focused_view() == View::Topology => {
                    self.zoom_canvas(diagram::ZoomAction::Fit, None);
                }
                KeyCode::Char('f') if self.workspace.focused_view() == View::Topology => {
                    self.toggle_canvas_focus()
                }
                KeyCode::Backspace
                    if self.workspace.focused_view() == View::Topology
                        && !matches!(self.topology_focus(), CanvasFocus::Overview) =>
                {
                    self.toggle_canvas_focus()
                }
                KeyCode::Char('[' | ']') if self.workspace.focused_view() == View::Topology => {
                    let delta = if k.code == KeyCode::Char('[') { -1 } else { 1 };
                    if let Some(target) = self.diagram.next(&self.diagram_target(), delta).cloned()
                    {
                        self.select_diagram(target, true);
                    }
                }
                KeyCode::Home if self.workspace.focused_view() == View::Topology => {
                    let target = diagram::Target::new(self.ns, Node::Namespace);
                    if let Some(camera) = &mut self.camera {
                        self.diagram.reveal(camera, self.hit.canvas, &target);
                    }
                }
                KeyCode::Left if self.workspace.focused_view() == View::Explorer => {
                    self.back_in_explorer()
                }
                KeyCode::Right if self.workspace.focused_view() == View::Explorer => {
                    if self.collapsed.contains(&self.selected) {
                        self.toggle_branch();
                    } else if self
                        .explorer
                        .get(self.explorer_index() + 1)
                        .is_some_and(|row| row.parent.as_ref() == Some(&self.selected))
                    {
                        self.move_selection(1);
                    } else {
                        self.follow();
                    }
                }
                KeyCode::Char('1') => self.select_root_section(Node::Namespace),
                KeyCode::Char('2') => self.select_root_section(Node::Routes),
                KeyCode::Char('3') => self.select_root_section(Node::Rules),
                KeyCode::Char('4') => self.open_output(),
                KeyCode::Esc => {
                    self.focus_browser();
                    self.select_node(self.selected.clone());
                }
                KeyCode::Enter
                    if self.workspace.focused_view() == View::Topology
                        && matches!(
                            self.selected,
                            Node::Namespace | Node::OtherNamespace(_) | Node::NamespaceGroup(_)
                        ) =>
                {
                    self.focus_selection()
                }
                KeyCode::Enter
                    if matches!(
                        self.workspace.focused_view(),
                        View::Explorer | View::Topology
                    ) =>
                {
                    self.follow()
                }
                _ => {}
            },
            Mode::LayoutPicker { mut cursor } => {
                match k.code {
                    KeyCode::Esc => return false,
                    KeyCode::Tab | KeyCode::BackTab => {
                        cursor =
                            cycle_index(cursor, k.code == KeyCode::BackTab, Preset::ALL.len() + 1)
                    }
                    KeyCode::Up => cursor = step(cursor, -1, Preset::ALL.len() + 1),
                    KeyCode::Down => cursor = step(cursor, 1, Preset::ALL.len() + 1),
                    KeyCode::Home => cursor = 0,
                    KeyCode::End => cursor = Preset::ALL.len(),
                    KeyCode::Enter => {
                        self.select_layout_option(cursor);
                        return false;
                    }
                    _ => {}
                }
                self.mode = Mode::LayoutPicker { cursor };
            }
            Mode::PaneScope {
                view,
                mut cursor,
                mut local,
            } => {
                let choices = self.scope_choices();
                match k.code {
                    KeyCode::Esc => return false,
                    KeyCode::Enter => {
                        self.select_pane_scope(
                            view,
                            cursor,
                            local || k.modifiers.contains(KeyModifiers::SHIFT),
                        );
                        return false;
                    }
                    KeyCode::Char(' ') => local = !local,
                    KeyCode::Tab | KeyCode::BackTab => {
                        cursor = cycle_index(cursor, k.code == KeyCode::BackTab, choices.len())
                    }
                    KeyCode::Up => cursor = step(cursor, -1, choices.len()),
                    KeyCode::Down => cursor = step(cursor, 1, choices.len()),
                    KeyCode::Home => cursor = 0,
                    KeyCode::End => cursor = choices.len().saturating_sub(1),
                    _ => {}
                }
                self.mode = Mode::PaneScope {
                    view,
                    cursor,
                    local,
                };
            }
            Mode::Theme {
                mut role,
                mut channel,
            } => {
                let mut changed = false;
                match k.code {
                    KeyCode::Esc | KeyCode::Enter => return false,
                    KeyCode::Tab | KeyCode::BackTab => {
                        let index = cycle_index(
                            role * 3 + channel,
                            k.code == KeyCode::BackTab,
                            theme::ROLE_NAMES.len() * 3,
                        );
                        role = index / 3;
                        channel = index % 3;
                    }
                    KeyCode::Up => role = step(role, -1, theme::ROLE_NAMES.len()),
                    KeyCode::Down => role = step(role, 1, theme::ROLE_NAMES.len()),
                    KeyCode::Left => channel = step(channel, -1, 3),
                    KeyCode::Right => channel = step(channel, 1, 3),
                    KeyCode::Char('+') | KeyCode::Char('=') => {
                        self.palette.colors[role][channel] =
                            self.palette.colors[role][channel].saturating_add(1);
                        changed = true;
                    }
                    KeyCode::Char('-') => {
                        self.palette.colors[role][channel] =
                            self.palette.colors[role][channel].saturating_sub(1);
                        changed = true;
                    }
                    KeyCode::PageUp | KeyCode::PageDown => {
                        let value = &mut self.palette.colors[role][channel];
                        *value = if k.code == KeyCode::PageUp {
                            value.saturating_add(16)
                        } else {
                            value.saturating_sub(16)
                        };
                        changed = true;
                    }
                    KeyCode::Char('1'..='3') => {
                        if let KeyCode::Char(c) = k.code {
                            self.palette = theme::Palette::preset(c as usize - '1' as usize);
                            changed = true;
                        }
                    }
                    KeyCode::Char('b') => {
                        self.palette.bold_headings = !self.palette.bold_headings;
                        changed = true;
                    }
                    _ => {}
                }
                if changed {
                    self.save_theme();
                }
                self.mode = Mode::Theme { role, channel };
            }
            Mode::TrafficExport {
                mut path,
                mut choice,
            } => {
                match k.code {
                    KeyCode::Esc => return false,
                    KeyCode::Up | KeyCode::Down => {
                        let next = step(
                            choice,
                            if k.code == KeyCode::Up { -1 } else { 1 },
                            export::TRAFFIC_OPTIONS.len(),
                        );
                        if next != choice {
                            choice = next;
                            path = export::TRAFFIC_OPTIONS[choice].2.into();
                            self.completion.reset();
                        }
                    }
                    KeyCode::Tab | KeyCode::BackTab | KeyCode::Null => {
                        self.completion.apply(
                            &mut path,
                            k.code == KeyCode::BackTab,
                            completion::paths,
                        );
                    }
                    KeyCode::Backspace => {
                        path.pop();
                    }
                    KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        path.clear()
                    }
                    KeyCode::Enter if k.kind == KeyEventKind::Press => {
                        self.start_traffic_export(&path, choice);
                        return false;
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        path.push(c)
                    }
                    _ => {}
                }
                self.mode = Mode::TrafficExport { path, choice };
            }
            Mode::MovePane {
                mut target,
                mut dock,
            } => {
                match k.code {
                    KeyCode::Esc => return false,
                    KeyCode::Tab | KeyCode::BackTab => {
                        target = self.next_move_target(target, k.code == KeyCode::BackTab);
                    }
                    KeyCode::Left => dock = Dock::Left,
                    KeyCode::Right => dock = Dock::Right,
                    KeyCode::Up => dock = Dock::Above,
                    KeyCode::Down => dock = Dock::Below,
                    KeyCode::Char(' ') => dock = Dock::Swap,
                    KeyCode::Enter
                        if k.kind == KeyEventKind::Press
                            && self.move_pane(self.workspace.focused, target, dock) =>
                    {
                        return false;
                    }
                    _ => {}
                }
                self.mode = Mode::MovePane { target, dock };
            }
            Mode::PanePicker {
                pane,
                mut item,
                add,
            } => {
                let count = self.pane_choices(add).len();
                match k.code {
                    KeyCode::Esc => return false,
                    KeyCode::Enter if k.kind == KeyEventKind::Press => {
                        self.choose_pane(pane, item, add);
                        return false;
                    }
                    KeyCode::Up => item = step(item, -1, count),
                    KeyCode::Down => item = step(item, 1, count),
                    KeyCode::Tab | KeyCode::BackTab => {
                        item = cycle_index(item, k.code == KeyCode::BackTab, count)
                    }
                    KeyCode::Home => item = 0,
                    KeyCode::End => item = count.saturating_sub(1),
                    _ => {}
                }
                self.mode = Mode::PanePicker { pane, item, add };
            }
            Mode::NamespacePicker => match k.code {
                KeyCode::Esc => {}
                KeyCode::Enter => {
                    self.open_namespace_choice(self.picker_choice());
                }
                KeyCode::Tab | KeyCode::BackTab => {
                    self.move_namespace_picker(|index, count| {
                        cycle_index(index, k.code == KeyCode::BackTab, count)
                    });
                    self.mode = Mode::NamespacePicker;
                }
                _ => {
                    let delta = match k.code {
                        KeyCode::Up => -1,
                        KeyCode::Down => 1,
                        KeyCode::PageUp => -8,
                        KeyCode::PageDown => 8,
                        KeyCode::Home => i32::MIN,
                        KeyCode::End => i32::MAX,
                        _ => 0,
                    };
                    self.step_namespace_picker(delta);
                    self.mode = Mode::NamespacePicker;
                }
            },
            Mode::Shortcuts { scroll } => {
                let delta = match k.code {
                    KeyCode::Esc | KeyCode::Char('?') => return false,
                    KeyCode::Up => -1,
                    KeyCode::Down => 1,
                    KeyCode::PageUp => -i32::from(self.hit.shortcuts_page),
                    KeyCode::PageDown => i32::from(self.hit.shortcuts_page),
                    KeyCode::Home => i32::MIN,
                    KeyCode::End => i32::MAX,
                    _ => 0,
                };
                self.mode = Mode::Shortcuts {
                    scroll: self.scroll_shortcuts(scroll, delta),
                };
            }
            Mode::Guides => match k.code {
                KeyCode::Esc | KeyCode::F(1) => {}
                KeyCode::Char('p') => self.workspace.focused = self.workspace.show_guides(),
                KeyCode::Tab | KeyCode::BackTab => {
                    self.guides.cycle_topic(k.code == KeyCode::BackTab);
                    self.mode = Mode::Guides;
                }
                _ => {
                    self.guides.key(k.code, &self.hit.guides);
                    self.mode = Mode::Guides;
                }
            },
            Mode::Actions(mut wizard) => {
                let next = wizard.key(
                    k,
                    &self.hit.wizard,
                    self.scope(),
                    &self.snapshot.scopes,
                    self.link_name(),
                );
                self.advance_wizard(wizard, next);
            }
            Mode::Command(mut s) => {
                match k.code {
                    KeyCode::Tab | KeyCode::BackTab => {
                        let choices = self.command_candidates(&s);
                        self.completion.apply_at(
                            &mut s,
                            self.command_choice.take(),
                            k.code == KeyCode::BackTab,
                            |_| choices,
                        );
                    }
                    KeyCode::Up | KeyCode::Down => {
                        let count = self.command_candidates(&s).len();
                        if count > 0 {
                            self.command_choice = Some(
                                self.command_choice
                                    .or_else(|| self.completion.selected(&s))
                                    .map_or(
                                        if k.code == KeyCode::Up { count - 1 } else { 0 },
                                        |index| {
                                            step(
                                                index,
                                                if k.code == KeyCode::Up { -1 } else { 1 },
                                                count,
                                            )
                                        },
                                    ),
                            );
                        }
                    }
                    KeyCode::Esc => return false,
                    KeyCode::Backspace => {
                        s.pop();
                        self.command_choice = None;
                    }
                    KeyCode::Char('u') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                        s.clear();
                        self.command_choice = None;
                    }
                    KeyCode::Char(c) if !k.modifiers.contains(KeyModifiers::CONTROL) => {
                        s.push(c);
                        self.command_choice = None;
                    }
                    KeyCode::Enter if k.kind == KeyEventKind::Press => {
                        self.run_native(s);
                        return false;
                    }
                    _ => {}
                }
                self.mode = Mode::Command(s);
            }
        }
        false
    }
    fn select_root_section(&mut self, node: Node) {
        self.collapsed.remove(&Node::Namespace);
        self.rebuild_explorer();
        self.select_node(node);
        self.focus_browser();
        self.workspace.show_inspector();
    }

    fn open_output(&mut self) {
        self.workspace.focused = self.workspace.show_output();
    }

    fn advance_wizard(&mut self, wizard: Wizard, next: Next) {
        match next {
            Next::Stay => self.mode = Mode::Actions(wizard),
            Next::Close => {}
            Next::Output => self.open_output(),
            Next::Run(args) => {
                if !self.execute(args) {
                    self.mode = Mode::Actions(wizard);
                }
            }
            Next::CreateHost(args) => {
                if !self.execute_job(args, true) {
                    self.mode = Mode::Actions(wizard);
                }
            }
            Next::GroupEdit { name, create } => {
                let result = if create
                    && self
                        .snapshot
                        .scopes
                        .iter()
                        .any(|scope| !scope.current && scope.name == name)
                {
                    Err("A network namespace already uses that name".into())
                } else {
                    self.folders.edit(&name, create)
                };
                self.mode = match result {
                    Ok(()) => {
                        if create {
                            self.select_node(Node::NamespaceGroup(name.clone()));
                            self.canvas_focus = CanvasFocus::Group(name.clone());
                        }
                        self.toast(format!(
                            "{} namespace group {name}",
                            if create { "Created" } else { "Removed" }
                        ));
                        self.rebuild_explorer();
                        self.reset_canvas();
                        Mode::Normal
                    }
                    Err(error) => {
                        self.toast(error);
                        Mode::Actions(wizard)
                    }
                };
            }
        }
    }

    fn run_native(&mut self, text: String) {
        match system::command(self.command_scope(), &text) {
            Ok(args) => {
                if self.execute(args) {
                    return;
                }
            }
            Err(error) => self.toast(error),
        }
        self.mode = Mode::Command(text);
    }

    fn open_command(&mut self) {
        self.command_choice = None;
        self.completion.reset();
        self.mode = Mode::Command(String::new());
    }

    fn command_candidates(&self, text: &str) -> Vec<completion::Candidate> {
        self.completion
            .active(text)
            .map(<[_]>::to_vec)
            .unwrap_or_else(|| {
                let focus = self.pane_scope(self.workspace.focused_view());
                let scoped: Vec<_> = self
                    .snapshot
                    .scopes
                    .iter()
                    .filter(|scope| focus.contains(scope))
                    .collect();
                completion::native(text, self.command_scope(), &scoped)
            })
    }

    fn command_scope(&self) -> &Scope {
        &self.snapshot.scopes[self.pane_namespace(self.workspace.focused_view())]
    }

    fn recording_scope(&self) -> CanvasFocus {
        self.pane_scope(View::Traffic).clone()
    }

    fn refresh_recording_view(&mut self, force: bool) {
        let scope = self.recording_scope();
        let component = self.traffic_component();
        if !self.demo && (force || !self.recording.view_matches(&scope, component.as_ref())) {
            let filter = self.recording_browser.recording_filter();
            self.recording
                .open_view(scope, component, filter, &self.snapshot);
        }
    }

    fn traffic_component(&self) -> Option<recording::Component> {
        use recording::Component;
        if self.canvas_deselected || !self.traffic_selection || !self.traffic_follow_selection {
            return None;
        }
        let scope_filter = self.pane_scope(View::Traffic);
        let contains = |name: &str| {
            self.snapshot
                .scopes
                .iter()
                .any(|scope| scope.name == name && scope_filter.contains(scope))
        };
        let endpoint = |namespace: &str, interface: &str| packet::Endpoint {
            namespace: namespace.into(),
            interface: interface.into(),
        };
        let namespace = |scope: &Scope| {
            if scope.host {
                Component::Host(scope.name.clone())
            } else {
                Component::Namespace {
                    name: scope.name.clone(),
                    process: scope.current,
                }
            }
        };
        match &self.selected {
            Node::Link(name) if scope_filter.contains(self.scope()) => {
                let mut ends = vec![endpoint(&self.scope().name, name)];
                for edge in &self.snapshot.edges {
                    if matches!(edge.kind.as_str(), "bridge" | "master")
                        && edge.b_scope == self.scope().name
                        && edge.b == *name
                        && contains(&edge.a_scope)
                    {
                        ends.push(endpoint(&edge.a_scope, &edge.a));
                    }
                }
                Some(Component::Interfaces(ends))
            }
            Node::Connection(edge) if contains(&edge.a_scope) || contains(&edge.b_scope) => {
                Some(Component::Interfaces(vec![
                    endpoint(&edge.a_scope, &edge.a),
                    endpoint(&edge.b_scope, &edge.b),
                ]))
            }
            Node::Route(index) if scope_filter.contains(self.scope()) => {
                let ends: Vec<_> = self
                    .scope()
                    .routes
                    .get(*index)
                    .into_iter()
                    .flat_map(routing::devices)
                    .map(|dev| endpoint(&self.scope().name, dev))
                    .collect();
                (!ends.is_empty()).then_some(Component::Interfaces(ends))
            }
            Node::Namespace if scope_filter.contains(self.scope()) => Some(namespace(self.scope())),
            Node::OtherNamespace(name) => self
                .snapshot
                .scopes
                .iter()
                .find(|scope| scope.name == *name && scope_filter.contains(scope))
                .map(namespace),
            Node::NamespaceGroup(name)
                if self.snapshot.scopes.iter().any(|scope| {
                    scope_filter.contains(scope)
                        && !scope.current
                        && namespaces::is_child(&scope.name, name)
                }) =>
            {
                Some(Component::Group(name.clone()))
            }
            _ => None,
        }
    }

    fn show_traffic(&mut self, manual: bool) {
        self.workspace.show_traffic();
        self.traffic_manual = manual;
        if !manual {
            self.refresh_recording_view(false);
        }
    }

    fn traffic_browser(&self) -> &packet_ui::Browser {
        if self.traffic_manual {
            &self.packet_browser
        } else {
            &self.recording_browser
        }
    }

    fn traffic_key(&mut self, key: event::KeyEvent) {
        let request = if self.traffic_manual {
            self.packet_browser.key(
                key,
                &self.packets,
                None,
                &self.snapshot.scopes,
                &self.hit.packets,
            )
        } else {
            let recording = &self.recording;
            self.recording_browser.key(
                key,
                &recording.recent,
                Some(recording),
                &self.snapshot.scopes,
                &self.hit.packets,
            )
        };
        match request {
            packet_ui::Request::Stay => {}
            packet_ui::Request::Close => self.workspace.focus_next(true),
            packet_ui::Request::RefreshRecording => self.refresh_recording_view(true),
            packet_ui::Request::Toggle if self.traffic_manual => self.toggle_packet_capture(),
            packet_ui::Request::Toggle if self.demo => {
                self.recording_browser.message =
                    "Packet recording is unavailable in demo mode".into();
            }
            packet_ui::Request::Toggle if self.recording.enabled() => {
                self.recording.pause(&self.snapshot)
            }
            packet_ui::Request::Toggle => self.recording.enable(),
        }
    }

    fn open_traffic_export(&mut self) {
        if self.export_result.is_some() {
            self.toast("An export is already writing");
            return;
        }
        self.completion.reset();
        self.mode = Mode::TrafficExport {
            path: export::TRAFFIC_OPTIONS[0].2.into(),
            choice: 0,
        };
    }

    fn start_traffic_export(&mut self, path: &str, choice: usize) {
        use std::path::Path;
        let result = match choice {
            0 if self.traffic_manual => self
                .packet_browser
                .save_capture(Path::new(path), &self.packets),
            0 => {
                self.refresh_recording_view(false);
                match self.recording_browser.prepare_export(&self.recording) {
                    Ok(job) => return self.background_export(path, move |path| job.save(path)),
                    Err(error) => Err(error),
                }
            }
            1 => match self.recording.export_source() {
                Ok(source) => {
                    return self.background_export(path, move |path| {
                        export::write_new(path, |out| source.archive(out))
                    })
                }
                Err(error) => Err(error),
            },
            _ => {
                let data = export::document(self, (choice - 2) as u8);
                self.report_export(path, export::save(Path::new(path), &data));
                return;
            }
        };
        self.report_export(path, result);
    }

    fn background_export(
        &mut self,
        path: &str,
        job: impl FnOnce(&std::path::Path) -> io::Result<()> + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let path = path.to_owned();
        thread::spawn(move || {
            let result = job(std::path::Path::new(&path));
            let _ = tx.send((path, result));
        });
        self.export_result = Some(rx);
        self.toast("Writing export…");
    }

    fn report_export(&mut self, path: &str, result: io::Result<()>) {
        match result {
            Ok(()) => self.toast(format!("Exported to {path}")),
            Err(error) => self.toast(format!("Export failed: {error}")),
        }
    }

    fn scope_choices(&self) -> Vec<(Option<CanvasFocus>, String)> {
        let mut choices = vec![
            (None, "Follow shared scope".into()),
            (
                Some(CanvasFocus::Overview),
                if self.snapshot.scopes.iter().any(|scope| scope.host) {
                    "All namespaces & hosts".into()
                } else {
                    "All namespaces".into()
                },
            ),
        ];
        for group in namespaces::hierarchy(&self.snapshot.scopes, &self.folders.names) {
            group.visit(0, &mut |entry, depth| {
                let scope = if let Some(index) = entry.scope {
                    self.namespace_focus(index)
                } else {
                    CanvasFocus::Group(entry.name.clone())
                };
                let host = matches!(scope, CanvasFocus::Host(_));
                choices.push((
                    Some(scope),
                    format!(
                        "{}{}{}{}",
                        "  ".repeat(depth),
                        if entry.children.is_empty() {
                            ""
                        } else {
                            "▾ "
                        },
                        entry.label,
                        if host { "  (host)" } else { "" }
                    ),
                ));
            });
        }
        choices
    }

    fn focus_traffic(&mut self) {
        if let Some(index) = self
            .workspace
            .views
            .iter()
            .position(|view| *view == View::Traffic)
        {
            self.workspace.focused = index;
        }
    }

    fn toggle_traffic_selection(&mut self) {
        self.traffic_follow_selection = !self.traffic_follow_selection;
        self.refresh_recording_view(false);
    }

    fn open_pane_scope(&mut self, view: View) {
        if let Some(pane) = self.workspace.views.iter().position(|pane| *pane == view) {
            self.workspace.focused = pane;
        }
        let cursor = self
            .scope_choices()
            .iter()
            .position(|(scope, _)| scope.as_ref() == Some(self.pane_scope(view)))
            .unwrap_or(0);
        self.mode = Mode::PaneScope {
            view,
            cursor,
            local: self.pane_override(view).is_some(),
        };
    }

    fn select_layout_option(&mut self, index: usize) {
        if let Some(preset) = Preset::ALL.get(index) {
            self.workspace.apply_preset(*preset);
        } else if index == Preset::ALL.len() {
            self.workspace.zoomed = !self.workspace.zoomed;
        }
    }

    fn select_pane_scope(&mut self, view: View, index: usize, local: bool) {
        let Some((focus, _)) = self.scope_choices().into_iter().nth(index) else {
            return;
        };
        let override_scope = match view {
            View::Topology => &mut self.topology_override,
            View::Traffic => &mut self.traffic_scope,
            View::Explorer => &mut self.explorer_override,
            View::Inspector => &mut self.inspector_override,
            View::Output | View::Guides => return,
        };
        if local || focus.is_none() {
            *override_scope = focus;
            self.reset_canvas();
        } else {
            *override_scope = None;
            self.set_shared_scope(focus);
        }
        if view == View::Traffic {
            self.traffic_manual = false;
        }
        self.refresh_recording_view(false);
    }

    fn selected_packet_source(&self) -> Option<packet::Source> {
        if self.canvas_deselected {
            return None;
        }
        let (scope, interface) = match &self.selected {
            Node::Link(name) => (self.scope(), name),
            Node::Connection(edge) => (
                self.snapshot
                    .scopes
                    .iter()
                    .find(|scope| scope.name == edge.a_scope)?,
                &edge.a,
            ),
            _ => return None,
        };
        if !scope.available {
            return None;
        }
        let link = scope.links.iter().find(|link| link.name == *interface)?;
        let peer = self
            .snapshot
            .edges
            .iter()
            .filter(|edge| edge.kind == "veth")
            .find_map(|edge| {
                let (namespace, interface) = if edge.a_scope == scope.name && edge.a == *interface {
                    (&edge.b_scope, &edge.b)
                } else if edge.b_scope == scope.name && edge.b == *interface {
                    (&edge.a_scope, &edge.a)
                } else {
                    return None;
                };
                Some(packet::Endpoint {
                    namespace: namespace.clone(),
                    interface: interface.clone(),
                })
            });
        Some(packet::Source::new(scope, link, peer))
    }

    fn toggle_packet_capture(&mut self) {
        self.packet_browser.message.clear();
        if self.packets.active().is_some() {
            self.packets.stop();
        } else if self.demo {
            self.packet_browser.message = "Packet capture is unavailable in demo mode".into();
        } else if let Some(source) = self.selected_packet_source() {
            if let Err(error) = self.packets.start(source) {
                self.packet_browser.message = format!("Could not start capture: {error}");
            }
        } else {
            self.packet_browser.message =
                "Select an interface or connection on the canvas first".into();
        }
    }

    fn paste(&mut self, text: &str) {
        let input = match &mut self.mode {
            Mode::Command(command) => command,
            Mode::TrafficExport { path, .. } => path,
            Mode::Normal if self.workspace.focused_view() == View::Traffic => {
                let browser = if self.traffic_manual {
                    &mut self.packet_browser
                } else {
                    &mut self.recording_browser
                };
                let Some(input) = browser.input() else { return };
                input
            }
            Mode::Actions(wizard) => {
                let Some(input) = wizard.text_input() else {
                    return;
                };
                input
            }
            _ => return,
        };
        input.extend(text.chars().filter_map(|character| {
            if character.is_control() {
                character.is_whitespace().then_some(' ')
            } else {
                Some(character)
            }
        }));
    }
    fn save_theme(&mut self) {
        if !self.demo && !cfg!(test) {
            if let Err(error) = self.palette.save() {
                self.status = format!("Could not save theme: {error}");
            }
        }
    }
    fn mouse(&mut self, m: event::MouseEvent) {
        let down = m.kind == MouseEventKind::Down(MouseButton::Left);
        let wheel = match m.kind {
            MouseEventKind::ScrollUp => -1,
            MouseEventKind::ScrollDown => 1,
            _ => 0,
        };
        let point = Position::new(m.column, m.row);
        if let Some(drag) = &mut self.pane_move {
            match m.kind {
                MouseEventKind::Drag(MouseButton::Left) => {
                    if point != drag.start || drag.pointer.is_some() {
                        drag.pointer = Some((point, m.modifiers.contains(KeyModifiers::SHIFT)));
                    }
                    return;
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    let pane = drag.source;
                    let click = drag.pointer.is_none() && point == drag.start;
                    self.pane_move = None;
                    if click {
                        self.open_pane_picker(pane);
                    } else if let Some((target, dock)) =
                        self.pane_drop(pane, point, m.modifiers.contains(KeyModifiers::SHIFT))
                    {
                        self.move_pane(pane, target, dock);
                    }
                    return;
                }
                MouseEventKind::Down(_) => self.pane_move = None,
                _ => {}
            }
        }
        if self.drag_canvas(point, m.kind) {
            return;
        }
        if let Some(divider) = self.workspace.dragging {
            if matches!(
                m.kind,
                MouseEventKind::Up(MouseButton::Left) | MouseEventKind::Drag(MouseButton::Left)
            ) {
                if let Some(original) = &self.resize_origin {
                    self.workspace = original.clone();
                }
                self.workspace.resize_at(self.hit.workspace, divider, point);
                if m.kind == MouseEventKind::Up(MouseButton::Left) {
                    self.workspace.dragging = None;
                    self.resize_origin = None;
                } else {
                    self.workspace.dragging = Some(divider);
                }
                return;
            }
        }
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        if let Some(verb) = self
            .hit
            .operation_at(point)
            .filter(|_| down && matches!(&mode, Mode::Normal | Mode::Actions(_)))
        {
            self.mode = match mode {
                Mode::Actions(wizard) if wizard.verb() == verb => Mode::Actions(wizard),
                _ => Mode::Actions(self.wizard(verb)),
            };
            return;
        }
        match mode {
            Mode::Normal => {
                if down && self.hit.layout.contains(point) {
                    self.mode = Mode::LayoutPicker { cursor: 0 };
                } else if down && self.hit.config.contains(point) {
                    self.mode = Mode::Theme {
                        role: 0,
                        channel: 0,
                    };
                } else if down && self.hit.namespace.contains(point) {
                    self.open_picker();
                } else if let Some(view) = View::ALL
                    .into_iter()
                    .find(|view| down && self.hit.pane_scopes[*view as usize].contains(point))
                {
                    self.open_pane_scope(view);
                } else if down && self.hit.shortcuts.contains(point) {
                    self.mode = Mode::Shortcuts { scroll: 0 };
                } else if down && self.hit.guides_button.contains(point) {
                    self.mode = Mode::Guides;
                } else if down && self.hit.command.contains(point) {
                    self.open_command();
                } else if let Some(pane) = self
                    .hit
                    .pane_close
                    .iter()
                    .position(|bounds| down && bounds.contains(point))
                {
                    self.workspace.close(pane);
                } else if let Some(pane) = self
                    .hit
                    .pane_add
                    .iter()
                    .position(|bounds| down && bounds.contains(point))
                {
                    self.open_add_pane(pane);
                } else if down && self.hit.traffic_source.contains(point) {
                    self.show_traffic(!self.traffic_manual);
                } else if down && self.hit.traffic_filter.contains(point) {
                    self.focus_traffic();
                    self.traffic_key(event::KeyEvent::new(KeyCode::Char('/'), KeyModifiers::NONE));
                } else if down && self.hit.traffic_export.contains(point) {
                    self.focus_traffic();
                    self.open_traffic_export();
                } else if down && self.hit.traffic_selection.contains(point) {
                    self.focus_traffic();
                    self.toggle_traffic_selection();
                } else if let Some(divider) = self
                    .hit
                    .dividers
                    .iter()
                    .position(|bounds| down && bounds.contains(point))
                {
                    self.resize_origin = Some(self.workspace.clone());
                    self.workspace.dragging = Some(divider);
                } else if let Some(pane) = self
                    .hit
                    .pane_titles
                    .iter()
                    .position(|area| down && area.contains(point))
                {
                    self.pane_move = Some(PaneDrag {
                        source: pane,
                        start: point,
                        pointer: None,
                    });
                } else if let Some(pane) = self
                    .hit
                    .pane_bodies
                    .iter()
                    .position(|area| area.contains(point))
                {
                    self.mouse_pane(pane, point, m, down, wheel);
                }
            }
            Mode::LayoutPicker { cursor } => {
                if down && self.hit.popup_rows.contains(point) {
                    self.select_layout_option(
                        self.hit.layout_first + usize::from(point.y - self.hit.popup_rows.y),
                    );
                } else if !down {
                    self.mode = Mode::LayoutPicker {
                        cursor: step(cursor, wheel, Preset::ALL.len() + 1),
                    };
                }
            }
            Mode::MovePane { target, dock } => {
                let source = self.workspace.focused;
                if !down
                    || !self
                        .pane_drop(source, point, true)
                        .is_some_and(|(pane, _)| self.move_pane(source, pane, dock))
                {
                    self.mode = Mode::MovePane { target, dock };
                }
            }
            Mode::PaneScope {
                view,
                cursor,
                mut local,
            } => {
                if down && self.hit.scope_mode.contains(point) {
                    local = !local;
                    self.mode = Mode::PaneScope {
                        view,
                        cursor,
                        local,
                    };
                    return;
                }
                if down && self.hit.popup_rows.contains(point) {
                    self.select_pane_scope(
                        view,
                        self.hit.traffic_first + usize::from(point.y - self.hit.popup_rows.y),
                        local || m.modifiers.contains(KeyModifiers::SHIFT),
                    );
                } else if !down {
                    self.mode = Mode::PaneScope {
                        view,
                        local,
                        cursor: step(cursor, wheel, self.scope_choices().len()),
                    };
                }
            }
            Mode::Theme { mut role, channel } => {
                if down {
                    if let Some(index) = self
                        .hit
                        .theme_roles
                        .iter()
                        .position(|rect| rect.contains(point))
                    {
                        role = index;
                    }
                    if let Some(index) = self
                        .hit
                        .theme_swatches
                        .iter()
                        .position(|rect| rect.contains(point))
                    {
                        self.palette.colors[role] = theme::SWATCHES[index];
                        self.save_theme();
                    }
                    if let Some(index) = self
                        .hit
                        .theme_presets
                        .iter()
                        .position(|rect| rect.contains(point))
                    {
                        self.palette = theme::Palette::preset(index);
                        self.save_theme();
                    }
                }
                self.mode = Mode::Theme { role, channel };
            }
            Mode::PanePicker { pane, item, add } => {
                if down && self.hit.popup_rows.contains(point) {
                    let index = usize::from(m.row - self.hit.popup_rows.y);
                    self.choose_pane(pane, index, add);
                } else if let Some(other) = self
                    .hit
                    .pane_titles
                    .iter()
                    .position(|area| down && area.contains(point))
                {
                    if other != pane {
                        self.open_pane_picker(other);
                    }
                } else if !down {
                    let count = self.pane_choices(add).len();
                    self.mode = Mode::PanePicker {
                        pane,
                        item: step(item, wheel, count),
                        add,
                    };
                }
            }
            Mode::NamespacePicker => {
                if down && self.hit.popup_rows.contains(point) {
                    let row = usize::from(m.row - self.hit.popup_rows.y);
                    if let Some(choice) = self.hit.namespace_choices.get(row).cloned() {
                        self.open_namespace_choice(choice);
                    } else {
                        self.mode = Mode::NamespacePicker;
                    }
                } else if !down {
                    self.step_namespace_picker(wheel);
                    self.mode = Mode::NamespacePicker;
                }
            }
            Mode::Shortcuts { scroll } => {
                if !down || self.hit.popup_rows.contains(point) {
                    self.mode = Mode::Shortcuts {
                        scroll: self.scroll_shortcuts(scroll, wheel),
                    };
                }
            }
            Mode::Guides => {
                if down && self.hit.guides.open_pane.contains(point) {
                    self.workspace.focused = self.workspace.show_guides();
                } else if !down || !self.hit.guides.close.contains(point) {
                    self.guides.mouse(point, down, wheel, &self.hit.guides);
                    self.mode = Mode::Guides;
                }
            }
            Mode::Actions(mut wizard) => {
                let next = wizard.mouse(
                    (point, down, wheel),
                    &self.hit.wizard,
                    self.scope(),
                    &self.snapshot.scopes,
                    self.link_name(),
                );
                self.advance_wizard(wizard, next);
            }
            Mode::TrafficExport { path, choice } => {
                if let Some((_, option)) = self
                    .hit
                    .export_choices
                    .iter()
                    .find(|(bounds, _)| down && bounds.contains(point))
                {
                    self.mode = Mode::TrafficExport {
                        path: export::TRAFFIC_OPTIONS[*option].2.into(),
                        choice: *option,
                    };
                } else if down && self.hit.export_run.contains(point) {
                    self.start_traffic_export(&path, choice);
                } else if !down || !self.hit.export_cancel.contains(point) {
                    self.mode = Mode::TrafficExport { path, choice };
                }
            }
            Mode::Command(text) => {
                if down && self.hit.command_run.contains(point) {
                    self.run_native(text);
                } else if let Some((_, value)) = self
                    .hit
                    .command_choices
                    .iter()
                    .find(|(row, _)| down && row.contains(point))
                {
                    self.mode = Mode::Command(value.clone());
                    self.command_choice = None;
                    self.completion.reset();
                } else if !down || !self.hit.command_cancel.contains(point) {
                    self.mode = Mode::Command(text);
                }
            }
        }
    }

    fn drag_canvas(&mut self, point: Position, kind: MouseEventKind) -> bool {
        let (button, released) = match kind {
            MouseEventKind::Drag(button) => (button, false),
            MouseEventKind::Up(button) => (button, true),
            MouseEventKind::Down(_) => {
                self.canvas_drag = None;
                return false;
            }
            _ => return false,
        };
        let Some(drag) = self
            .canvas_drag
            .as_mut()
            .filter(|drag| drag.button == button)
        else {
            return false;
        };
        let dx = i32::from(drag.last.x) - i32::from(point.x);
        let dy = i32::from(drag.last.y) - i32::from(point.y);
        drag.moved |= dx != 0 || dy != 0;
        drag.last = point;
        let click = released && !drag.moved && button == MouseButton::Left;
        if released {
            self.canvas_drag = None;
        }
        if dx != 0 || dy != 0 {
            self.pan_canvas(dx, dy);
        } else if click {
            if let Some(target) = self
                .hit
                .diagram
                .at(point)
                .and_then(|index| self.diagram.target(index))
                .cloned()
            {
                self.select_diagram(target, false);
            } else {
                self.canvas_deselected = true;
                self.reveal_diagram = false;
            }
        }
        true
    }

    fn mouse_pane(
        &mut self,
        pane: usize,
        point: Position,
        m: event::MouseEvent,
        down: bool,
        wheel: i32,
    ) {
        let horizontal = match m.kind {
            MouseEventKind::ScrollLeft => -1,
            MouseEventKind::ScrollRight => 1,
            _ if m.modifiers.contains(KeyModifiers::SHIFT) => wheel,
            _ => 0,
        };
        let grab = down || m.kind == MouseEventKind::Down(MouseButton::Middle);
        if !grab && wheel == 0 && horizontal == 0 {
            return;
        }
        self.workspace.focused = pane;
        match self.workspace.focused_view() {
            View::Topology => {
                if grab {
                    if down && self.hit.canvas_focus.contains(point) {
                        self.toggle_canvas_focus();
                    } else if let Some(action) = self.hit.zoom_at(point).filter(|_| down) {
                        self.zoom_canvas(action, None);
                    } else if let MouseEventKind::Down(button) = m.kind {
                        if self.hit.canvas.contains(point) {
                            self.canvas_drag = Some(CanvasDrag {
                                button,
                                last: point,
                                moved: false,
                            });
                        }
                    }
                } else if self.hit.canvas.contains(point)
                    && wheel != 0
                    && m.modifiers.contains(KeyModifiers::CONTROL)
                {
                    let action = if wheel < 0 {
                        diagram::ZoomAction::In
                    } else {
                        diagram::ZoomAction::Out
                    };
                    self.zoom_canvas(action, Some(point));
                } else if self.hit.canvas.contains(point) {
                    let (dx, dy) = if horizontal == 0 {
                        (0, wheel * 3)
                    } else {
                        (horizontal * 4, 0)
                    };
                    self.pan_canvas(dx, dy);
                }
            }
            View::Explorer if down && self.hit.explorer.contains(point) => {
                let index = self.explorer_scroll + usize::from(point.y - self.hit.explorer.y);
                let namespace = self.pane_namespace(View::Explorer);
                if namespace != self.ns {
                    self.select_scope(namespace, None);
                }
                if let Some(row) = self.explorer.get(index) {
                    let toggle =
                        row.toggle_column == Some(usize::from(point.x - self.hit.explorer.x));
                    let follow = row.node == self.selected
                        && matches!(
                            row.node,
                            Node::Link(_) | Node::OtherNamespace(_) | Node::Route(_)
                        );
                    self.select_node(row.node.clone());
                    if toggle {
                        self.toggle_branch();
                    }
                    if follow {
                        self.follow();
                    }
                }
            }
            View::Guides => self.guides.mouse(point, down, wheel, &self.hit.guides),
            View::Traffic => {
                if down {
                    let browser = if self.traffic_manual {
                        &mut self.packet_browser
                    } else {
                        &mut self.recording_browser
                    };
                    browser.click(point, &self.hit.packets);
                } else if wheel != 0 {
                    let code = if wheel < 0 {
                        KeyCode::Up
                    } else {
                        KeyCode::Down
                    };
                    self.traffic_key(event::KeyEvent::new(code, KeyModifiers::NONE));
                }
            }
            View::Inspector if down => {
                if let Some((_, index)) = self
                    .hit
                    .inspector_routes
                    .iter()
                    .find(|(bounds, _)| bounds.contains(point))
                {
                    let index = *index;
                    let namespace = self.pane_namespace(View::Inspector);
                    if namespace != self.ns {
                        self.select_scope(namespace, None);
                    }
                    self.select_node(Node::Route(index));
                }
            }
            _ => self.move_selection(wheel),
        }
    }
}
fn offset(selected: usize, height: u16) -> usize {
    selected.saturating_sub(height.saturating_sub(3) as usize)
}
fn center(area: Rect, width: u16, height: u16) -> Rect {
    let w = area.width.saturating_sub(2).min(width);
    let h = area.height.saturating_sub(2).min(height);
    Rect::new(
        area.x + (area.width - w) / 2,
        area.y + (area.height - h) / 2,
        w,
        h,
    )
}
fn step(index: usize, delta: i32, length: usize) -> usize {
    index
        .saturating_add_signed(delta as isize)
        .min(length.saturating_sub(1))
}

fn cycle_index(index: usize, reverse: bool, length: usize) -> usize {
    if length == 0 {
        return 0;
    }
    (index + if reverse { length - 1 } else { 1 }) % length
}

fn default_collapsed() -> HashSet<Node> {
    [Node::Routes, Node::Rules].into()
}

fn main() -> io::Result<()> {
    let mut demo = false;
    let mut snapshot = false;
    let mut sudo = false;
    let mut no_recording = false;
    let mut initial_scope = None;
    let mut arguments = env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--help" | "-h" => {
                println!("netvirt [--sudo] [--namespace NAME] [--demo] [--snapshot] [--no-recording]\n  --sudo            authenticate with sudo before starting\n  --namespace NAME  select a named scope at startup\n  --demo            built-in read-only topology\n  --snapshot        print JSON inventory and exit\n  --no-recording      start with automatic packet logging paused\n  --version         print the installed version\n\nRoot privileges are required.");
                return Ok(());
            }
            "--version" | "-V" => {
                println!("netvirt {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "--demo" => demo = true,
            "--snapshot" => snapshot = true,
            "--sudo" => sudo = true,
            "--no-recording" | "--no-journal" => no_recording = true,
            "--namespace" => {
                initial_scope = Some(arguments.next().ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidInput, "--namespace requires a name")
                })?)
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Unknown option {argument}. See --help."),
                ))
            }
        }
    }
    if !privilege::is_root() {
        if !sudo {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "netvirt requires root privileges. Run with sudo or pass --sudo.",
            ));
        }
        let mut command = privilege::sudo()?;
        if demo {
            command.arg("--demo");
        }
        if snapshot {
            command.arg("--snapshot");
        }
        if no_recording {
            command.arg("--no-recording");
        }
        if let Some(name) = &initial_scope {
            command.args(["--namespace", name]);
        }
        return Err(command.exec());
    }
    if snapshot {
        let inventory = if demo {
            model::demo()
        } else {
            system::inventory()
        };
        println!("{}", serde_json::to_string_pretty(&inventory)?);
        return Ok(());
    }
    let initial = if demo {
        model::demo()
    } else {
        Snapshot {
            scopes: vec![Scope {
                name: "current".into(),
                current: true,
                ..Scope::default()
            }],
            ..Snapshot::default()
        }
    };
    let mut app = App::new(initial, demo, initial_scope, Worker::start());
    if !demo {
        match Workspace::load() {
            Ok(workspace) => app.workspace = workspace,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => app.toast(format!("Layout could not be loaded: {error}")),
        }
        app.watch = Some(NetworkWatch::new());
        if !no_recording {
            app.recording.enable();
        }
    }
    app.refresh(true);
    if !demo {
        app.folders = namespaces::Folders::persistent(state_dir().join("groups"));
        if let Err(error) = app.folders.refresh() {
            app.status = format!("Could not load namespace groups: {error}");
        }
        app.rebuild_explorer();
        app.rebuild_diagram();
    }
    let result = terminal_loop(&mut app);
    app.packets.stop();
    app.recording.pause(&app.snapshot);
    app.clear_packet_caches();
    if let Some(export) = app.export_result.take() {
        let _ = export.recv();
    }
    app.worker.finish();
    result
}

fn terminal_loop(app: &mut App) -> io::Result<()> {
    let _mode = TerminalMode::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    let mut saved = app.workspace.saved();
    loop {
        if !app.demo && app.resize_origin.is_none() {
            let layout = app.workspace.saved();
            if layout != saved {
                if let Err(error) = layout.save() {
                    app.toast(format!("Layout could not be saved: {error}"));
                }
                saved = layout;
            }
        }
        app.poll();
        terminal.draw(|frame| ui::ui(frame, app))?;
        if !event::poll(Duration::from_millis(100))? {
            continue;
        }
        match event::read()? {
            Event::Key(key) if app.key(key) => return Ok(()),
            Event::Mouse(mouse) => app.mouse(mouse),
            Event::Paste(text) => app.paste(&text),
            Event::Resize(_, _) => {
                app.cancel_pane_drag();
                app.canvas_drag = None;
            }
            _ => {}
        }
    }
}

struct TerminalMode;

impl TerminalMode {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mode = Self;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            event::EnableMouseCapture,
            event::EnableBracketedPaste
        )?;
        Ok(mode)
    }
}

impl Drop for TerminalMode {
    fn drop(&mut self) {
        let _ = execute!(
            io::stdout(),
            event::DisableBracketedPaste,
            event::DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
        let _ = disable_raw_mode();
    }
}

#[cfg(test)]
mod app_tests;
