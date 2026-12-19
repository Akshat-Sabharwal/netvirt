use super::*;
use ratatui::{backend::TestBackend, layout::Position, text::Line};
use serde_json::json;

struct Fixture {
    app: App,
    results: Sender<Done>,
    refreshes: Receiver<()>,
    commands: Receiver<CommandJob>,
}

impl Fixture {
    fn new() -> Self {
        let (refresh, refreshes) = mpsc::channel();
        let (jobs, commands) = mpsc::channel();
        let (results, receiver) = mpsc::channel();
        let worker = Worker {
            refresh,
            commands: jobs,
            results: receiver,
            threads: [thread::spawn(|| {}), thread::spawn(|| {})],
        };
        let mut app = App::new(model::demo(), false, None, worker);
        app.refresh_due = Instant::now() + Duration::from_secs(60);
        Self {
            app,
            results,
            refreshes,
            commands,
        }
    }

    fn deliver(&mut self, event: Done) {
        self.results.send(event).unwrap();
        self.app.poll();
    }

    fn key(&mut self, code: KeyCode) {
        assert!(!self.app.key(event::KeyEvent::new(code, KeyModifiers::NONE)));
    }

    fn type_text(&mut self, text: &str) {
        for character in text.chars() {
            self.key(KeyCode::Char(character));
        }
    }
}

fn scope(name: &str) -> Scope {
    Scope {
        name: name.into(),
        available: true,
        ..Scope::default()
    }
}

fn frame(app: &mut App, width: u16, height: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| ui::ui(frame, app)).unwrap();
    let buffer = terminal.backend().buffer();
    (0..height)
        .map(|y| (0..width).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

fn position(lines: &[String], label: &str) -> Position {
    lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            line.find(label).map(|offset| {
                Position::new(
                    (Line::raw(&line[..offset]).width() + Line::raw(label).width() / 2) as u16,
                    y as u16,
                )
            })
        })
        .unwrap_or_else(|| panic!("Missing {label:?} in:\n{}", lines.join("\n")))
}

fn click(app: &mut App, point: Position, button: MouseButton) {
    mouse(app, point, MouseEventKind::Down(button));
    mouse(app, point, MouseEventKind::Up(button));
}

fn mouse(app: &mut App, point: Position, kind: MouseEventKind) {
    mouse_with_modifiers(app, point, kind, KeyModifiers::NONE);
}

fn mouse_with_modifiers(
    app: &mut App,
    point: Position,
    kind: MouseEventKind,
    modifiers: KeyModifiers,
) {
    app.mouse(event::MouseEvent {
        kind,
        column: point.x,
        row: point.y,
        modifiers,
    });
}

#[test]
fn canvas_zoom_changes_spacing_keeps_click_targets_and_fits_the_full_demo() {
    let mut fixture = Fixture::new();
    frame(&mut fixture.app, 132, 36);
    for _ in 0..5 {
        fixture.key(KeyCode::Char('-'));
    }
    let compact = frame(&mut fixture.app, 132, 36);
    let first = position(&compact, "[◌ lo");
    let initial_spacing = position(&compact, "[● br-la").y - first.y;
    mouse_with_modifiers(
        &mut fixture.app,
        first,
        MouseEventKind::ScrollUp,
        KeyModifiers::CONTROL,
    );
    let zoomed = frame(&mut fixture.app, 132, 36);
    assert_eq!(fixture.app.diagram.zoom.percent(), 60);
    assert_eq!(position(&zoomed, "◌ lo").y, first.y);
    assert!(position(&zoomed, "● br-la").y - first.y > initial_spacing);
    click(&mut fixture.app, first, MouseButton::Left);
    assert_eq!(fixture.app.selected, Node::Link("lo".into()));

    click(
        &mut fixture.app,
        position(&zoomed, "[−]"),
        MouseButton::Left,
    );
    let compact = frame(&mut fixture.app, 132, 36);
    assert_eq!(fixture.app.diagram.zoom.percent(), 50);
    let zoom_row = position(&compact, "[Fit]").y;
    let zoom_in = position(&compact[usize::from(zoom_row)..], "[+]");
    click(
        &mut fixture.app,
        Position::new(zoom_in.x, zoom_row),
        MouseButton::Left,
    );
    assert_eq!(fixture.app.diagram.zoom.percent(), 60);
    for _ in 0..10 {
        fixture.key(KeyCode::Char('='));
    }
    assert_eq!(fixture.app.diagram.zoom.percent(), 100);

    let zoomed = frame(&mut fixture.app, 80, 24);
    click(
        &mut fixture.app,
        position(&zoomed, "[Fit]"),
        MouseButton::Left,
    );
    let fitted = frame(&mut fixture.app, 80, 24).join("\n");
    for label in ["╭ current", "╭ blue", "╔ ▣ orange"] {
        assert!(fitted.contains(label), "Missing {label:?}\n{fitted}");
    }
    let canvas = fixture.app.hit.canvas;
    for row in fitted
        .lines()
        .skip(usize::from(canvas.y))
        .take(usize::from(canvas.height))
    {
        let content: String = row
            .chars()
            .skip(usize::from(canvas.x))
            .take(usize::from(canvas.width))
            .collect();
        assert!(!content.contains(" routes") && !content.contains(" rules"));
    }
}

#[test]
fn scoped_canvas_keeps_namespace_names_after_hiding_interface_detail() {
    let mut fixture = Fixture::new();
    let mut snapshot = model::demo();
    snapshot.scopes[1].name = "lab.blue".into();
    snapshot.scopes.push(scope("lab"));
    fixture.deliver(Done::Snapshot(snapshot));
    fixture.app.pin_scope(3);
    fixture.app.reset_canvas();
    let canvas_text = |app: &mut App| {
        let screen = frame(app, 132, 36);
        let area = app.hit.canvas;
        screen
            .iter()
            .skip(usize::from(area.y))
            .take(usize::from(area.height))
            .map(|row| {
                row.chars()
                    .skip(usize::from(area.x))
                    .take(usize::from(area.width))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    };

    let full = canvas_text(&mut fixture.app);
    assert!(full.contains("[RT") && full.contains("[RP") && full.contains("eth-blue"));
    for _ in 0..2 {
        fixture.key(KeyCode::Char('-'));
    }
    let named = canvas_text(&mut fixture.app);
    assert!(named.contains("eth-blue") && !named.contains("[RT") && !named.contains("[RP"));
    for _ in 0..4 {
        fixture.key(KeyCode::Char('-'));
    }
    let ports = canvas_text(&mut fixture.app);
    assert!(ports.contains("╭ blue") && ports.contains("[●]") && !ports.contains("eth-blue"));
    for _ in 0..3 {
        fixture.key(KeyCode::Char('-'));
    }
    let outline = canvas_text(&mut fixture.app);
    assert_eq!(fixture.app.diagram.zoom.percent(), 10);
    assert!(outline.contains("╭ blue ") && !outline.contains("eth-blue") && !outline.contains('['));
    assert_eq!(fixture.app.canvas_scope_name(), Some("lab"));
}

#[test]
fn canvas_drag_moves_both_axes_without_inspecting_the_node_it_starts_on() {
    let mut fixture = Fixture::new();
    let normal = frame(&mut fixture.app, 132, 36);
    let start = position(&normal, "[● veth-host");
    let end = Position::new(start.x + 6, start.y + 3);
    mouse(
        &mut fixture.app,
        start,
        MouseEventKind::Down(MouseButton::Left),
    );
    mouse(
        &mut fixture.app,
        end,
        MouseEventKind::Drag(MouseButton::Left),
    );
    mouse(&mut fixture.app, end, MouseEventKind::Up(MouseButton::Left));
    let dragged = frame(&mut fixture.app, 132, 36);
    assert_eq!(position(&dragged, "[● veth-host"), end);
    assert_eq!(fixture.app.selected, Node::Namespace);
    click(&mut fixture.app, end, MouseButton::Left);
    assert_eq!(fixture.app.selected, Node::Link("veth-host".into()));

    let camera = fixture.app.camera;
    fixture.deliver(Done::Snapshot(model::demo()));
    frame(&mut fixture.app, 132, 36);
    assert_eq!(fixture.app.camera, camera);
    assert_eq!(fixture.app.diagram.zoom.percent(), 100);
    fixture.key(KeyCode::Left);
    assert_eq!(fixture.app.camera.unwrap().x, camera.unwrap().x - 3);
    fixture.key(KeyCode::Char('0'));
    frame(&mut fixture.app, 132, 36);
    assert_eq!(
        fixture.app.camera,
        Some(fixture.app.diagram.centered(fixture.app.hit.canvas))
    );
}

#[test]
fn dotted_handles_are_nested_and_virtual_groups_keep_the_current_kernel_scope() {
    let mut fixture = Fixture::new();
    let mut snapshot = model::demo();
    snapshot.scopes.truncate(1);
    snapshot.edges.clear();
    snapshot
        .scopes
        .extend([scope("lab"), scope("lab.fabric.wan"), scope("lab.blue")]);
    fixture.deliver(Done::Snapshot(snapshot));
    let canvas = frame(&mut fixture.app, 160, 45);
    let parent = position(&canvas, "╭ lab ");
    let folder = position(&canvas, "╭ fabric ");
    let child = position(&canvas, "╭ wan ");
    assert!(parent.y < folder.y && folder.y < child.y);
    // The helper returns label centers; compare the frame edges instead.
    assert!(parent.x - 3 < folder.x - 4 && folder.x - 4 < child.x - 3);
    click(&mut fixture.app, folder, MouseButton::Left);
    assert_eq!(
        fixture.app.selected,
        Node::NamespaceGroup("lab.fabric".into())
    );
    assert_eq!(fixture.app.scope().name, "current");
    assert!(frame(&mut fixture.app, 160, 45)
        .join("\n")
        .contains("lab.fabric.wan"));
    click(&mut fixture.app, child, MouseButton::Left);
    assert_eq!(fixture.app.scope().name, "lab.fabric.wan");

    fixture.key(KeyCode::Char('n'));
    let picker = frame(&mut fixture.app, 160, 45);
    assert!(picker.join("\n").contains("└─ ▾ fabric  group"));
    click(
        &mut fixture.app,
        position(&picker, "└─ ▾ fabric"),
        MouseButton::Left,
    );
    assert!(matches!(&fixture.app.canvas_focus, CanvasFocus::Group(name) if name == "lab.fabric"));
    assert_eq!(fixture.app.scope().name, "lab.fabric.wan");
    fixture.key(KeyCode::Char('n'));
    fixture.key(KeyCode::Down);
    fixture.key(KeyCode::Down);
    fixture.key(KeyCode::Enter);
    assert_eq!(fixture.app.scope().name, "lab.blue");
}

#[test]
fn topology_scope_picker_includes_descendant_stacks_and_pins_the_parent() {
    let mut fixture = Fixture::new();
    let mut snapshot = model::demo();
    snapshot.scopes[1].name = "lab.blue".into();
    for edge in &mut snapshot.edges {
        if edge.b_scope == "blue" {
            edge.b_scope = "lab.blue".into();
        }
    }
    let mut lab = scope("lab");
    lab.links.push(model::Link {
        name: "parent0".into(),
        ..model::Link::default()
    });
    snapshot.scopes.push(lab);
    snapshot.edges.push(model::Edge {
        a_scope: "lab".into(),
        a: "parent0".into(),
        b_scope: "lab.blue".into(),
        b: "eth-blue".into(),
        kind: "veth".into(),
    });
    fixture.deliver(Done::Snapshot(snapshot));
    let overview = frame(&mut fixture.app, 160, 45);
    click(
        &mut fixture.app,
        position(&overview, "Scope All ▾"),
        MouseButton::Left,
    );
    let choices = frame(&mut fixture.app, 160, 45);
    assert!(choices.join("\n").contains("Topology scope"));
    click(
        &mut fixture.app,
        position(&choices, "▾ lab"),
        MouseButton::Left,
    );
    let scoped = frame(&mut fixture.app, 160, 45);
    let screen = scoped.join("\n");
    for label in ["Scope lab ▾", "╭ blue", "eth-blue", "[IP2]"] {
        assert!(screen.contains(label), "Missing {label:?}\n{screen}");
    }
    assert!(
        !screen.contains("╭ current")
            && !screen.contains("╔ ▣ orange")
            && !screen.contains("veth-host")
            && !screen.contains("parent0")
            && !screen.contains("╭ lab")
    );
    click(
        &mut fixture.app,
        position(&scoped, "[IP2]"),
        MouseButton::Left,
    );
    assert_eq!(fixture.app.selected, Node::Addresses);
    assert_eq!(fixture.app.scope().name, "lab.blue");
    let scoped = frame(&mut fixture.app, 160, 45);
    assert!(scoped.join("\n").contains("10.42.0.2/24"));
    assert!(scoped.join("\n").contains("Scope lab ▾"));
    click(
        &mut fixture.app,
        position(&scoped, "Scope lab ▾"),
        MouseButton::Left,
    );
    let choices = frame(&mut fixture.app, 160, 45);
    click(
        &mut fixture.app,
        position(&choices, "All namespaces"),
        MouseButton::Left,
    );
    assert!(frame(&mut fixture.app, 160, 45)
        .join("\n")
        .contains("╔ ▣ orange"));
}

#[test]
fn blank_canvas_exposes_child_endpoints_and_the_chosen_namespace_runs_the_action() {
    let mut fixture = Fixture::new();
    let mut snapshot = model::demo();
    for index in [1, 2] {
        let child = &mut snapshot.scopes[index];
        child.name = format!("lab.{}", child.name);
        child.links[0].name = "veth0".into();
    }
    snapshot.scopes.push(scope("lab"));
    snapshot.edges.clear();
    fixture.deliver(Done::Snapshot(snapshot));
    fixture
        .app
        .open_namespace_choice(Some(namespaces::Choice::Namespace(3)));
    frame(&mut fixture.app, 160, 45);
    let canvas = fixture.app.hit.canvas;
    click(
        &mut fixture.app,
        Position::new(canvas.x + 1, canvas.y + 1),
        MouseButton::Left,
    );
    assert!(fixture.app.canvas_deselected);
    assert_eq!(fixture.app.canvas_scope_name(), Some("lab"));

    fixture.key(KeyCode::Char('a'));
    fixture.key(KeyCode::Enter);
    fixture.key(KeyCode::Enter);
    fixture.type_text("192.0.2.33/24");
    fixture.key(KeyCode::Down);
    let choices = frame(&mut fixture.app, 160, 45);
    assert!(choices.join("\n").contains("veth0 · lab.blue"));
    assert!(!choices.join("\n").contains("veth-host · current"));
    click(
        &mut fixture.app,
        position(&choices, "veth0 · lab.orange"),
        MouseButton::Left,
    );
    let preview = frame(&mut fixture.app, 160, 45).join("\n");
    assert!(preview.contains("ip -n lab.orange address add 192.0.2.33/24 dev veth0"));
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.commands.try_recv().unwrap().args,
        [
            "ip",
            "-n",
            "lab.orange",
            "address",
            "add",
            "192.0.2.33/24",
            "dev",
            "veth0"
        ]
    );
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(!fixture.app.workspace.views.contains(&View::Output));
}

#[test]
fn hotkeys_expose_focus_at_the_top_and_scroll_in_a_short_terminal() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('?'));
    let rows = frame(&mut fixture.app, 60, 19);
    let row = &rows[usize::from(position(&rows, "Focus namespace or group").y)];
    assert!(row.contains("│  f  "));
    assert!(fixture.app.hit.shortcuts_max_scroll > 0);
    fixture.key(KeyCode::PageDown);
    assert!(matches!(fixture.app.mode, Mode::Shortcuts { scroll } if scroll > 0));
    fixture.key(KeyCode::End);
    assert!(frame(&mut fixture.app, 60, 19)
        .join("\n")
        .contains("Close menu or exit"));
}

#[test]
fn namespace_group_creation_runs_locally_and_prefills_a_child_name() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('c'));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 132, 38);
    fixture.key(KeyCode::Down);
    fixture.key(KeyCode::Enter);
    fixture.type_text("lab.empty");
    let form = frame(&mut fixture.app, 132, 38).join("\n");
    assert!(form.contains("lab.empty▏"));
    assert!(!form.contains("$ ip netns add"));
    fixture.key(KeyCode::Enter);
    assert_eq!(fixture.app.scope().name, "current");
    assert!(fixture.app.folders.names.contains("lab.empty"));
    assert!(fixture.commands.try_recv().is_err());
    assert!(matches!(&fixture.app.canvas_focus, CanvasFocus::Group(name) if name == "lab.empty"));
    assert!(matches!(fixture.app.mode, Mode::Normal));
    fixture.key(KeyCode::Char('c'));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 132, 38);
    fixture.key(KeyCode::Enter);
    let prefixed = frame(&mut fixture.app, 132, 38).join("\n");
    assert!(prefixed.contains("lab.empty.▏"));
    fixture.key(KeyCode::Enter);
    assert!(fixture.commands.try_recv().is_err());
    fixture.type_text("router");
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.commands.try_recv().unwrap().args,
        ["ip", "netns", "add", "lab.empty.router"]
    );
}

#[test]
fn a_dragged_pane_docks_above_another_and_resizes_independently() {
    let mut fixture = Fixture::new();
    fixture.app.demo = true;
    fixture.key(KeyCode::F(7));
    frame(&mut fixture.app, 160, 43);
    let traffic = fixture.app.workspace.focused;
    assert_eq!(fixture.app.workspace.focused_view(), View::Traffic);
    let from = fixture.app.hit.pane_titles[traffic].as_position();
    let topology = fixture.app.hit.pane_frames[0];
    let to = Position::new(topology.x + topology.width / 2, topology.y + 1);
    mouse(
        &mut fixture.app,
        from,
        MouseEventKind::Down(MouseButton::Left),
    );
    mouse(
        &mut fixture.app,
        to,
        MouseEventKind::Drag(MouseButton::Left),
    );
    assert!(frame(&mut fixture.app, 160, 43)
        .join("\n")
        .contains("Dock above"));
    mouse(&mut fixture.app, to, MouseEventKind::Up(MouseButton::Left));
    frame(&mut fixture.app, 160, 43);
    let moved = fixture.app.hit.pane_frames[fixture.app.workspace.focused];
    let below = fixture.app.hit.pane_frames[0];
    let side = fixture.app.hit.pane_frames[1];
    assert_eq!(moved.x, below.x);
    assert_eq!(moved.width, below.width);
    assert!(moved.bottom() < below.y && moved.right() < side.x);
    let divider = fixture.app.hit.dividers[1];
    let boundary = fixture.app.hit.dividers[0];
    let grip = Position::new(divider.x + divider.width / 2, divider.y);
    let end = Position::new(grip.x, grip.y + 3);
    mouse(
        &mut fixture.app,
        grip,
        MouseEventKind::Down(MouseButton::Left),
    );
    mouse(
        &mut fixture.app,
        end,
        MouseEventKind::Drag(MouseButton::Left),
    );
    mouse(&mut fixture.app, end, MouseEventKind::Up(MouseButton::Left));
    frame(&mut fixture.app, 160, 43);
    assert_eq!(fixture.app.hit.dividers[0], boundary);
    assert_eq!(fixture.app.hit.dividers[1].y, end.y);
}

#[test]
fn pane_buttons_offer_a_view_picker_and_close_without_resizing() {
    let mut fixture = Fixture::new();
    let screen = frame(&mut fixture.app, 160, 40).join("\n");
    assert!(screen.contains("[+]  [×]"));
    let add = fixture.app.hit.pane_add[1];
    let close = fixture.app.hit.pane_close[1];
    assert!(add.width > 1 && close.width > 1);
    assert!(close.x - add.right() >= 2);
    let original = fixture.app.hit.pane_frames;
    click(&mut fixture.app, add.as_position(), MouseButton::Left);
    assert_eq!(fixture.app.workspace.views.len(), 2);
    let picker = frame(&mut fixture.app, 160, 40).join("\n");
    assert!(picker.contains("Add pane") && picker.contains("Network Explorer"));

    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 160, 40);
    assert_eq!(fixture.app.workspace.focused_view(), View::Explorer);
    assert_eq!(fixture.app.hit.pane_frames[0], original[0]);

    let close = fixture.app.hit.pane_close[2].as_position();
    click(&mut fixture.app, close, MouseButton::Left);
    frame(&mut fixture.app, 160, 40);
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Inspector]
    );
    assert_eq!(fixture.app.hit.pane_frames, original);
}

#[test]
fn dragging_between_titles_swaps_positions_in_each_preset() {
    for preset in [Preset::Columns, Preset::Rows, Preset::Grid] {
        let mut fixture = Fixture::new();
        fixture.app.demo = true;
        fixture.key(KeyCode::Char('P'));
        fixture.key(KeyCode::Enter);
        fixture.key(KeyCode::F(7));
        fixture.app.workspace.apply_preset(preset);
        frame(&mut fixture.app, 180, 58);
        let original = fixture.app.hit.pane_frames;
        let from = fixture.app.hit.pane_titles[0].as_position();
        let to = fixture.app.hit.pane_titles[3].as_position();
        mouse(
            &mut fixture.app,
            from,
            MouseEventKind::Down(MouseButton::Left),
        );
        mouse(
            &mut fixture.app,
            to,
            MouseEventKind::Drag(MouseButton::Left),
        );
        let preview = frame(&mut fixture.app, 180, 58).join("\n");
        assert!(preview.contains("Swap panes") && preview.contains("Traffic ▾"));
        assert_eq!(fixture.app.hit.pane_frames, original);
        mouse(&mut fixture.app, to, MouseEventKind::Up(MouseButton::Left));
        frame(&mut fixture.app, 180, 58);
        assert_eq!(fixture.app.workspace.views[0], View::Traffic);
        assert_eq!(fixture.app.workspace.views[3], View::Topology);
        assert_eq!(fixture.app.workspace.focused, 3);
        assert_eq!(fixture.app.hit.pane_frames, original);
    }
}

#[test]
fn shift_drag_swaps_at_a_docking_edge_and_escape_cancels() {
    let mut fixture = Fixture::new();
    frame(&mut fixture.app, 160, 40);
    let arrangement = fixture.app.workspace.saved();
    let from = fixture.app.hit.pane_titles[0].as_position();
    let pane = fixture.app.hit.pane_frames[1];
    let to = Position::new(pane.x + pane.width / 2, pane.y + 1);
    mouse(
        &mut fixture.app,
        from,
        MouseEventKind::Down(MouseButton::Left),
    );
    mouse(
        &mut fixture.app,
        to,
        MouseEventKind::Drag(MouseButton::Left),
    );
    assert!(frame(&mut fixture.app, 160, 40)
        .join("\n")
        .contains("Dock above"));
    fixture.key(KeyCode::Esc);
    mouse(&mut fixture.app, to, MouseEventKind::Up(MouseButton::Left));
    assert_eq!(fixture.app.workspace.saved(), arrangement);

    mouse(
        &mut fixture.app,
        from,
        MouseEventKind::Down(MouseButton::Left),
    );
    for kind in [
        MouseEventKind::Drag(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        mouse_with_modifiers(&mut fixture.app, to, kind, KeyModifiers::SHIFT);
    }
    assert_eq!(
        fixture.app.workspace.views,
        [View::Inspector, View::Topology]
    );
}

#[test]
fn narrow_and_maximized_views_can_drag_to_hidden_panes() {
    for (width, height, maximize) in [(34, 16, false), (160, 40, true)] {
        let mut fixture = Fixture::new();
        if maximize {
            fixture.key(KeyCode::Char('Z'));
        }
        frame(&mut fixture.app, width, height);
        assert!(fixture.app.hit.pane_frames[1].is_empty());
        let from = fixture.app.hit.pane_titles[0].as_position();
        let to = fixture.app.move_slots()[1].1.as_position();
        mouse(
            &mut fixture.app,
            from,
            MouseEventKind::Down(MouseButton::Left),
        );
        mouse(
            &mut fixture.app,
            to,
            MouseEventKind::Drag(MouseButton::Left),
        );
        let preview = frame(&mut fixture.app, width, height).join("\n");
        assert!(preview.contains("Swap panes") && preview.contains("▸ Inspector"));
        mouse(&mut fixture.app, to, MouseEventKind::Up(MouseButton::Left));
        assert_eq!(
            fixture.app.workspace.views,
            [View::Inspector, View::Topology]
        );
        assert_eq!(fixture.app.workspace.focused_view(), View::Topology);
        assert_eq!(fixture.app.workspace.zoomed, maximize);
    }
}

#[test]
fn keyboard_move_cycles_targets_and_can_dock_or_swap() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('P'));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 160, 45);
    assert_eq!(fixture.app.workspace.focused_view(), View::Explorer);
    let original = fixture.app.workspace.saved();
    fixture.key(KeyCode::Char('M'));
    fixture.key(KeyCode::BackTab);
    assert!(matches!(fixture.app.mode, Mode::MovePane { target: 0, .. }));
    fixture.key(KeyCode::Esc);
    assert_eq!(fixture.app.workspace.saved(), original);
    fixture.key(KeyCode::Char('M'));
    fixture.key(KeyCode::Tab);
    fixture.key(KeyCode::Up);
    assert!(frame(&mut fixture.app, 160, 45)
        .join("\n")
        .contains("Dock above"));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 160, 45);
    assert!(fixture.app.hit.pane_frames[2].bottom() < fixture.app.hit.pane_frames[0].y);
    fixture.key(KeyCode::Char('M'));
    fixture.key(KeyCode::Left);
    fixture.key(KeyCode::Char(' '));
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.app.workspace.views,
        [View::Explorer, View::Inspector, View::Topology]
    );
}

#[test]
fn pane_preset_and_maximize_keep_views_and_restore_the_split() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('P'));
    fixture.key(KeyCode::Enter);
    fixture.key(KeyCode::Char('L'));
    fixture.key(KeyCode::Down);
    fixture.key(KeyCode::Down);
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 160, 40);
    let frames = fixture.app.hit.pane_frames;
    assert!(frames[0].bottom() < frames[2].y && frames[2].bottom() < frames[1].y);
    let arrangement = fixture.app.workspace.saved();
    fixture.key(KeyCode::Char('Z'));
    let maximized = frame(&mut fixture.app, 160, 40).join("\n");
    assert!(maximized.contains("Pane maximized"));
    assert!(fixture.app.hit.pane_frames[0].is_empty());
    assert!(fixture.app.hit.pane_frames[1].is_empty());
    assert_eq!(fixture.app.hit.pane_frames[2], fixture.app.hit.workspace);
    fixture.key(KeyCode::Char('Z'));
    frame(&mut fixture.app, 160, 40);
    assert_eq!(fixture.app.workspace.saved(), arrangement);
    assert_eq!(fixture.app.hit.pane_frames, frames);
}

#[test]
fn traffic_scope_follows_topology_until_overridden_in_its_pane() {
    let mut fixture = Fixture::new();
    fixture.app.demo = true;
    fixture.app.pin_scope(1);
    fixture.key(KeyCode::F(7));
    let screen = frame(&mut fixture.app, 160, 43).join("\n");
    assert!(screen.contains("Traffic ▾") && screen.contains("Scope blue ▾"));
    assert_eq!(fixture.app.recording_scope(), fixture.app.canvas_focus);
    let tab = fixture.app.hit.pane_scopes[View::Traffic as usize];
    click(
        &mut fixture.app,
        Position::new(tab.x, tab.y),
        MouseButton::Left,
    );
    fixture.key(KeyCode::End);
    fixture.key(KeyCode::Char(' '));
    fixture.key(KeyCode::Enter);
    assert!(
        matches!(fixture.app.recording_scope(), CanvasFocus::Host(ref name) if name == "orange")
    );
    assert!(
        matches!(fixture.app.canvas_focus, CanvasFocus::Namespace { ref name, .. } if name == "blue")
    );
    fixture.key(KeyCode::Char('g'));
    fixture.key(KeyCode::Home);
    fixture.key(KeyCode::Enter);
    assert!(fixture.app.traffic_scope.is_none());
    assert_eq!(fixture.app.recording_scope(), fixture.app.canvas_focus);
    fixture.app.select_scope(1, Some("eth-blue".into()));
    assert_eq!(
        fixture.app.traffic_component().unwrap().label(),
        "blue/eth-blue"
    );
    assert!(frame(&mut fixture.app, 160, 43)
        .join("\n")
        .contains("blue/eth-blue"));
    let canvas = fixture.app.hit.canvas;
    click(
        &mut fixture.app,
        Position::new(canvas.x, canvas.y),
        MouseButton::Left,
    );
    assert!(fixture.app.traffic_component().is_none());
    assert_eq!(fixture.app.recording_scope(), fixture.app.canvas_focus);
}

#[test]
fn pane_scope_defaults_to_shared_and_preserves_explicit_overrides() {
    let mut fixture = Fixture::new();
    fixture.app.demo = true;
    fixture.key(KeyCode::F(7));
    fixture.key(KeyCode::Char('g'));
    fixture.key(KeyCode::End);
    fixture.key(KeyCode::Enter);
    for view in [
        View::Topology,
        View::Traffic,
        View::Explorer,
        View::Inspector,
    ] {
        assert_eq!(fixture.app.pane_scope(view).name(), "orange");
    }
    let blue = fixture
        .app
        .scope_choices()
        .iter()
        .position(|(scope, _)| scope.as_ref().is_some_and(|scope| scope.name() == "blue"))
        .unwrap();
    fixture.app.open_pane_scope(View::Inspector);
    fixture.app.select_pane_scope(View::Inspector, blue, true);
    assert_eq!(fixture.app.pane_scope(View::Inspector).name(), "blue");
    assert_eq!(fixture.app.pane_scope(View::Topology).name(), "orange");
    assert_eq!(fixture.app.pane_namespace(View::Inspector), 1);
    fixture.app.select_scope(1, Some("eth-blue".into()));
    assert!(fixture.app.traffic_component().is_none());
    fixture.app.select_pane_scope(View::Inspector, 0, false);
    assert_eq!(fixture.app.pane_scope(View::Inspector).name(), "orange");
}

#[test]
fn raw_command_completion_is_a_clickable_column_and_does_not_run() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char(':'));
    fixture.type_text("ip ");
    frame(&mut fixture.app, 110, 34);
    let entries = &fixture.app.hit.command_choices;
    assert!(
        entries.len() > 1
            && entries.windows(2).all(|entries| {
                entries[0].0.x == entries[1].0.x && entries[0].0.y + 1 == entries[1].0.y
            })
    );
    let (row, value) = entries[1].clone();
    click(&mut fixture.app, row.as_position(), MouseButton::Left);
    assert!(matches!(&fixture.app.mode, Mode::Command(input) if input == &value));
    assert!(fixture.commands.try_recv().is_err());
}

#[test]
fn shifted_tab_reverses_pane_focus_and_command_completions() {
    let mut fixture = Fixture::new();
    let original = fixture.app.workspace.focused;
    fixture.key(KeyCode::Tab);
    assert_ne!(fixture.app.workspace.focused, original);
    fixture
        .app
        .key(event::KeyEvent::new(KeyCode::Tab, KeyModifiers::SHIFT));
    assert_eq!(fixture.app.workspace.focused, original);

    fixture.key(KeyCode::Char(':'));
    fixture.type_text("ip route ");
    let choices = fixture.app.command_candidates("ip route ");
    for (key, expected) in [
        (KeyCode::BackTab, &choices.last().unwrap().value),
        (KeyCode::Tab, &choices[0].value),
        (KeyCode::Tab, &choices[1].value),
        (KeyCode::BackTab, &choices[0].value),
    ] {
        fixture.key(key);
        assert!(matches!(&fixture.app.mode, Mode::Command(text) if text == expected));
    }
    fixture.key(KeyCode::Down);
    assert_eq!(fixture.app.command_choice, Some(1));
    fixture.key(KeyCode::Tab);
    assert!(matches!(&fixture.app.mode, Mode::Command(text) if text == &choices[1].value));
    fixture.key(KeyCode::BackTab);
    assert!(matches!(&fixture.app.mode, Mode::Command(text) if text == &choices[0].value));
    assert!(fixture.commands.try_recv().is_err());
}

#[test]
fn third_pane_uses_the_missing_view_and_each_splitter_can_move_independently() {
    let mut fixture = Fixture::new();
    frame(&mut fixture.app, 160, 40);
    let edge = fixture.app.hit.pane_add[1];
    click(&mut fixture.app, edge.as_position(), MouseButton::Left);
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Inspector, View::Explorer]
    );
    frame(&mut fixture.app, 160, 40);
    let first = fixture.app.hit.dividers[0];
    let second = fixture.app.hit.dividers[1];
    let start = Position::new(second.x, second.y + 1);
    let end = Position::new(second.x - 4, second.y + 1);
    mouse(
        &mut fixture.app,
        start,
        MouseEventKind::Down(MouseButton::Left),
    );
    mouse(
        &mut fixture.app,
        end,
        MouseEventKind::Drag(MouseButton::Left),
    );
    mouse(&mut fixture.app, end, MouseEventKind::Up(MouseButton::Left));
    frame(&mut fixture.app, 160, 40);
    assert_eq!(fixture.app.hit.dividers[0], first);
    assert_eq!(fixture.app.hit.dividers[1].x, end.x);
    assert_eq!(fixture.app.workspace.focused_view(), View::Explorer);
    fixture.key(KeyCode::Char('X'));
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Inspector]
    );
    assert_eq!(fixture.app.workspace.focused_view(), View::Inspector);
}

#[test]
fn inspector_route_click_reveals_and_highlights_the_route_and_its_egress() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('P'));
    fixture.key(KeyCode::Enter);
    fixture.key(KeyCode::Char('2'));
    frame(&mut fixture.app, 172, 40);
    let area = fixture.app.hit.workspace;
    fixture
        .app
        .workspace
        .resize_at(area, 0, Position::new(area.right() - 32, area.y));
    let screen = frame(&mut fixture.app, 172, 40);
    let route = position(&screen, "↗ IPv4  10.42.0.0/24");
    let bounds = fixture.app.hit.inspector_routes[0].0;
    assert_eq!(bounds.y, route.y);
    assert!(bounds.height > 1);
    click(
        &mut fixture.app,
        Position::new(route.x, bounds.bottom() - 1),
        MouseButton::Left,
    );
    assert_eq!(fixture.app.selected, Node::Route(0));
    assert!(!fixture.app.collapsed.contains(&Node::Routes));
    let screen = frame(&mut fixture.app, 172, 40);
    let egress = position(&screen, "[● veth-host");
    let other = position(&screen, "[● br-lab");
    let explorer = fixture.app.hit.explorer;
    assert!(screen.join("\n").contains("Route 10.42.0.0/24"));
    let mut terminal = Terminal::new(TestBackend::new(172, 40)).unwrap();
    terminal
        .draw(|frame| ui::ui(frame, &mut fixture.app))
        .unwrap();
    let buffer = terminal.backend().buffer();
    let reversed = ratatui::style::Modifier::REVERSED;
    assert!(buffer[egress].modifier.contains(reversed));
    assert!(!buffer[other].modifier.contains(reversed));
    let row = fixture.app.explorer_index() - fixture.app.explorer_scroll;
    assert!(buffer[(explorer.x, explorer.y + row as u16)]
        .modifier
        .contains(reversed));
}

#[test]
fn topology_outside_channels_have_no_cross_markers_and_zoom_stops_at_ten_percent() {
    let mut fixture = Fixture::new();
    let screen = frame(&mut fixture.app, 132, 36).join("\n");
    assert!(
        screen.contains("╭┄◆"),
        "The bridge members should use the outside channel\n{screen}"
    );
    assert!(!screen.contains('╳'));
    for _ in 0..10 {
        fixture.key(KeyCode::Char('-'));
        frame(&mut fixture.app, 132, 36);
    }
    assert_eq!(fixture.app.diagram.zoom.percent(), 10);
    assert!(frame(&mut fixture.app, 132, 36).join("\n").contains("10%"));
}

#[test]
fn canvas_animates_a_counter_delta_on_its_veth_only() {
    let mut fixture = Fixture::new();
    let set_counts = |snapshot: &mut Snapshot, ns: usize, name: &str, tx, rx| {
        let link = snapshot.scopes[ns]
            .links
            .iter_mut()
            .find(|link| link.name == name)
            .unwrap();
        link.raw["stats64"] = json!({"tx": {"packets": tx}, "rx": {"packets": rx}});
    };
    let mut before = model::demo();
    set_counts(&mut before, 0, "veth-host", 2, 3);
    set_counts(&mut before, 1, "eth-blue", 3, 2);
    fixture.deliver(Done::Snapshot(before.clone()));
    let mut after = before;
    set_counts(&mut after, 0, "veth-host", 6, 3);
    set_counts(&mut after, 1, "eth-blue", 3, 6);
    fixture.deliver(Done::Snapshot(after));
    let screen = frame(&mut fixture.app, 132, 36);
    let dot = position(&screen, "•");
    let target = fixture
        .app
        .hit
        .diagram
        .at(dot)
        .and_then(|index| fixture.app.diagram.target(index))
        .unwrap();
    assert!(
        matches!(&target.node, Node::Connection(edge) if edge.kind == "veth" && edge.a == "veth-host")
    );
    assert_eq!(screen.join("\n").matches('•').count(), 1);
    fixture.app.select_node(Node::Link("veth-host".into()));
    let inspector = inspector::describe(&fixture.app);
    assert!(!inspector
        .lines
        .iter()
        .any(|line| line.to_string().contains("Packet activity")));
    let export = export::document(&fixture.app, 2);
    assert_eq!(export["selected"]["data"]["name"], "veth-host");
    assert_eq!(export["packet_transfers"][0]["a_to_b_packets"], 4);
}

#[test]
fn canvas_clicks_inspect_remote_interfaces_and_connections() {
    let mut fixture = Fixture::new();
    let workspace = frame(&mut fixture.app, 112, 31);
    let screen = workspace.join("\n");
    for token in [
        "Topology ▾",
        "╭ current",
        "╭ blue",
        "╔ ▣ orange",
        "─ veth",
        "┄ bridge",
        "◆──",
    ] {
        assert!(screen.contains(token), "Missing {token:?}\n{screen}");
    }
    click(
        &mut fixture.app,
        position(&workspace, "eth-blue"),
        MouseButton::Left,
    );
    assert_eq!(fixture.app.scope().name, "blue");
    assert_eq!(fixture.app.selected, Node::Link("eth-blue".into()));
    let inspected = frame(&mut fixture.app, 112, 31).join("\n");
    assert!(inspected.contains("10.42.0.2/24"));
    assert!(inspected.contains("current / veth-host"));

    let bridge = fixture
        .app
        .hit
        .canvas
        .positions()
        .find(|point| {
            let Some(target) = fixture
                .app
                .hit
                .diagram
                .at(*point)
                .and_then(|index| fixture.app.diagram.target(index))
            else {
                return false;
            };
            matches!(&target.node, Node::Connection(edge) if edge.kind == "bridge")
        })
        .unwrap();
    click(&mut fixture.app, bridge, MouseButton::Left);
    let inspected = frame(&mut fixture.app, 112, 31).join("\n");
    for detail in [
        "Bridge membership",
        "current / veth-lab",
        "current / br-lab",
    ] {
        assert!(inspected.contains(detail));
    }
    let selected = fixture.app.selected.clone();
    fixture.deliver(Done::Snapshot(model::demo()));
    assert_eq!(fixture.app.selected, selected);
    let mut updated = model::demo();
    updated.edges.retain(|edge| edge.kind != "bridge");
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.selected, Node::Namespace);
}

#[test]
fn updated_canvas_refreshes_namespace_objects_and_selected_link_metadata() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char(']'));
    assert_eq!(fixture.app.selected, Node::Link("lo".into()));
    let workspace = frame(&mut fixture.app, 112, 32);
    click(
        &mut fixture.app,
        position(&workspace, "eth-orange"),
        MouseButton::Left,
    );
    let mut updated = model::demo();
    updated.scopes.insert(1, scope("external"));
    let orange = updated
        .scopes
        .iter_mut()
        .find(|item| item.name == "orange")
        .unwrap();
    orange.links[0].admin_up = false;
    orange.links[0].operstate = "DOWN".into();
    orange.links[0].addresses = vec!["10.43.0.31/24".into()];
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.scope().name, "orange");
    assert_eq!(fixture.app.selected, Node::Link("eth-orange".into()));
    let refreshed = frame(&mut fixture.app, 112, 38).join("\n");
    for detail in ["╭ external", "○ eth-orange", "10.43.0.31/24"] {
        assert!(
            refreshed.contains(detail),
            "Missing {detail:?}\n{refreshed}"
        );
    }
    assert!(!refreshed.contains("10.43.0.2/24"));
}

#[test]
fn pane_picker_replaces_or_swaps_views_and_keeps_selection() {
    let mut fixture = Fixture::new();
    let workspace = frame(&mut fixture.app, 112, 32);
    click(
        &mut fixture.app,
        position(&workspace, "Topology ▾"),
        MouseButton::Left,
    );
    let menu = frame(&mut fixture.app, 112, 32);
    click(
        &mut fixture.app,
        position(&menu, "Network Explorer"),
        MouseButton::Left,
    );
    assert_eq!(
        fixture.app.workspace.views,
        [View::Explorer, View::Inspector]
    );
    let workspace = frame(&mut fixture.app, 112, 32);
    click(
        &mut fixture.app,
        position(&workspace, "veth-host  ↔ blue"),
        MouseButton::Left,
    );
    fixture.key(KeyCode::Char('p'));
    fixture.key(KeyCode::Up);
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.app.workspace.views,
        [View::Inspector, View::Explorer]
    );
    assert_eq!(fixture.app.selected, Node::Link("veth-host".into()));
    fixture.key(KeyCode::Char('p'));
    fixture.key(KeyCode::Home);
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Explorer]
    );
    let screen = frame(&mut fixture.app, 112, 32);
    click(
        &mut fixture.app,
        position(&screen, "[● eth-blue"),
        MouseButton::Left,
    );
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Explorer]
    );
    fixture.key(KeyCode::Char('4'));
    assert_eq!(
        fixture.app.workspace.views,
        [View::Topology, View::Explorer, View::Output]
    );
}

#[test]
fn divider_drag_resizes_both_panes_horizontally_and_when_stacked() {
    for width in [44, 112] {
        let mut fixture = Fixture::new();
        frame(&mut fixture.app, width, 42);
        let divider = fixture.app.hit.dividers[0];
        let start = Position::new(divider.x, divider.y);
        let target = if width < 60 {
            Position::new(start.x, start.y - 4)
        } else {
            Position::new(start.x + 8, start.y)
        };
        mouse(
            &mut fixture.app,
            start,
            MouseEventKind::Down(MouseButton::Left),
        );
        assert_eq!(fixture.app.workspace.dragging, Some(0));
        mouse(
            &mut fixture.app,
            target,
            MouseEventKind::Drag(MouseButton::Left),
        );
        frame(&mut fixture.app, width, 42);
        let moved = fixture.app.hit.dividers[0];
        assert_eq!(Position::new(moved.x, moved.y), target);
        mouse(
            &mut fixture.app,
            target,
            MouseEventKind::Up(MouseButton::Left),
        );
        assert_eq!(fixture.app.workspace.dragging, None);
        assert!(!fixture.app.hit.pane_bodies[0].is_empty());
        assert!(!fixture.app.hit.pane_bodies[1].is_empty());
    }
}

#[test]
fn middle_pane_drag_keeps_its_leading_edge_fixed() {
    for (preset, axis) in [(Preset::Columns, Axis::Columns), (Preset::Rows, Axis::Rows)] {
        let mut fixture = Fixture::new();
        fixture
            .app
            .workspace
            .add_beside(1, View::Explorer, Rect::new(0, 0, 85, 40));
        fixture.app.workspace.apply_preset(preset);
        frame(&mut fixture.app, 160, 65);
        let original = fixture.app.hit.pane_frames;
        let divider = fixture.app.hit.dividers[0];
        let start = divider.as_position();
        let target = match axis {
            Axis::Columns => Position::new(start.x + 8, start.y),
            Axis::Rows => Position::new(start.x, start.y + 8),
        };
        mouse(
            &mut fixture.app,
            start,
            MouseEventKind::Down(MouseButton::Left),
        );
        mouse(
            &mut fixture.app,
            target,
            MouseEventKind::Drag(MouseButton::Left),
        );
        frame(&mut fixture.app, 160, 65);
        let moved = fixture.app.hit.pane_frames;
        assert_eq!(moved[0], original[0]);
        assert_eq!(moved[1].as_position(), original[1].as_position());
        match axis {
            Axis::Columns => {
                assert_eq!(moved[1].width, original[1].width + 8);
                assert_eq!(moved[2].x, original[2].x + 8);
            }
            Axis::Rows => {
                assert_eq!(moved[1].height, original[1].height + 8);
                assert_eq!(moved[2].y, original[2].y + 8);
            }
        }
        // Drag beyond the minimum and back before releasing.
        let beyond = fixture.app.hit.workspace;
        mouse(
            &mut fixture.app,
            Position::new(beyond.right(), beyond.bottom()),
            MouseEventKind::Drag(MouseButton::Left),
        );
        frame(&mut fixture.app, 160, 65);
        mouse(
            &mut fixture.app,
            start,
            MouseEventKind::Up(MouseButton::Left),
        );
        frame(&mut fixture.app, 160, 65);
        assert_eq!(fixture.app.hit.pane_frames, original);
    }
}

#[test]
fn network_notification_while_loading_queues_a_fresh_inventory_read() {
    let mut fixture = Fixture::new();
    fixture.app.refresh(false);
    fixture.refreshes.try_recv().unwrap();
    fixture.app.network_changed = true;
    fixture.app.poll();
    assert!(fixture.refreshes.try_recv().is_err());
    fixture.deliver(Done::Snapshot(model::demo()));
    fixture.refreshes.try_recv().unwrap();
    assert!(!fixture.app.network_changed);
    fixture.deliver(Done::Snapshot(model::demo()));
    assert!(fixture.refreshes.try_recv().is_err());
}

#[test]
fn guided_creation_waits_for_fresh_inventory_and_keeps_the_workspace_open() {
    let mut fixture = Fixture::new();
    fixture.app.refresh(false);
    fixture.refreshes.try_recv().unwrap();
    fixture.app.advance_wizard(
        Wizard::new(Verb::Create),
        Next::Run(vec![
            "ip".into(),
            "netns".into(),
            "add".into(),
            "new".into(),
        ]),
    );
    fixture.commands.try_recv().unwrap();
    fixture.deliver(Done::Output(
        "created".into(),
        true,
        Some(NamespaceChange::Created("new".into())),
    ));
    assert!(fixture.app.busy);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(
        fixture.refreshes.try_recv().is_err(),
        "an outstanding refresh must finish first"
    );

    fixture.deliver(Done::Snapshot(model::demo()));
    assert_eq!(fixture.app.scope().name, "current");
    assert!(fixture.app.busy);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    fixture.refreshes.try_recv().unwrap();

    let mut updated = model::demo();
    updated.scopes.push(scope("new"));
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.scope().name, "new");
    assert_eq!(fixture.app.selected, Node::Namespace);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(!fixture.app.busy);
    assert_eq!(fixture.app.output, "created");
}

#[test]
fn host_wizard_creates_a_device_and_host_focus_does_not_include_child_namespaces() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('c'));
    let menu = frame(&mut fixture.app, 160, 45);
    click(&mut fixture.app, position(&menu, "Host"), MouseButton::Left);
    fixture.key(KeyCode::Enter);
    fixture.type_text("pc1");
    fixture.key(KeyCode::Enter);
    let job = fixture.commands.try_recv().unwrap();
    assert!(job.create_host);
    assert_eq!(job.args, ["ip", "netns", "add", "pc1"]);
    fixture.deliver(Done::Output(
        "created".into(),
        true,
        Some(NamespaceChange::Created("pc1".into())),
    ));
    let mut updated = model::demo();
    let mut host = scope("pc1");
    host.host = true;
    updated.scopes.extend([host.clone(), scope("pc1.child")]);
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.scope().name, "pc1");
    fixture.app.focus_selection();
    assert_eq!(fixture.app.canvas_focus, CanvasFocus::Host("pc1".into()));
    assert!(fixture.app.canvas_focus.contains(&host));
    assert!(!fixture.app.canvas_focus.contains(&scope("pc1.child")));
    let screen = frame(&mut fixture.app, 160, 45).join("\n");
    assert!(screen.contains("╔ ▣ pc1"));
    assert!(screen.contains("Virtual host"));
}

#[test]
fn failed_guided_actions_leave_the_workspace_and_output_available() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, None);
    fixture.app.advance_wizard(
        Wizard::new(Verb::Create),
        Next::Run(vec![
            "ip".into(),
            "netns".into(),
            "add".into(),
            "blue".into(),
        ]),
    );
    fixture.commands.try_recv().unwrap();
    fixture.deliver(Done::Output("file exists".into(), false, None));
    fixture.refreshes.try_recv().unwrap();
    fixture.deliver(Done::Snapshot(model::demo()));
    assert_eq!(fixture.app.scope().name, "blue");
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(fixture.app.status.contains("Command failed"));
    assert!(!fixture.app.workspace.views.contains(&View::Output));
    fixture.key(KeyCode::Char('4'));
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert_eq!(fixture.app.workspace.focused_view(), View::Output);
    assert!(frame(&mut fixture.app, 112, 32)
        .join("\n")
        .contains("file exists"));
}

#[test]
fn deleting_an_inactive_namespace_preserves_selection() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, Some("eth-blue".into()));
    fixture.app.busy = true;
    fixture.deliver(Done::Output(
        "deleted orange".into(),
        true,
        Some(NamespaceChange::Deleted("orange".into())),
    ));
    let mut updated = model::demo();
    updated.scopes.retain(|scope| scope.name != "orange");
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.scope().name, "blue");
    assert_eq!(fixture.app.selected, Node::Link("eth-blue".into()));
    assert!(matches!(fixture.app.mode, Mode::Normal));
}

#[test]
fn deleting_active_namespace_targets_process_identity_not_the_literal_current_name() {
    let mut fixture = Fixture::new();
    fixture.app.snapshot.scopes[0].name = "@current".into();
    fixture.app.snapshot.scopes.push(scope("current"));
    fixture.app.select_scope(3, None);
    fixture.app.busy = true;
    fixture.deliver(Done::Output(
        "deleted named current".into(),
        true,
        Some(NamespaceChange::Deleted("current".into())),
    ));
    assert!(fixture.app.scope().current);
    let mut updated = model::demo();
    updated.scopes.swap(0, 1);
    fixture.deliver(Done::Snapshot(updated));
    assert!(fixture.app.scope().current);
    assert_eq!(fixture.app.scope().name, "current");
    assert!(matches!(fixture.app.mode, Mode::Normal));
}

#[test]
fn external_namespace_removal_closes_a_stale_scope_bound_editor() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, None);
    fixture.app.mode = Mode::Command("ip link del eth-blue".into());
    let mut updated = model::demo();
    updated.scopes.retain(|scope| scope.name != "blue");
    fixture.deliver(Done::Snapshot(updated));
    assert!(fixture.app.scope().current);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(fixture.app.status.contains("Pending input was closed"));
    assert!(fixture.commands.try_recv().is_err());
}

#[test]
fn refresh_preserves_picker_highlight_when_namespace_order_changes() {
    let mut fixture = Fixture::new();
    fixture.app.open_picker();
    fixture.key(KeyCode::Down);
    assert_eq!(fixture.app.snapshot.scopes[fixture.app.picker].name, "blue");
    let mut updated = model::demo();
    updated.scopes.insert(1, scope("amber"));
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.snapshot.scopes[fixture.app.picker].name, "blue");
    fixture.key(KeyCode::Enter);
    assert_eq!(fixture.app.scope().name, "blue");
}

#[test]
fn refresh_matches_a_route_by_contents_then_falls_back_if_removed() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, None);
    fixture.app.collapsed.remove(&Node::Routes);
    fixture.app.rebuild_explorer();
    fixture.app.select_node(Node::Route(1));
    let expected = fixture.app.scope().routes[1].clone();
    let mut updated = model::demo();
    updated.scopes[1].routes.reverse();
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.selected, Node::Route(0));
    assert_eq!(fixture.app.scope().routes[0], expected);
    let mut updated = model::demo();
    updated.scopes[1].routes.pop();
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.selected, Node::Routes);
}

#[test]
fn command_button_submits_the_resolved_namespace_argv_only_on_left_click() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, None);
    fixture.key(KeyCode::Char(':'));
    fixture.type_text("ip -j link show");
    let lines = frame(&mut fixture.app, 112, 32);
    position(&lines, "$ ip -n blue -j link show");
    let run = position(&lines, "[ Run · Enter ]");
    click(&mut fixture.app, run, MouseButton::Right);
    assert!(fixture.commands.try_recv().is_err());
    click(&mut fixture.app, run, MouseButton::Left);
    assert_eq!(
        fixture.commands.try_recv().unwrap().args,
        ["ip", "-n", "blue", "-j", "link", "show"]
    );
    assert!(fixture.commands.try_recv().is_err());
    assert!(matches!(fixture.app.mode, Mode::Normal));
}

#[test]
fn wizard_preview_and_single_press_execute_match_at_narrow_width() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('c'));
    for _ in 0..2 {
        frame(&mut fixture.app, 66, 24);
        fixture.key(KeyCode::Enter);
    }
    let incomplete = frame(&mut fixture.app, 66, 24).join("\n");
    assert!(incomplete.contains("ip netns add '<namespace-name>'"));
    assert!(incomplete.contains("Namespace name is required"));
    assert!(!incomplete.contains("[ Run · Enter ]"));
    fixture.key(KeyCode::Enter);
    assert!(fixture.commands.try_recv().is_err());
    fixture.type_text("router");
    let ready = frame(&mut fixture.app, 66, 24).join("\n");
    assert!(ready.contains("$ ip netns add router"));
    assert!(ready.contains("[ Run · Enter ]"));
    fixture.key(KeyCode::Enter);
    assert_eq!(
        fixture.commands.try_recv().unwrap().args,
        ["ip", "netns", "add", "router"]
    );
    assert!(matches!(fixture.app.mode, Mode::Normal));
}

#[test]
fn keyboard_navigation_follows_peer_and_route_to_the_correct_interface() {
    let mut fixture = Fixture::new();
    fixture.app.select_node(Node::Link("veth-host".into()));
    fixture.key(KeyCode::Enter);
    assert_eq!(fixture.app.scope().name, "blue");
    assert_eq!(fixture.app.selected, Node::Link("eth-blue".into()));
    fixture.app.select_node(Node::Route(0));
    fixture.key(KeyCode::Enter);
    assert_eq!(fixture.app.selected, Node::Link("eth-blue".into()));
}

#[test]
fn demo_cannot_enqueue_commands_and_pasting_removes_terminal_control_bytes() {
    let mut fixture = Fixture::new();
    fixture.app.demo = true;
    fixture.key(KeyCode::Char(':'));
    fixture.app.paste("ip\nlink\tshow\x1b");
    assert!(matches!(&fixture.app.mode, Mode::Command(command) if command == "ip link show"));
    fixture.key(KeyCode::Enter);
    assert!(fixture.commands.try_recv().is_err());
    assert!(fixture.app.status.contains("Demo mode"));
    assert!(matches!(fixture.app.mode, Mode::Command(_)));
}

#[test]
fn inventory_refresh_keeps_raw_inspection_and_rule_details() {
    let mut fixture = Fixture::new();
    fixture.app.select_scope(1, None);
    fixture.app.collapsed.remove(&Node::Rules);
    fixture.app.rebuild_explorer();
    fixture.app.select_node(Node::Rule(1));
    fixture.key(KeyCode::Char('j'));
    let mut updated = model::demo();
    updated.scopes[1]
        .rules
        .insert(0, json!({"priority":1,"_family":"-4","table":"local"}));
    fixture.deliver(Done::Snapshot(updated));
    assert_eq!(fixture.app.selected, Node::Rule(2));
    let buffer = frame(&mut fixture.app, 112, 32).join("\n");
    assert!(buffer.contains("\"dstlen\": 64"));
    assert!(buffer.contains("\"table\": \"170\""));
}

#[test]
fn network_explorer_preserves_interface_addresses_and_bridge_ports_in_the_inspector() {
    let mut fixture = Fixture::new();
    fixture.app.workspace.set_view(0, View::Explorer);
    fixture.app.select_node(Node::Link("veth-host".into()));
    let lines = frame(&mut fixture.app, 112, 31);
    let graph: String = lines
        .iter()
        .map(|line| line.chars().take(53).collect::<String>())
        .collect();
    assert!(graph.contains("veth-host  ↔ blue / eth-blue"));
    assert!(!graph.contains("10.42.0.1/24"));
    let full = lines.join("\n");
    assert!(full.contains("Addresses"));
    assert!(full.contains("10.42.0.1/24"));
    assert!(full.contains("fd42::1/64"));
    let details = inspector::describe(&fixture.app).lines;
    for address in ["10.42.0.1/24", "fd42::1/64"] {
        assert!(details
            .iter()
            .flat_map(|line| &line.spans)
            .any(|span| { span.content == address && span.style == theme::ADDRESS }));
    }

    fixture.app.select_node(Node::Link("br-lab".into()));
    let full = frame(&mut fixture.app, 112, 31).join("\n");
    assert!(full.contains("Bridge ports"));
    assert!(full.lines().any(|line| line
        .chars()
        .skip(54)
        .collect::<String>()
        .contains("veth-lab")));
}

#[test]
fn guides_open_fullscreen_and_can_be_added_as_a_pane() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::F(1));
    let start = frame(&mut fixture.app, 112, 31);
    assert!(start.join("\n").contains("Layout and navigation"));
    assert!(!start.join("\n").contains("Topology ▾"));
    click(
        &mut fixture.app,
        position(&start, "Traffic"),
        MouseButton::Left,
    );
    let article = frame(&mut fixture.app, 112, 31).join("\n");
    assert!(article.contains("Panes › Traffic") && article.contains("Record and select"));
    fixture.key(KeyCode::Char('p'));
    assert_eq!(fixture.app.workspace.focused_view(), View::Guides);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(frame(&mut fixture.app, 160, 42)
        .join("\n")
        .contains("Panes › Traffic"));
    assert!(fixture.commands.try_recv().is_err());
}

#[test]
fn guides_support_keyboard_topics_and_article_scrolling_in_small_panes() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::F(1));
    frame(&mut fixture.app, 44, 13);
    for _ in 0..5 {
        fixture.key(KeyCode::Down);
    }
    fixture.key(KeyCode::Enter);
    assert!(frame(&mut fixture.app, 44, 13)
        .join("\n")
        .contains("Panes › Traffic"));
    fixture.key(KeyCode::End);
    assert!(frame(&mut fixture.app, 44, 13)
        .join("\n")
        .contains("four hours"));
    fixture.key(KeyCode::Left);
    assert!(!frame(&mut fixture.app, 44, 13)
        .join("\n")
        .contains("Panes › Traffic"));
    fixture.key(KeyCode::Esc);
    assert!(matches!(fixture.app.mode, Mode::Normal));
}

#[test]
fn compact_guides_keep_the_fullscreen_controls_visible() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('t'));
    let start = frame(&mut fixture.app, 44, 12).join("\n");
    assert!(start.contains("Layout and navigation"));
    assert!(start.contains("[ Open as pane · p ]"));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 44, 12);
    fixture.key(KeyCode::End);
    let end = frame(&mut fixture.app, 44, 12).join("\n");
    assert!(end.contains("Small terminals"));
    assert!(end.contains("[ Open as pane · p ]"));
    assert!(end.contains("[ Close · Esc ]"));
}

#[test]
fn four_hour_cleanup_clears_both_packet_caches() {
    let mut fixture = Fixture::new();
    fixture
        .app
        .packets
        .remember(packet::test_packet(vec![0; 200]));
    fixture
        .app
        .recording
        .recent
        .remember(packet::test_packet(vec![0; 200]));
    fixture.app.next_packet_cleanup = Instant::now();
    fixture.app.poll();
    assert!(fixture.app.packets.packets.is_empty());
    assert!(fixture.app.recording.recent.packets.is_empty());
    assert!(fixture.app.next_packet_cleanup > Instant::now() + Duration::from_secs(3 * 60 * 60));
}

#[test]
fn bottom_tiles_show_borders_hotkeys_and_descriptions_across_terminal_widths() {
    let mut fixture = Fixture::new();
    let height = 25;
    for (width, columns) in [(44, 2), (80, 3), (132, 6)] {
        let workspace = frame(&mut fixture.app, width, height);
        assert!(!workspace.join("\n").contains("Actions ▾"));
        for (index, verb) in Verb::ALL.into_iter().enumerate() {
            let (icon, title, description) = verb.tile();
            let label = format!("{icon} [{}] {title}", verb.shortcut());
            let button = position(&workspace, &label);
            let caption = position(&workspace, description);
            let tiles_below = (Verb::ALL.len() - 1 - index) / columns;
            assert_eq!(button.y, height - 3 - 4 * tiles_below as u16);
            assert_eq!(caption.y, button.y + 1);
            assert_eq!(fixture.app.hit.operation_at(button), Some(verb));
            assert_eq!(fixture.app.hit.operation_at(caption), Some(verb));
            let top_border = Position::new(button.x, button.y - 1);
            let bottom_border = Position::new(button.x, button.y + 2);
            for point in [top_border, bottom_border] {
                assert_eq!(fixture.app.hit.operation_at(point), Some(verb));
                assert_eq!(
                    workspace[usize::from(point.y)]
                        .chars()
                        .nth(usize::from(point.x)),
                    Some('─'),
                );
            }
            fixture.key(KeyCode::Char(verb.shortcut()));
            let modal = frame(&mut fixture.app, width, 25).join("\n");
            assert!(modal.contains(&format!("{title} / 1  Resource")));
            assert!(modal.contains("Choose the type of resource"));
            assert!(modal.contains(&label));
            assert!(modal.contains(description));
            fixture.key(KeyCode::Esc);
            assert!(matches!(fixture.app.mode, Mode::Normal));
        }
    }
}

#[test]
fn bottom_buttons_switch_resource_pickers_and_form_text_keeps_its_keys() {
    let mut fixture = Fixture::new();
    let workspace = frame(&mut fixture.app, 112, 31);
    let connect = position(&workspace, Verb::Connect.tile().2);
    click(&mut fixture.app, connect, MouseButton::Right);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    click(&mut fixture.app, connect, MouseButton::Left);
    let modal = frame(&mut fixture.app, 112, 31);
    assert!(modal.join("\n").contains("Connect / 1  Resource"));
    let create = position(&modal, "[c] Create");
    click(
        &mut fixture.app,
        Position::new(create.x, create.y - 1),
        MouseButton::Left,
    );
    let modal = frame(&mut fixture.app, 112, 31);
    assert!(modal.join("\n").contains("Create / 1  Resource"));
    fixture.key(KeyCode::Enter);
    frame(&mut fixture.app, 112, 31);
    fixture.key(KeyCode::Enter);
    fixture.type_text("caswdi");
    assert!(frame(&mut fixture.app, 112, 31)
        .join("\n")
        .contains("ip netns add caswdi"));
}

#[test]
fn short_terminal_keeps_captions_inside_compact_tiles() {
    let mut fixture = Fixture::new();
    let workspace = frame(&mut fixture.app, 80, 19);
    let title = position(&workspace, "⇄ [w] Connect");
    let caption = position(&workspace, "Wire or move links");
    assert_eq!(title.y, 16);
    assert_eq!(caption.y, title.y + 1);
    assert!(workspace[usize::from(title.y)].starts_with("╭ ⇄ [w] Connect "));
    assert!(workspace[usize::from(title.y) + 2].starts_with("╰─"));
    click(&mut fixture.app, caption, MouseButton::Left);
    let modal = frame(&mut fixture.app, 80, 19).join("\n");
    assert!(modal.contains("Connect / 1  Resource"));
    assert!(modal.contains("Wire or move links"));
}

#[test]
fn native_command_completion_keeps_the_workspace_and_clears_busy() {
    let mut fixture = Fixture::new();
    assert!(fixture
        .app
        .execute(vec!["ip".into(), "link".into(), "show".into()]));
    fixture.commands.try_recv().unwrap();
    fixture.deliver(Done::Output("link output".into(), true, None));
    assert!(fixture.app.busy);
    assert_eq!(fixture.app.status, "Updating inventory after command…");
    fixture.refreshes.try_recv().unwrap();
    fixture.deliver(Done::Snapshot(model::demo()));
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert!(!fixture.app.workspace.views.contains(&View::Output));
    assert!(!fixture.app.busy);
    assert_eq!(fixture.app.status, "Command finished");
    fixture.key(KeyCode::Char('4'));
    assert_eq!(fixture.app.workspace.focused_view(), View::Output);
    assert_eq!(fixture.app.output, "link output");
}

#[test]
fn toast_expires_without_clearing_a_newer_status() {
    let mut fixture = Fixture::new();
    fixture.app.toast("Done");
    fixture.app.toast.as_mut().unwrap().1 = Instant::now();
    fixture.app.poll();
    assert!(fixture.app.status.is_empty());
    fixture.app.toast("Done again");
    fixture.app.status = "New status".into();
    fixture.app.toast.as_mut().unwrap().1 = Instant::now();
    fixture.app.poll();
    assert_eq!(fixture.app.status, "New status");
}

#[test]
fn theme_picker_updates_the_visible_color_from_keys_and_swatches() {
    let mut fixture = Fixture::new();
    fixture.key(KeyCode::Char('C'));
    let changed = fixture.app.palette.colors[0][0] + 1;
    fixture.key(KeyCode::Char('+'));
    assert_eq!(fixture.app.palette.colors[0][0], changed);

    frame(&mut fixture.app, 60, 23);
    let swatch = fixture.app.hit.theme_swatches[12];
    assert!(!swatch.is_empty());
    click(
        &mut fixture.app,
        Position::new(swatch.x, swatch.y),
        MouseButton::Left,
    );
    let [r, g, b] = theme::SWATCHES[12];
    assert_eq!(fixture.app.palette.colors[0], [r, g, b]);
    let screen = frame(&mut fixture.app, 60, 23).join("\n");
    assert!(screen.contains(&format!("#{r:02X}{g:02X}{b:02X}")));
    fixture.key(KeyCode::Esc);
    assert!(matches!(fixture.app.mode, Mode::Normal));
    assert_eq!(fixture.app.palette.colors[0], [r, g, b]);
}

#[test]
fn export_choices_respect_scope_selection_and_narrow_keyboard_access() {
    let mut fixture = Fixture::new();
    let app = &mut fixture.app;
    app.snapshot.scopes = vec![scope("lab"), scope("lab.child"), scope("other")];
    app.ns = 0;
    app.canvas_focus = CanvasFocus::Namespace {
        name: "lab".into(),
        process: false,
    };
    let scoped = export::document(app, 1);
    assert_eq!(scoped["inventory"]["scopes"].as_array().unwrap().len(), 2);
    let traffic = export::document(app, 3);
    assert!(traffic.get("inventory").is_none());
    app.canvas_deselected = true;
    assert!(export::document(app, 2)["selected"].is_null());
    app.canvas_focus = CanvasFocus::Overview;
    assert_eq!(
        export::document(app, 1)["inventory"]["scopes"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    fixture.key(KeyCode::Char('e'));
    assert!(matches!(fixture.app.mode, Mode::Normal));
    fixture.key(KeyCode::F(7));
    fixture.key(KeyCode::F(4));
    assert!(frame(&mut fixture.app, 50, 16)
        .join("\n")
        .contains("Traffic / Export"));
    fixture.key(KeyCode::Down);
    assert!(matches!(
        fixture.app.mode,
        Mode::TrafficExport { choice: 1, .. }
    ));
}
