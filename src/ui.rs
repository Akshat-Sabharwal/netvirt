use super::{
    action_ui, center, diagram, guides, offset, theme, workspace::View, App, CanvasFocus, Dock,
    Mode,
};
use crate::actions::Verb;
use ratatui::{
    layout::{Constraint, Layout, Margin, Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{block::Padding, Block, BorderType, Borders, Clear, Paragraph, Wrap},
};

#[derive(Default)]
pub(super) struct HitAreas {
    pub namespace: Rect,
    pub config: Rect,
    pub theme_roles: [Rect; theme::ROLE_NAMES.len()],
    pub theme_swatches: [Rect; theme::SWATCHES.len()],
    pub theme_presets: [Rect; 3],
    pub shortcuts: Rect,
    pub pane_scopes: [Rect; View::ALL.len()],
    pub scope_mode: Rect,
    pub traffic_source: Rect,
    pub traffic_export: Rect,
    pub export_choices: Vec<(Rect, usize)>,
    pub export_run: Rect,
    pub export_cancel: Rect,
    pub traffic_filter: Rect,
    pub traffic_selection: Rect,
    pub packets: crate::packet_ui::HitAreas,
    pub traffic_first: usize,
    pub guides_button: Rect,
    pub guides: guides::HitAreas,
    operations: [Rect; Verb::ALL.len()],
    pub command: Rect,
    pub command_run: Rect,
    pub command_cancel: Rect,
    pub command_choices: Vec<(Rect, String)>,
    pub explorer: Rect,
    pub workspace: Rect,
    pub pane_bodies: [Rect; View::ALL.len()],
    pub pane_titles: [Rect; View::ALL.len()],
    pub pane_frames: [Rect; View::ALL.len()],
    pub pane_add: [Rect; View::ALL.len()],
    pub pane_close: [Rect; View::ALL.len()],
    pub layout: Rect,
    pub layout_first: usize,
    pub dividers: Vec<Rect>,
    pub canvas: Rect,
    pub canvas_focus: Rect,
    pub shortcuts_max_scroll: usize,
    pub shortcuts_page: u16,
    zoom_buttons: [Rect; 3],
    pub diagram: diagram::Hits,
    pub popup_rows: Rect,
    pub namespace_choices: Vec<Option<crate::namespaces::Choice>>,
    pub inspector_routes: Vec<(Rect, usize)>,
    pub wizard: action_ui::HitAreas,
}

impl HitAreas {
    pub(super) fn operation_at(&self, point: Position) -> Option<Verb> {
        Verb::ALL
            .into_iter()
            .zip(self.operations)
            .find_map(|(verb, bounds)| bounds.contains(point).then_some(verb))
    }

    pub(super) fn zoom_at(&self, point: Position) -> Option<diagram::ZoomAction> {
        use diagram::ZoomAction::{Fit, In, Out};
        [Out, In, Fit]
            .into_iter()
            .zip(self.zoom_buttons)
            .find_map(|(action, bounds)| bounds.contains(point).then_some(action))
    }
}

pub(super) fn ui(f: &mut ratatui::Frame, app: &mut App) {
    let area = f.area();
    app.hit = HitAreas::default();
    if matches!(app.mode, Mode::Guides) {
        app.hit.guides = guides::render(f, area, &app.guides, true);
        app.palette.recolor(f.buffer_mut());
        return;
    }
    let slots = operation_slots(area);
    let rows = slots.last().copied().map_or(0, Rect::bottom);
    let [bar, workspace, status, operations] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(rows),
    ])
    .areas(area);
    navbar(f, app, bar);
    operation_bar(f, app, operations, slots);
    let presentation = draw_workspace(f, app, workspace);
    if status.height > 0 {
        let message = if app
            .pane_move
            .as_ref()
            .is_some_and(|drag| drag.pointer.is_some())
        {
            if app.move_menu().is_some() {
                "Drop on a pane name to swap positions · Esc cancel"
            } else {
                "Drop on a title or inside to swap · edge to dock · Shift forces swap · Esc cancel"
            }
        } else if matches!(app.mode, Mode::MovePane { .. }) {
            "Move pane · Tab/Shift+Tab target · arrows dock · Space swap · Enter apply · Esc cancel"
        } else if app.workspace.dragging.is_some() {
            "Resizing divider · Esc cancel"
        } else if matches!(app.mode, Mode::LayoutPicker { .. }) {
            "Layout preview · Enter apply · Esc cancel"
        } else if app.status.is_empty()
            || matches!(
                app.status.as_str(),
                "Inventory updated" | "Refreshing inventory…"
            )
        {
            presentation.hint().unwrap_or(app.status.as_str())
        } else {
            app.status.as_str()
        };
        f.render_widget(
            Paragraph::new(message).style(theme::MUTED),
            status.inner(Margin::new(u16::from(status.width >= 10), 0)),
        );
    }
    let overlay = Rect::new(area.x, area.y, area.width, status.y.saturating_sub(area.y));
    let s = app.scope();
    match &app.mode {
        Mode::Normal | Mode::Theme { .. } | Mode::MovePane { .. } | Mode::Guides => {}
        Mode::LayoutPicker { cursor } => layout_picker(f, app, overlay, *cursor),
        Mode::PaneScope {
            view,
            cursor,
            local,
        } => scope_picker(f, app, overlay, *view, *cursor, *local),
        Mode::PanePicker { pane, item, add } => pane_picker(f, app, overlay, *pane, *item, *add),
        Mode::NamespacePicker => namespace_picker(f, app, overlay),
        Mode::Shortcuts { scroll } => shortcuts(f, app, overlay, *scroll),
        Mode::Actions(wizard) => {
            app.hit.wizard = action_ui::render(
                f,
                overlay,
                wizard,
                s,
                &app.snapshot.scopes,
                !app.output.is_empty(),
            );
        }
        Mode::TrafficExport { path, choice } => {
            traffic_export(f, app, overlay, path.clone(), *choice)
        }
        Mode::Command(cmd) => {
            let choices = app.command_candidates(cmd);
            let selected = app
                .command_choice
                .or_else(|| app.completion.selected(cmd))
                .unwrap_or(0);
            let (run, cancel, choices) =
                native_command(f, overlay, app.command_scope(), cmd, (&choices, selected));
            app.hit.command_run = run;
            app.hit.command_cancel = cancel;
            app.hit.command_choices = choices;
        }
    }
    app.palette.recolor(f.buffer_mut());
    if let Mode::Theme { role, channel } = app.mode {
        theme_editor(f, app, overlay, role, channel);
    }
}

fn theme_editor(f: &mut ratatui::Frame, app: &mut App, area: Rect, role: usize, channel: usize) {
    use ratatui::style::Color;
    let rect = center(area, 64, 19);
    f.render_widget(Clear, rect);
    let block = panel(" Config / Theme ", true)
        .border_style(Style::default().fg(app.palette.color(0)))
        .padding(Padding::horizontal(dialog_inset(rect.width)));
    let inner = block.inner(rect);
    f.render_widget(block, rect);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let line = |y: u16| {
        Rect::new(
            inner.x,
            inner.y.saturating_add(y),
            inner.width,
            u16::from(y < inner.height),
        )
    };
    f.render_widget(
        Paragraph::new("Presets: 1 Default  2 Amber  3 Forest"),
        line(0),
    );
    for (i, (start, width)) in [(9, 9), (20, 7), (29, 8)].into_iter().enumerate() {
        if inner.width > start && inner.height > 0 {
            app.hit.theme_presets[i] =
                Rect::new(inner.x + start, inner.y, width.min(inner.width - start), 1);
        }
    }
    let columns = if inner.width >= 30 { 2 } else { 1 };
    let col_width = inner.width / columns;
    let role_rows = (theme::ROLE_NAMES.len() as u16)
        .div_ceil(columns)
        .min(inner.height.saturating_sub(3));
    let first_row = (role as u16 / columns).saturating_sub(role_rows.saturating_sub(1));
    for i in 0..theme::ROLE_NAMES.len() {
        let x = (i as u16 % columns) * col_width;
        let row = i as u16 / columns;
        if row < first_row || row >= first_row + role_rows {
            continue;
        }
        let y = 1 + row - first_row;
        let r = Rect::new(inner.x + x, inner.y + y, col_width, 1);
        app.hit.theme_roles[i] = r;
        f.render_widget(
            Line::from(vec![
                Span::raw(if i == role { "› " } else { "  " }),
                Span::styled("  ", Style::default().bg(app.palette.color(i))),
                Span::raw(format!(" {}", theme::ROLE_NAMES[i])),
            ]),
            r,
        );
    }
    let base = 1 + role_rows;
    let c = app.palette.colors[role];
    f.render_widget(
        Paragraph::new(format!(
            "#{:02X}{:02X}{:02X}  {}{}  {}{}  {}{}  ←/→ +/-",
            c[0],
            c[1],
            c[2],
            if channel == 0 { ">" } else { " " },
            c[0],
            if channel == 1 { ">" } else { " " },
            c[1],
            if channel == 2 { ">" } else { " " },
            c[2]
        )),
        line(base),
    );
    let per_row = (inner.width / 3).clamp(1, 16);
    for (i, color) in theme::SWATCHES.iter().enumerate() {
        let y = base + 1 + i as u16 / per_row;
        if y >= inner.height {
            continue;
        }
        let r = Rect::new(
            inner.x + (i as u16 % per_row) * 3,
            inner.y + y,
            3.min(inner.width),
            1,
        );
        app.hit.theme_swatches[i] = r;
        f.render_widget(
            Paragraph::new("   ")
                .style(Style::default().bg(Color::Rgb(color[0], color[1], color[2]))),
            r,
        );
    }
    let footer = base + 2 + (theme::SWATCHES.len() as u16).div_ceil(per_row);
    f.render_widget(
        Paragraph::new(format!(
            "↑↓ role · ←→ channel · b bold: {} · Esc close",
            if app.palette.bold_headings {
                "on"
            } else {
                "off"
            }
        )),
        line(footer),
    );
}

fn draw_workspace(
    f: &mut ratatui::Frame,
    app: &mut App,
    area: Rect,
) -> crate::workspace::Presentation {
    app.hit.workspace = area;
    let split = app.workspace.layout(area);
    let can_close = app.workspace.views.len() > 1;
    let can_add = app.workspace.views.len() < View::ALL.len();
    app.hit.dividers = split.dividers.clone();
    for (index, divider) in split.dividers.into_iter().enumerate() {
        draw_divider(
            f,
            divider,
            split.stacked[index],
            app.workspace.dragging == Some(index),
        );
    }
    for (index, bounds) in split.panes.into_iter().enumerate() {
        app.hit.pane_frames[index] = bounds;
        if bounds.is_empty() {
            continue;
        }
        let view = app.workspace.views[index];
        let (add_label, close_label, gap) = ("[+]", "[×]", if bounds.width >= 36 { 2 } else { 1 });
        let add_width = if can_add {
            Line::raw(add_label).width() as u16
        } else {
            0
        };
        let close_width = if can_close {
            Line::raw(close_label).width() as u16
        } else {
            0
        };
        let controls = add_width + close_width + if can_add && can_close { gap } else { 0 };
        let free = bounds.width.saturating_sub(controls + 2);
        let label = match view {
            View::Topology if free < 21 => "Topo",
            View::Explorer if free < 22 => "Explorer",
            View::Output if free < 20 => "Output",
            _ => view.label(),
        };
        let title = format!(" ⠿ {label} ▾ ");
        let title_width = (Line::raw(&title).width() as u16).min(free);
        app.hit.pane_titles[index] = Rect::new(
            bounds.x.saturating_add(1),
            bounds.y,
            title_width,
            bounds.height.min(1),
        );
        let title = if matches!(view, View::Topology | View::Explorer | View::Inspector) {
            let remaining = free.saturating_sub(title_width);
            let scope = app.pane_scope(view).name();
            let full = format!("Scope {scope} ▾ ");
            let tab = if Line::raw(&full).width() <= usize::from(remaining) {
                full
            } else if remaining >= 7 {
                "Scope ▾".into()
            } else {
                String::new()
            };
            let width = (Line::raw(&tab).width() as u16).min(remaining);
            app.hit.pane_scopes[view as usize] = Rect::new(
                app.hit.pane_titles[index].right(),
                bounds.y,
                width,
                bounds.height.min(1),
            );
            Line::from(vec![Span::raw(title), Span::styled(tab, theme::FOCUSED)])
        } else {
            Line::raw(title)
        };
        let mut frame = panel(title, app.workspace.focused == index);
        if view != View::Topology {
            let horizontal = u16::from(bounds.width >= 16);
            let vertical = u16::from(bounds.height >= 16 && view != View::Traffic);
            frame = frame.padding(Padding::symmetric(horizontal, vertical));
        }
        let body = frame.inner(bounds);
        app.hit.pane_bodies[index] = body;
        f.render_widget(frame, bounds);
        match view {
            View::Topology => draw_diagram(f, app, body),
            View::Explorer => draw_explorer(f, app, body),
            View::Inspector => draw_inspector(f, app, body),
            View::Traffic => draw_traffic(f, app, body),
            View::Output => draw_output(f, app, body),
            View::Guides => app.hit.guides = guides::render(f, body, &app.guides, false),
        }
        if controls + 2 <= bounds.width && bounds.height >= 2 {
            let mut x = bounds.right() - 1;
            if can_close {
                x -= close_width;
                let close = Rect::new(x, bounds.y, close_width, 1);
                app.hit.pane_close[index] = close;
                f.render_widget(
                    Line::styled(close_label, theme::HEADING.fg(theme::ERROR)),
                    close,
                );
                if can_add {
                    x -= gap;
                    f.render_widget(Clear, Rect::new(x, bounds.y, gap, 1));
                }
            }
            if can_add {
                let add = Rect::new(x - add_width, bounds.y, add_width, 1);
                app.hit.pane_add[index] = add;
                f.render_widget(Line::styled(add_label, theme::FOCUSED), add);
            }
        }
    }
    if let Some(drag) = &app.pane_move {
        if let Some((point, swap)) = drag.pointer {
            pane_move_preview(f, app, drag.source, app.pane_drop(drag.source, point, swap));
        }
    } else if let Mode::MovePane { target, dock } = app.mode {
        pane_move_preview(f, app, app.workspace.focused, Some((target, dock)));
    } else if let Mode::LayoutPicker { cursor } = app.mode {
        let mut next = app.workspace.clone();
        let label = if let Some(preset) = crate::workspace::Preset::ALL.get(cursor) {
            next.apply_preset(*preset);
            "Preview"
        } else {
            next.zoomed = !next.zoomed;
            "Preview"
        };
        layout_preview(f, area, &next, label);
    }
    split.presentation
}

fn pane_move_preview(
    f: &mut ratatui::Frame,
    app: &App,
    source: usize,
    drop: Option<(usize, Dock)>,
) {
    let label = drop.map_or("Move pane", |(target, dock)| {
        if app
            .workspace
            .docked(source, target, dock, app.hit.workspace)
            .is_some()
        {
            dock.label()
        } else {
            "Dock needs more room"
        }
    });
    if let Some(menu) = app.move_menu() {
        f.render_widget(Clear, menu);
        f.render_widget(panel(format!(" {label} "), true), menu);
        for (pane, row) in app.move_slots() {
            let name = app.workspace.views[pane].label();
            let (marker, style) = if drop.is_some_and(|(target, _)| pane == target) {
                (" ▸ ", theme::SELECTED)
            } else if pane == source {
                (" ⠿ ", theme::FOCUSED)
            } else {
                ("   ", Style::default())
            };
            f.render_widget(Line::styled(format!("{marker}{name}"), style), row);
        }
        return;
    }
    pane_move_badge(
        f,
        app.hit.pane_frames[source],
        "Moving pane",
        theme::FOCUSED,
    );
    if let Some((target, dock)) = drop {
        let pane = app.hit.pane_frames[target];
        if pane.is_empty() {
            return;
        }
        let edge = match dock {
            Dock::Left => Rect::new(pane.x, pane.y, 1, pane.height),
            Dock::Right => Rect::new(pane.right() - 1, pane.y, 1, pane.height),
            Dock::Above => Rect::new(pane.x, pane.y, pane.width, 1),
            Dock::Below | Dock::Swap => Rect::new(pane.x, pane.bottom() - 1, pane.width, 1),
        };
        f.buffer_mut().set_style(edge, theme::FOCUSED);
        pane_move_badge(f, pane, label, theme::SELECTED);
    }
}

fn pane_move_badge(f: &mut ratatui::Frame, pane: Rect, label: &str, style: Style) {
    if pane.width > 2 && pane.height > 0 {
        let line = Rect::new(pane.x + 1, pane.bottom() - 1, pane.width - 2, 1);
        f.render_widget(Line::styled(format!(" {label} "), style).centered(), line);
    }
}

fn layout_preview(
    f: &mut ratatui::Frame,
    area: Rect,
    next: &crate::workspace::Workspace,
    caption: &str,
) {
    f.render_widget(Clear, area);
    for (id, bounds) in next.layout(area).panes.into_iter().enumerate() {
        if bounds.is_empty() {
            continue;
        }
        let view = next.views[id].label();
        let title = if next.focused == id {
            format!(" {caption} · {view} ")
        } else {
            format!(" {view} ")
        };
        f.render_widget(panel(title, next.focused == id), bounds);
    }
}

fn layout_picker(f: &mut ratatui::Frame, app: &mut App, area: Rect, cursor: usize) {
    use crate::workspace::Preset;
    let height = Preset::ALL.len() as u16 + 3;
    let anchor = if app.hit.layout.is_empty() {
        Rect::new(area.x, area.y, 1, 1)
    } else {
        app.hit.layout
    };
    let popup = dropdown(area, anchor, 36, height);
    let panel = panel(" Layout ", true).padding(Padding::horizontal(1));
    let rows = panel.inner(popup);
    app.hit.popup_rows = rows;
    let first = cursor.saturating_sub(usize::from(rows.height.saturating_sub(1)));
    app.hit.layout_first = first;
    f.render_widget(Clear, popup);
    f.render_widget(panel, popup);
    let zoom = if app.workspace.zoomed {
        "Restore panes (Z)"
    } else {
        "Maximize focused pane (Z)"
    };
    for index in first..(Preset::ALL.len() + 1).min(first + usize::from(rows.height)) {
        let label = Preset::ALL.get(index).map_or(zoom, |preset| preset.label());
        let row = Rect::new(rows.x, rows.y + (index - first) as u16, rows.width, 1);
        let style = if cursor == index {
            theme::SELECTED
        } else {
            Style::default()
        };
        f.render_widget(Line::styled(label, style), row);
    }
}

fn traffic_export(
    f: &mut ratatui::Frame,
    app: &mut App,
    overlay: Rect,
    path: String,
    choice: usize,
) {
    let options = crate::export::TRAFFIC_OPTIONS;
    let traffic = app.hit.pane_frames[app.workspace.focused];
    let workspace = app.hit.workspace;
    let left = traffic.x.saturating_sub(workspace.x);
    let right = workspace.right().saturating_sub(traffic.right());
    let spare = if left >= right {
        Rect::new(workspace.x, workspace.y, left, workspace.height)
    } else {
        Rect::new(traffic.right(), workspace.y, right, workspace.height)
    };
    let parent = if spare.width >= 56 && spare.height >= 13 {
        spare
    } else {
        overlay
    };
    let rect = center(parent, 72, 13);
    let border =
        panel(" Traffic / Export ", true).padding(Padding::horizontal(dialog_inset(rect.width)));
    let body = border.inner(rect);
    f.render_widget(Clear, rect);
    f.render_widget(border, rect);
    if body.height < 3 {
        return;
    }
    let [list, file, hint, buttons] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(body);
    let first = choice.saturating_sub(usize::from(list.height.saturating_sub(1)));
    for (index, (label, description, _)) in options
        .iter()
        .enumerate()
        .skip(first)
        .take(usize::from(list.height))
    {
        let bounds = Rect::new(list.x, list.y + (index - first) as u16, list.width, 1);
        let style = if choice == index {
            theme::SELECTED
        } else {
            theme::HEADING
        };
        let mut spans = vec![Span::styled(
            format!("{} {label}", if choice == index { "▸" } else { " " }),
            style,
        )];
        if list.width >= 56 {
            spans.push(Span::styled(format!("    {description}"), theme::MUTED));
        }
        f.render_widget(Line::from(spans), bounds);
        app.hit.export_choices.push((bounds, index));
    }
    let tail: String = path
        .chars()
        .rev()
        .take(usize::from(file.width.saturating_sub(7)))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    f.render_widget(
        Line::from(vec![
            Span::styled("File  ", theme::FOCUSED),
            Span::raw(tail),
            Span::styled("▏", theme::FOCUSED),
        ]),
        file,
    );
    f.render_widget(
        Line::styled(
            "↑↓ type · Tab/Shift+Tab paths · Ctrl-U clears",
            theme::MUTED,
        ),
        hint,
    );
    app.hit.export_run = action_ui::button(f, buttons, 0, "[ Save · Enter ]");
    app.hit.export_cancel =
        action_ui::button(f, buttons, app.hit.export_run.width + 2, "[ Cancel · Esc ]");
}

fn draw_traffic(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    if area.is_empty() {
        return;
    }
    let mut x = area.x;
    let scope = app.pane_scope(View::Traffic).name();
    let tab = format!("Scope {scope} ▾ ");
    let label = if Line::raw(&tab).width() + 16 <= usize::from(area.width) {
        tab.as_str()
    } else {
        "Scope ▾ "
    };
    app.hit.pane_scopes[View::Traffic as usize] =
        toolbar_item(f, area, &mut x, label, theme::FOCUSED);
    let source = match (app.traffic_manual, area.width < 25) {
        (true, true) => "Hist ",
        (false, true) => "Cap ",
        (true, false) => "History ",
        (false, false) => "Capture ",
    };
    app.hit.traffic_source = toolbar_item(f, area, &mut x, source, theme::HEADING);
    app.hit.traffic_filter = toolbar_item(f, area, &mut x, "Filter ", theme::HEADING);
    app.hit.traffic_export = toolbar_item(f, area, &mut x, "Export ", theme::HEADING);
    if !app.traffic_manual {
        if let Some(component) = app.traffic_component() {
            app.hit.traffic_selection = toolbar_item(
                f,
                area,
                &mut x,
                &format!("  • {}", component.label()),
                theme::FOCUSED,
            );
        } else if !app.traffic_follow_selection {
            app.hit.traffic_selection = toolbar_item(f, area, &mut x, " Scope only ", theme::MUTED);
        }
    }
    let body = Rect::new(area.x, area.y + 1, area.width, area.height - 1);
    let (browser, history, recording) = if app.traffic_manual {
        (&app.packet_browser, &app.packets, None)
    } else {
        (
            &app.recording_browser,
            &app.recording.recent,
            Some(&app.recording),
        )
    };
    app.hit.packets =
        crate::packet_ui::render(f, body, browser, history, recording, &app.snapshot.scopes);
}

fn scope_picker(
    f: &mut ratatui::Frame,
    app: &mut App,
    area: Rect,
    view: View,
    cursor: usize,
    local: bool,
) {
    let choices = app.scope_choices();
    let rect = scope_dropdown(
        area,
        app.hit.pane_scopes[view as usize],
        43,
        (choices.len() + 3).min(22) as u16,
    );
    let border = panel(format!(" {} scope ", view.label()), true).padding(Padding::horizontal(1));
    let inner = border.inner(rect);
    let [mode, rows] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    app.hit.popup_rows = rows;
    app.hit.scope_mode = mode;
    let first = cursor.saturating_sub(usize::from(rows.height.saturating_sub(1)));
    app.hit.traffic_first = first;
    f.render_widget(Clear, rect);
    f.render_widget(border, rect);
    f.render_widget(
        Line::styled(
            if local {
                "[ This pane only · Space ]"
            } else {
                "[ All linked panes · Space ]"
            },
            theme::FOCUSED,
        ),
        mode,
    );
    for (offset, (_, label)) in choices
        .iter()
        .skip(first)
        .take(usize::from(rows.height))
        .enumerate()
    {
        let row = Rect::new(rows.x, rows.y + offset as u16, rows.width, 1);
        let style = if first + offset == cursor {
            theme::SELECTED
        } else {
            Style::default()
        };
        f.render_widget(Line::styled(label, style), row);
    }
}

fn draw_divider(f: &mut ratatui::Frame, divider: Rect, stacked: bool, dragging: bool) {
    let style = Style::default().fg(if dragging {
        theme::FOCUS
    } else {
        theme::BORDER
    });
    if !divider.is_empty() {
        if stacked {
            let dash = if dragging { "─" } else { "┄" };
            let mut grip = dash.repeat(divider.width as usize);
            if divider.width >= 5 {
                let midpoint = divider.width as usize / 2 * dash.len();
                grip.replace_range(midpoint..midpoint + dash.len(), "↕");
            }
            f.render_widget(Line::styled(grip, style), divider);
        } else {
            for offset in 0..divider.height {
                let symbol = if offset == divider.height / 2 {
                    "↔"
                } else if dragging {
                    "│"
                } else {
                    "┊"
                };
                f.render_widget(
                    Line::styled(symbol, style),
                    Rect::new(divider.x, divider.y + offset, 1, 1),
                );
            }
        }
    }
}

fn draw_diagram(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    if area.is_empty() {
        return;
    }
    let has_legend = area.height > 1;
    let canvas = Rect::new(
        area.x,
        area.y,
        area.width,
        area.height - u16::from(has_legend),
    );
    app.hit.canvas = canvas;
    let selected = if app.canvas_deselected {
        crate::diagram::Target::new(usize::MAX, crate::explorer::Node::Namespace)
    } else {
        app.diagram_target()
    };
    let reveal = app.diagram_reveal_target(&selected);
    let camera = app
        .camera
        .get_or_insert_with(|| app.diagram.centered(canvas));
    if std::mem::take(&mut app.reveal_diagram) {
        app.diagram.reveal(camera, canvas, &reveal);
    }
    app.diagram.pan(camera, canvas, 0, 0);
    app.hit.diagram = app
        .diagram
        .draw(f, canvas, *camera, &app.snapshot, &selected, &app.traffic);
    if has_legend {
        canvas_toolbar(f, app, Rect::new(area.x, area.bottom() - 1, area.width, 1));
    }
}

fn canvas_toolbar(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    let area = area.inner(Margin::new(u16::from(area.width >= 32), 0));
    let scale = if area.width < 20 {
        format!("{}%", app.diagram.zoom.percent())
    } else {
        format!(" {}% ", app.diagram.zoom.percent())
    };
    let fit_label = if area.width < 20 { "[Fit]" } else { " [Fit]" };
    let narrow_route = area.width < 50 && matches!(app.selected, crate::explorer::Node::Route(_));
    let scope_control = if area.width < 29 || narrow_route {
        ""
    } else if matches!(app.topology_focus(), CanvasFocus::Overview) {
        " [Focus]"
    } else {
        " [All]"
    };
    let controls = [
        (Some(0), "[−]"),
        (None, scale.as_str()),
        (Some(1), "[+]"),
        (Some(2), fit_label),
        (None, scope_control),
    ];
    let control_width: u16 = controls
        .iter()
        .map(|(_, label)| Line::raw(*label).width() as u16)
        .sum();
    let mut x = area.right().saturating_sub(control_width).max(area.x);
    let legend = Rect::new(area.x, area.y, x.saturating_sub(area.x + 1), 1);
    let summary = match &app.selected {
        crate::explorer::Node::Route(index) => app.scope().routes.get(*index).map(|route| {
            let name = route["dst"].as_str().unwrap_or("default");
            Line::styled(format!("Route {name}"), theme::FOCUSED)
        }),
        _ => match app.topology_focus() {
            CanvasFocus::Overview => None,
            CanvasFocus::Namespace { .. } => app
                .canvas_scope_name()
                .map(|name| Line::styled(format!("Scope {name}"), theme::FOCUSED)),
            CanvasFocus::Host(name) => Some(Line::styled(format!("Host {name}"), theme::FOCUSED)),
            CanvasFocus::Group(name) => Some(Line::styled(format!("Group {name}"), theme::FOCUSED)),
        },
    };
    f.render_widget(
        summary.unwrap_or_else(|| diagram::legend(legend.width)),
        legend,
    );
    for (index, label) in controls {
        let line = Line::styled(label, theme::HEADING);
        let target = Rect::new(
            x,
            area.y,
            (line.width() as u16).min(area.right().saturating_sub(x)),
            1,
        );
        f.render_widget(line, target);
        if let Some(index) = index {
            app.hit.zoom_buttons[index] = target;
        } else if label == scope_control && !scope_control.is_empty() {
            app.hit.canvas_focus = target;
        }
        x = target.right();
    }
}

fn draw_explorer(f: &mut ratatui::Frame, app: &mut App, rows: Rect) {
    let index = app.pane_namespace(View::Explorer);
    let focus = app.pane_scope(View::Explorer).clone();
    if !focus.contains(&app.snapshot.scopes[index]) {
        f.render_widget(
            Line::styled("No namespaces in this scope", theme::MUTED),
            rows,
        );
        return;
    }
    app.hit.explorer = rows;
    let alternate;
    let (entries, selected) = if index == app.ns {
        (&app.explorer, app.explorer_index())
    } else {
        alternate = crate::explorer::rows(
            &app.snapshot,
            &app.snapshot.scopes[index],
            &super::default_collapsed(),
            &app.folders.names,
            &focus,
        );
        (&alternate, 0)
    };
    let lines = usize::from(rows.height);
    app.explorer_scroll = app.explorer_scroll.min(entries.len().saturating_sub(lines));
    if selected < app.explorer_scroll {
        app.explorer_scroll = selected;
    } else if lines > 0 && selected >= app.explorer_scroll + lines {
        app.explorer_scroll = selected + 1 - lines;
    }
    for (offset, row) in entries
        .iter()
        .skip(app.explorer_scroll)
        .take(lines)
        .enumerate()
    {
        let rect = Rect::new(rows.x, rows.y + offset as u16, rows.width, 1);
        let mut line = row.line.clone();
        if index == app.ns && !app.canvas_deselected && row.node == app.selected {
            f.render_widget(Block::default().style(theme::SELECTED), rect);
            line = line.style(theme::SELECTED);
        }
        f.render_widget(line, rect);
    }
}

fn draw_inspector(f: &mut ratatui::Frame, app: &mut App, viewport: Rect) {
    let index = app.pane_namespace(View::Inspector);
    let scope = app.pane_scope(View::Inspector);
    let (text, route_rows) =
        if app.canvas_deselected && index == app.ns && app.inspector_override.is_none() {
            (
                vec![Line::styled("Select a component to inspect", theme::MUTED)],
                Vec::new(),
            )
        } else {
            let details = if let CanvasFocus::Group(name) = scope {
                if index != app.ns || !scope.contains(app.scope()) {
                    crate::inspector::describe_in(
                        app,
                        &app.snapshot.scopes[index],
                        &crate::explorer::Node::NamespaceGroup(name.clone()),
                    )
                } else {
                    crate::inspector::describe(app)
                }
            } else if index == app.ns {
                crate::inspector::describe(app)
            } else {
                crate::inspector::describe_in(
                    app,
                    &app.snapshot.scopes[index],
                    &crate::explorer::Node::Namespace,
                )
            };
            (details.lines, details.route_rows)
        };
    let mut route_bounds = Vec::new();
    if !route_rows.is_empty() && viewport.width > 0 {
        let mut row = 0;
        let mut route_rows = route_rows.into_iter().peekable();
        for (index, line) in text.iter().enumerate() {
            let height = Paragraph::new(line.clone())
                .wrap(Wrap { trim: false })
                .line_count(viewport.width);
            if let Some((_, route)) = route_rows.next_if(|(line, _)| *line == index) {
                route_bounds.push((row, height, route));
            }
            row += height;
            if route_rows.peek().is_none() {
                break;
            }
        }
    }
    let body = Paragraph::new(text).wrap(Wrap { trim: false });
    let maximum = body
        .line_count(viewport.width)
        .saturating_sub(usize::from(viewport.height));
    app.scroll = app.scroll.min(maximum.min(u16::MAX as usize) as u16);
    let first = usize::from(app.scroll);
    let last = first + usize::from(viewport.height);
    for (row, height, route) in route_bounds {
        let start = row.max(first);
        let end = (row + height).min(last);
        if start < end {
            app.hit.inspector_routes.push((
                Rect::new(
                    viewport.x,
                    viewport.y + (start - first) as u16,
                    viewport.width,
                    (end - start) as u16,
                ),
                route,
            ));
        }
    }
    f.render_widget(body.scroll((app.scroll, 0)), viewport);
}

fn draw_output(f: &mut ratatui::Frame, app: &mut App, body: Rect) {
    let content = if app.output.is_empty() {
        Paragraph::new(Line::styled("No command output yet", theme::MUTED))
    } else {
        Paragraph::new(app.output.as_str())
    }
    .wrap(Wrap { trim: false });
    let limit = content
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    app.output_scroll = app.output_scroll.min(limit.min(u16::MAX as usize) as u16);
    f.render_widget(content.scroll((app.output_scroll, 0)), body);
}

fn operation_slots(area: Rect) -> [Rect; Verb::ALL.len()] {
    let width = area.width;
    let count = Verb::ALL.len() as u16;
    let columns = match width / 20 {
        6.. => 6,
        3..=5 => 3,
        2 => 2,
        _ => 1,
    };
    // Keep room for the topology and modal controls on short terminals.
    let tile_height = (area.height.saturating_sub(13) / (count / columns)).min(4);
    if width >= 20 && tile_height >= 3 {
        let gap = u16::from(width / columns >= 24);
        let tile_width = (width - gap * (columns - 1)) / columns;
        return std::array::from_fn(|index| {
            let index = index as u16;
            let x = index % columns * (tile_width + gap);
            let y = index / columns * tile_height;
            let width = if index % columns == columns - 1 {
                width - x
            } else {
                tile_width
            };
            Rect::new(x, y, width, tile_height)
        });
    }

    let (mut x, mut y) = (0u16, 0u16);
    Verb::ALL.map(|verb| {
        let length = (verb.label().len() as u16 + 4).min(width);
        if x > 0 && x.saturating_add(length) > width {
            x = 0;
            y += 1;
        }
        let slot = Rect::new(x, y, length, 1);
        x = x.saturating_add(length).saturating_add(2);
        slot
    })
}

fn operation_bar(
    f: &mut ratatui::Frame,
    app: &mut App,
    area: Rect,
    slots: [Rect; Verb::ALL.len()],
) {
    let active = match &app.mode {
        Mode::Actions(wizard) => Some(wizard.verb()),
        _ => None,
    };
    for (index, (verb, slot)) in Verb::ALL.into_iter().zip(slots).enumerate() {
        if slot.y >= area.height {
            break;
        }
        let bounds = Rect::new(area.x + slot.x, area.y + slot.y, slot.width, slot.height);
        let focused = active == Some(verb);
        let (icon, label, description) = verb.tile();
        let title = format!("[{}] {label}", verb.shortcut());
        if slot.height >= 3 {
            let heading = if focused {
                theme::FOCUSED
            } else {
                theme::HEADING
            };
            let caption = Line::styled(description, theme::MUTED);
            let padding =
                Padding::horizontal(u16::from(caption.width() + 4 <= usize::from(bounds.width)));
            let tile = if slot.height == 3 {
                let title = Line::styled(format!(" {icon} {title} "), heading);
                Paragraph::new(caption).block(panel(title, focused).padding(padding))
            } else {
                let title = Line::styled(format!("{icon} {title}"), heading);
                Paragraph::new(vec![title, caption]).block(panel("", focused).padding(padding))
            };
            f.render_widget(tile, bounds);
        } else {
            let style = if focused {
                theme::SELECTED
            } else {
                theme::HEADING
            };
            f.render_widget(Line::styled(title, style), bounds);
        }
        app.hit.operations[index] = bounds;
    }
}

fn native_command(
    frame: &mut ratatui::Frame,
    area: Rect,
    scope: &crate::model::Scope,
    text: &str,
    suggestions: (&[crate::completion::Candidate], usize),
) -> (Rect, Rect, Vec<(Rect, String)>) {
    let resolved = crate::system::command(scope, text);
    let argv = resolved.as_ref().map(shell_words::join);
    let width = area.width.saturating_sub(2).min(90);
    let pad = dialog_inset(width);
    let line = action_ui::command_line(argv.as_deref().unwrap_or(text), argv.is_ok())
        .block(panel(" Command ", false).padding(Padding::horizontal(pad)));
    let available = area.height.saturating_sub(2);
    let content_width = width.saturating_sub(2 + 2 * pad);
    let height = action_ui::preview_height(&line, content_width, available);
    let (choices, selected) = suggestions;
    let entries = choices.len().min(5) as u16;
    let hint = match (&argv, entries) {
        (_, 1..) => Span::styled(
            "↑↓ select · Tab/Shift+Tab cycle · Enter runs command",
            theme::MUTED,
        ),
        (Err(error), _) if !text.trim().is_empty() => {
            Span::styled(*error, Style::default().fg(theme::ERROR))
        }
        _ => Span::styled(
            "Tab/Shift+Tab complete commands, flags, and names",
            theme::MUTED,
        ),
    };
    let hint = Paragraph::new(Line::from(hint)).wrap(Wrap { trim: true });
    let hint_rows = hint.line_count(content_width).clamp(1, 2) as u16;
    let bare_height = 5 + hint_rows + height + entries;
    let gap = u16::from(available > bare_height);
    let block = center(area, width, bare_height + gap);
    let [modal, strip] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(height)]).areas(block);
    frame.render_widget(Clear, block);
    frame.render_widget(line, strip);

    let border = panel(" Native command ", true).padding(Padding::horizontal(pad));
    let body = border.inner(modal);
    frame.render_widget(border, modal);
    if body.height < 3 {
        return (Rect::default(), Rect::default(), Vec::new());
    }
    let [scope_row, input, help, _, controls] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(gap),
        Constraint::Length(1),
    ])
    .areas(body);
    frame.render_widget(
        Line::styled(format!("Scope · {}", scope.name), theme::MUTED),
        scope_row,
    );
    let input_line = Line::from(vec![
        Span::styled(": ", theme::FOCUSED),
        Span::raw(text),
        Span::styled("▏", theme::FOCUSED),
    ]);
    let scroll = input_line
        .width()
        .saturating_sub(usize::from(input.width))
        .min(u16::MAX as usize) as u16;
    frame.render_widget(Paragraph::new(input_line).scroll((0, scroll)), input);
    let info_rows = hint_rows.min(help.height);
    let [entries, info] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(info_rows)]).areas(help);
    let choices = crate::completion::menu(frame, entries, choices, selected);
    frame.render_widget(hint, info);
    let run = if argv.is_ok() {
        action_ui::button(frame, controls, 0, "[ Run · Enter ]")
    } else {
        Rect::default()
    };
    let cancel_x = if run.is_empty() { 0 } else { run.width + 2 };
    let cancel = action_ui::button(frame, controls, cancel_x, "[ Cancel · Esc ]");
    (run, cancel, choices)
}

pub(super) fn panel<'a>(title: impl Into<Line<'a>>, focused: bool) -> Block<'a> {
    Block::default()
        .title_top(title)
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(if focused { theme::FOCUS } else { theme::BORDER }))
}

pub(super) fn dialog_inset(width: u16) -> u16 {
    match width {
        28.. => 2,
        12.. => 1,
        _ => 0,
    }
}

fn navbar(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    let short = area.width < 82;
    let mode = if app.demo { " DEMO " } else { " ROOT " };
    let mut x = area.x;
    let scope = &app.scope().name;
    let available = area.width.saturating_sub(if short { 65 } else { 82 });
    let name: String = scope
        .chars()
        .take(usize::from(available.clamp(6, 24)))
        .collect();
    let scope = if scope.chars().count() > name.chars().count() {
        format!("{name}…")
    } else {
        name
    };
    let namespace = if app.scope().host {
        format!(" Host  {scope} ▾ ")
    } else if short {
        format!(" NS {scope} ▾ ")
    } else {
        format!(" Namespace  {scope}  ({}) ▾ ", app.snapshot.scopes.len())
    };
    toolbar_item(f, area, &mut x, mode, theme::MUTED);
    app.hit.namespace = toolbar_item(f, area, &mut x, &namespace, theme::HEADING);
    app.hit.config = toolbar_item(f, area, &mut x, " Config ", Style::default());
    app.hit.shortcuts = toolbar_item(f, area, &mut x, " Keys ▾ ", Style::default());
    app.hit.guides_button = toolbar_item(f, area, &mut x, " Guides ", Style::default());
    app.hit.command = toolbar_item(
        f,
        area,
        &mut x,
        if short { " : Cmd " } else { " Command " },
        Style::default(),
    );
    app.hit.layout = toolbar_item(f, area, &mut x, " Layout ▾ ", theme::HEADING);
    if area.height > 1 {
        f.render_widget(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(theme::BORDER)),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
}

fn toolbar_item(
    f: &mut ratatui::Frame,
    area: Rect,
    x: &mut u16,
    label: &str,
    style: Style,
) -> Rect {
    let line = Line::styled(label, style);
    let width = (line.width() as u16).min(area.right().saturating_sub(*x));
    let item = Rect::new(*x, area.y, width, area.height.min(1));
    f.render_widget(line, item);
    *x += width;
    item
}

fn dropdown(area: Rect, anchor: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let y = (anchor.bottom() + 1).min(area.bottom());
    Rect::new(
        anchor.x.min(area.right().saturating_sub(width)),
        y,
        width,
        height.min(area.bottom() - y),
    )
}

fn scope_dropdown(area: Rect, anchor: Rect, width: u16, height: u16) -> Rect {
    let below = dropdown(area, anchor, width, height);
    let above = anchor.y.saturating_sub(area.y);
    if below.height < height && above > below.height {
        let shown = above.min(height);
        Rect::new(below.x, anchor.y - shown, below.width, shown)
    } else {
        below
    }
}

fn pane_picker(
    f: &mut ratatui::Frame,
    app: &mut App,
    area: Rect,
    pane: usize,
    selected: usize,
    add: bool,
) {
    let views = app.pane_choices(add);
    let anchor = if add {
        app.hit.pane_add[pane]
    } else {
        app.hit.pane_titles[pane]
    };
    let rect = scope_dropdown(area, anchor, 29, views.len() as u16 + 2);
    let title = if add { " Add pane " } else { " Pane view " };
    let border = panel(title, true).padding(Padding::horizontal(u16::from(rect.width >= 14)));
    let rows = border.inner(rect);
    app.hit.popup_rows = rows;
    f.render_widget(Clear, rect);
    f.render_widget(border, rect);
    for (index, view) in views.into_iter().take(usize::from(rows.height)).enumerate() {
        let style = if index == selected {
            theme::SELECTED
        } else {
            Style::default()
        };
        let indicator = if app.workspace.views[pane] == view {
            "●"
        } else {
            " "
        };
        let bounds = Rect::new(rows.x, rows.y + index as u16, rows.width, 1);
        f.render_widget(
            Paragraph::new(format!("{indicator} {}", view.label())).style(style),
            bounds,
        );
    }
}

fn namespace_picker(f: &mut ratatui::Frame, app: &mut App, area: Rect) {
    let hosts = app.snapshot.scopes.iter().any(|scope| scope.host);
    let mut entries = vec![(
        None,
        if hosts {
            "All namespaces & hosts"
        } else {
            "All namespaces"
        }
        .to_string(),
        0,
        false,
    )];
    for group in crate::namespaces::hierarchy(&app.snapshot.scopes, &app.folders.names) {
        group.visit(0, &mut |entry, depth| {
            entries.push((
                Some(entry.choice()),
                entry.label.clone(),
                depth,
                !entry.children.is_empty(),
            ));
        });
    }
    let height = (entries.len() + 2).min(24) as u16;
    let rect = dropdown(area, app.hit.namespace, 46, height);
    let border = panel(
        if hosts {
            " Network namespaces & hosts "
        } else {
            " Network namespaces "
        },
        true,
    )
    .padding(Padding::horizontal(u16::from(rect.width >= 14)));
    let rows = border.inner(rect);
    let choice = app.picker_choice();
    let selected = entries
        .iter()
        .position(|(entry, ..)| *entry == choice)
        .unwrap_or(0);
    let first = offset(selected, rect.height);
    app.hit.popup_rows = rows;
    f.render_widget(Clear, rect);
    f.render_widget(border, rect);
    for (row, (entry, label, depth, has_children)) in entries
        .into_iter()
        .skip(first)
        .take(usize::from(rows.height))
        .enumerate()
    {
        let scope = match &entry {
            Some(crate::namespaces::Choice::Namespace(index)) => Some(&app.snapshot.scopes[*index]),
            _ => None,
        };
        let flag = match scope {
            Some(scope) if scope.current => "  process",
            Some(scope) if !scope.available => "  inaccessible",
            Some(scope) if scope.host => "  host",
            None if entry.is_some() => "  group",
            _ => "",
        };
        let active = entry == choice;
        let pointer = if active { "▸ " } else { "  " };
        let target = Rect::new(rows.x, rows.y + row as u16, rows.width, 1);
        let prefix = if depth == 0 {
            String::new()
        } else {
            format!("{}└─ ", "  ".repeat(depth - 1))
        };
        let folder = if has_children { "▾ " } else { "" };
        let mut line = Line::from(vec![
            Span::raw(format!("{pointer}{prefix}{folder}{label}")),
            Span::styled(
                flag,
                if scope.is_some_and(|scope| !scope.available) {
                    Style::default().fg(theme::WARNING)
                } else {
                    theme::MUTED
                },
            ),
        ]);
        if active {
            f.render_widget(Block::default().style(theme::SELECTED), target);
            line = line.style(theme::SELECTED);
        }
        app.hit.namespace_choices.push(entry);
        f.render_widget(line, target);
    }
}

fn shortcuts(f: &mut ratatui::Frame, app: &mut App, area: Rect, scroll: usize) {
    let sections: &[(&str, &[(&str, &str)])] = &[
        (
            "Topology",
            &[
                ("f", "Focus namespace or group"),
                ("Backspace", "Return to all namespaces"),
                ("Drag, Ctrl-wheel", "Pan or zoom at the pointer"),
                ("−, +, 0", "Zoom out, zoom in, or fit"),
                ("[, ], Home", "Select or locate a topology object"),
            ],
        ),
        (
            "Workspace",
            &[
                ("n, g", "Set shared scope or open the pane’s scope picker"),
                ("Space", "In a scope picker, toggle This pane only"),
                ("Tab / Shift+Tab", "Focus next or previous pane"),
                ("p, P, X", "Change view, add pane, or close pane"),
                ("L, Z", "Choose layout or maximize a pane"),
                ("Alt + arrows", "Move the nearest divider"),
                (
                    "Drag pane title",
                    "Drop on a title to swap or near an edge to dock",
                ),
                ("Shift + drag", "Swap anywhere on the target pane"),
                ("M", "Move focused pane with the keyboard"),
                ("Tab / Shift+Tab", "In Move, cycle target panes"),
                ("Arrows", "In Move, choose a docking edge"),
                (
                    "Space, Enter, Esc",
                    "In Move, choose swap, apply, or cancel",
                ),
                ("1, 2, 3, 4", "Namespace, routes, rules, command output"),
                ("j, r", "Toggle Inspector JSON or refresh inventory"),
            ],
        ),
        (
            "Actions and commands",
            &[
                ("c a s w d i", "Open a guided operation"),
                (":", "Open the native command bar"),
                (
                    "Tab / Shift+Tab",
                    "Cycle autocomplete suggestions forward or back",
                ),
                ("↑ / ↓", "Move between guided form fields"),
                ("Ctrl-U", "Clear the current field"),
                ("Enter, Esc", "Run the previewed command or go back"),
            ],
        ),
        (
            "Traffic",
            &[
                ("F6, F7", "Manual capture or automatic packet history"),
                ("F2, F3", "Start/pause capture or change sort order"),
                ("g, v", "Choose traffic scope or toggle selection"),
                ("/, F5", "Guided and advanced filters"),
                ("Ctrl-X", "Clear the guided filter form"),
                (
                    "Enter, Tab / Shift+Tab",
                    "Open packet details, switch Summary and Bytes",
                ),
                (
                    "↑↓, PgUp/PgDn",
                    "Scroll details or page through packet bytes",
                ),
                ("F4, e", "Export or archive from Traffic"),
            ],
        ),
        (
            "Guides and configuration",
            &[
                ("F1, t", "Open full-screen Guides"),
                ("p", "From full-screen Guides, open a Guides pane"),
                ("?, C", "Open shortcuts or theme settings"),
                ("Esc, q, Ctrl-C", "Close menu or exit"),
            ],
        ),
    ];
    let count = sections
        .iter()
        .map(|(_, keys)| keys.len() + 2)
        .sum::<usize>()
        - 1;
    let rect = dropdown(area, app.hit.shortcuts, 69, count as u16 + 4);
    let padding = Padding::new(
        dialog_inset(rect.width),
        dialog_inset(rect.width),
        u16::from(rect.height >= 9),
        u16::from(rect.height >= 9),
    );
    let border = panel(" Shortcuts ", true).padding(padding);
    let body = border.inner(rect);
    let key_width = (body.width / 3).clamp(12, 17) as usize;
    let mut lines = Vec::with_capacity(count);
    for (index, (title, section)) in sections.iter().enumerate() {
        if index > 0 {
            lines.push(Line::default());
        }
        lines.push(Line::styled(*title, theme::HEADING));
        lines.extend(section.iter().map(|(keys, meaning)| {
            Line::from(vec![
                Span::styled(format!("{keys:<key_width$}"), theme::FOCUSED),
                Span::raw("  "),
                Span::raw(*meaning),
            ])
        }));
    }
    app.hit.popup_rows = rect;
    let content = Paragraph::new(lines).wrap(Wrap { trim: false });
    app.hit.shortcuts_max_scroll = content
        .line_count(body.width)
        .saturating_sub(usize::from(body.height));
    app.hit.shortcuts_page = body.height.saturating_sub(1).max(1);
    f.render_widget(Clear, rect);
    f.render_widget(border, rect);
    f.render_widget(
        content.scroll((scroll.min(app.hit.shortcuts_max_scroll) as u16, 0)),
        body,
    );
}
