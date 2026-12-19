use crate::completion::{self, Candidate};
use crate::{
    actions::{Action, Form, Input, Operation, Resource, Verb, OPERATIONS},
    center,
    model::Scope,
    step, theme,
    ui::{dialog_inset, panel},
};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{block::Padding, Clear, Paragraph, Wrap},
    Frame,
};

enum Stage {
    Resources(Verb),
    Operations(Verb, Resource),
    Options(Form),
}

pub(super) struct Wizard {
    stage: Stage,
    cursor: usize,
    namespace_prefix: Option<String>,
    scope_filter: Option<crate::CanvasFocus>,
    all_links: bool,
    completion: completion::Cycle,
}

pub(super) enum Next {
    Stay,
    Close,
    Run(Vec<String>),
    CreateHost(Vec<String>),
    GroupEdit { name: String, create: bool },
    Output,
}

#[derive(Default)]
pub(super) struct HitAreas {
    columns: usize,
    rows: Vec<(Rect, usize)>,
    choices: Vec<(Rect, String)>,
    back: Rect,
    run: Rect,
    output: Rect,
}

impl Wizard {
    pub(super) fn new(verb: Verb) -> Self {
        Self {
            stage: Stage::Resources(verb),
            cursor: 0,
            namespace_prefix: None,
            scope_filter: None,
            all_links: false,
            completion: completion::Cycle::default(),
        }
    }

    pub(super) fn in_group(mut self, name: Option<&str>) -> Self {
        self.namespace_prefix = name.map(|name| format!("{name}."));
        self
    }

    pub(super) fn scoped(mut self, filter: crate::CanvasFocus, all_links: bool) -> Self {
        self.scope_filter = Some(filter);
        self.all_links = all_links;
        self
    }

    fn scopes<'a>(&self, scopes: &'a [Scope]) -> Vec<&'a Scope> {
        if matches!(self.scope_filter, Some(crate::CanvasFocus::Host(_)))
            && matches!(&self.stage, Stage::Options(form) if form.action == Action::CreateVeth)
        {
            return scopes.iter().collect();
        }
        scopes
            .iter()
            .filter(|scope| {
                self.scope_filter
                    .as_ref()
                    .is_none_or(|filter| filter.contains(scope))
            })
            .collect()
    }

    pub(super) fn verb(&self) -> Verb {
        match &self.stage {
            Stage::Resources(verb) | Stage::Operations(verb, _) => *verb,
            Stage::Options(form) => form.action.operation().verb,
        }
    }

    pub(super) fn configuring(&self) -> bool {
        matches!(self.stage, Stage::Options(_))
    }

    fn needs_group_leaf(&self, form: &Form) -> bool {
        matches!(
            form.action,
            Action::CreateNamespace | Action::CreateHost | Action::CreateGroup
        ) && self.namespace_prefix.as_deref().is_some_and(|prefix| {
            !form.values[0].trim().starts_with(prefix)
                || form.values[0].trim().len() == prefix.len()
        })
    }

    fn activate(&mut self, scope: &Scope, scopes: &[&Scope], link: &str) -> Next {
        match self.stage {
            Stage::Resources(verb) => {
                self.stage = Stage::Operations(verb, resources(verb)[self.cursor]);
                self.cursor = 0;
            }
            Stage::Operations(verb, resource) => {
                let mut form =
                    Form::new(operations(verb, resource)[self.cursor].action, scope, link);
                form.all_links = self.all_links;
                form.validate_links = self.scope_filter.is_some();
                if self.all_links {
                    for (field, value) in form.fields.iter().zip(form.values.iter_mut()) {
                        if matches!(field.input, Input::Interface | Input::Bridge)
                            && !value.is_empty()
                        {
                            *value = format!("{}::{}", scope.name, value);
                        }
                    }
                }
                if matches!(
                    form.action,
                    Action::CreateNamespace | Action::CreateHost | Action::CreateGroup
                ) {
                    if let Some(prefix) = &self.namespace_prefix {
                        form.values[0].clone_from(prefix);
                    }
                }
                self.stage = Stage::Options(form);
            }
            Stage::Options(ref form) => {
                if self.needs_group_leaf(form) {
                    return Next::Stay;
                }
                if let Some(edit) = form.group_edit() {
                    return match edit {
                        Ok((name, create)) => Next::GroupEdit {
                            name: name.into(),
                            create,
                        },
                        Err(_) => Next::Stay,
                    };
                }
                if let Ok(args) = form.build_in(scope, scopes) {
                    return if form.action == Action::CreateHost {
                        Next::CreateHost(args)
                    } else {
                        Next::Run(args)
                    };
                }
            }
        }
        Next::Stay
    }

    fn back(&mut self) -> Next {
        self.completion.reset();
        (self.stage, self.cursor) = match &self.stage {
            Stage::Resources(_) => return Next::Close,
            Stage::Operations(verb, resource) => (
                Stage::Resources(*verb),
                resources(*verb)
                    .iter()
                    .position(|item| item == resource)
                    .unwrap_or(0),
            ),
            Stage::Options(form) => {
                let entry = form.action.operation();
                let cursor = operations(entry.verb, entry.resource)
                    .iter()
                    .position(|item| item.action == entry.action)
                    .unwrap_or(0);
                (Stage::Operations(entry.verb, entry.resource), cursor)
            }
        };
        Next::Stay
    }

    pub(super) fn key(
        &mut self,
        key: KeyEvent,
        hits: &HitAreas,
        scope: &Scope,
        scopes: &[Scope],
        link: &str,
    ) -> Next {
        let filtered = self.scopes(scopes);
        let scopes = filtered.as_slice();
        let link = if scopes.iter().any(|s| s.name == scope.name) {
            link
        } else {
            ""
        };
        let scope = scopes
            .iter()
            .find(|s| s.name == scope.name)
            .or_else(|| scopes.first())
            .copied()
            .unwrap_or(scope);
        if key.code == KeyCode::Esc {
            return self.back();
        }
        if matches!(self.stage, Stage::Resources(_)) && key.code == KeyCode::Char('4') {
            return Next::Output;
        }
        if key.code == KeyCode::Enter && key.kind == KeyEventKind::Press {
            return self.activate(scope, scopes, link);
        }
        if let Stage::Options(form) = &mut self.stage {
            let length = form.fields.len();
            let explicit = key.code == KeyCode::Null
                || (key.code == KeyCode::Char(' ')
                    && key.modifiers.contains(KeyModifiers::CONTROL));
            if explicit || matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
                let suggestions = form_suggestions(form, scope, scopes, explicit);
                if let Some(value) = form.values.get_mut(form.field) {
                    let reverse = key.code == KeyCode::BackTab;
                    let next = if self.completion.active(value).is_none() {
                        suggestions
                            .iter()
                            .position(|candidate| candidate.value == *value)
                            .map(|index| crate::cycle_index(index, reverse, suggestions.len()))
                    } else {
                        None
                    };
                    self.completion
                        .apply_at(value, next, reverse, |_| suggestions);
                }
                return Next::Stay;
            }
            self.completion.reset();
            match key.code {
                KeyCode::Down => form.field = step(form.field, 1, length),
                KeyCode::Up => form.field = step(form.field, -1, length),
                KeyCode::Left => cycle(form, scope, scopes, -1),
                KeyCode::Right => cycle(form, scope, scopes, 1),
                KeyCode::Backspace => {
                    if let Some(text) = form.text_input() {
                        text.pop();
                    }
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(text) = form.text_input() {
                        text.clear();
                    }
                }
                KeyCode::Char(character) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if let Some(text) = form.text_input() {
                        text.push(character);
                    } else if character == ' ' {
                        cycle(form, scope, scopes, 1);
                    }
                }
                _ => {}
            }
            return Next::Stay;
        }
        if key.code == KeyCode::Backspace {
            return self.back();
        }
        if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) {
            self.cursor =
                crate::cycle_index(self.cursor, key.code == KeyCode::BackTab, self.item_count());
            return Next::Stay;
        }
        let columns = hits.columns.max(1) as i32;
        let delta = match key.code {
            KeyCode::Down => columns,
            KeyCode::Up => -columns,
            KeyCode::Right => 1,
            KeyCode::Left => -1,
            _ => 0,
        };
        self.cursor = step(self.cursor, delta, self.item_count());
        Next::Stay
    }

    pub(super) fn mouse(
        &mut self,
        input: (Position, bool, i32),
        hits: &HitAreas,
        scope: &Scope,
        scopes: &[Scope],
        link: &str,
    ) -> Next {
        let filtered = self.scopes(scopes);
        let scopes = filtered.as_slice();
        let link = if scopes.iter().any(|s| s.name == scope.name) {
            link
        } else {
            ""
        };
        let scope = scopes
            .iter()
            .find(|s| s.name == scope.name)
            .or_else(|| scopes.first())
            .copied()
            .unwrap_or(scope);
        let (position, down, wheel) = input;
        if !down {
            if wheel != 0 {
                if let Stage::Options(form) = &mut self.stage {
                    form.field = step(form.field, wheel, form.fields.len());
                } else {
                    self.cursor = step(self.cursor, wheel, self.item_count());
                }
            }
            return Next::Stay;
        }
        if hits.back.contains(position) {
            return self.back();
        }
        if hits.run.contains(position) {
            return self.activate(scope, scopes, link);
        }
        if hits.output.contains(position) {
            return Next::Output;
        }
        if let Some((_, value)) = hits
            .choices
            .iter()
            .find(|(area, _)| area.contains(position))
        {
            if let Stage::Options(form) = &mut self.stage {
                form.values[form.field].clone_from(value);
                self.completion.reset();
            }
        } else if let Some((_, index)) = hits.rows.iter().find(|(area, _)| area.contains(position))
        {
            if let Stage::Options(form) = &mut self.stage {
                form.field = *index;
                self.completion.reset();
            } else {
                self.cursor = *index;
                return self.activate(scope, scopes, link);
            }
        }
        Next::Stay
    }

    pub(super) fn text_input(&mut self) -> Option<&mut String> {
        match &mut self.stage {
            Stage::Options(form) => form.text_input(),
            _ => None,
        }
    }

    fn item_count(&self) -> usize {
        match self.stage {
            Stage::Resources(verb) => resources(verb).len(),
            Stage::Operations(verb, resource) => operations(verb, resource).len(),
            Stage::Options(ref form) => form.fields.len(),
        }
    }
}

fn form_suggestions(
    form: &Form,
    scope: &Scope,
    scopes: &[&Scope],
    explicit: bool,
) -> Vec<Candidate> {
    let Some(field) = form.fields.get(form.field) else {
        return Vec::new();
    };
    let prefix = &form.values[form.field];
    let namespace = form
        .fields
        .iter()
        .zip(&form.values)
        .filter(|(field, _)| matches!(field.input, Input::Interface | Input::Bridge))
        .find_map(|(_, value)| {
            value
                .rsplit_once("::")
                .and_then(|(name, _)| scopes.iter().copied().find(|scope| scope.name == name))
        })
        .unwrap_or(scope);
    let choices = form.choices_in(scope, scopes);
    if !choices.is_empty() {
        let exact = choices.iter().any(|(value, _)| value == prefix);
        return choices
            .into_iter()
            .filter(|(value, label)| {
                exact || value.starts_with(prefix) || label.starts_with(prefix)
            })
            .map(|(value, label)| Candidate { value, label })
            .collect();
    }
    let scoped = || std::iter::once(namespace);
    let values = match field.label {
        "CIDR address" if form.action == Action::DeleteAddress => {
            let device = form.values[1]
                .rsplit_once("::")
                .map_or(form.values[1].as_str(), |(_, link)| link);
            namespace
                .links
                .iter()
                .filter(|link| device.is_empty() || link.name == device)
                .flat_map(|link| link.addresses.iter().cloned())
                .collect()
        }
        "CIDR address" => completion::addresses(scoped(), true),
        "Gateway · optional" => namespace
            .routes
            .iter()
            .filter_map(|route| route["gateway"].as_str().map(str::to_owned))
            .collect(),
        "Priority" => namespace
            .rules
            .iter()
            .filter_map(|rule| rule["priority"].as_u64().map(|n| n.to_string()))
            .chain(["100".into(), "1000".into()])
            .collect(),
        "Metric · optional" => namespace
            .routes
            .iter()
            .filter_map(|route| route["metric"].as_u64().map(|n| n.to_string()))
            .chain(["100".into(), "1000".into()])
            .collect(),
        "VLAN ID" => namespace
            .links
            .iter()
            .filter_map(|link| {
                link.raw["linkinfo"]["info_data"]["id"]
                    .as_u64()
                    .map(|n| n.to_string())
            })
            .chain(["10".into(), "20".into(), "100".into()])
            .collect(),
        "Packet count" => (1..=10).map(|n| n.to_string()).collect(),
        "MTU bytes" => namespace
            .links
            .iter()
            .filter_map(|link| link.raw["mtu"].as_u64().map(|mtu| mtu.to_string()))
            .chain(["1500".into(), "9000".into()])
            .collect(),
        "Alias" => namespace
            .links
            .iter()
            .filter_map(|link| link.alias.clone())
            .chain(["uplink", "internal", "peer"].map(String::from))
            .collect(),
        "Interface name" | "Endpoint name" | "Peer name" | "New name" => {
            let stem = match form.action {
                Action::CreateBridge => "br",
                Action::CreateVlan => "vlan",
                Action::CreateDummy => "dummy",
                _ => "veth",
            };
            let stem = if prefix.is_empty() || prefix.ends_with(|ch: char| ch.is_ascii_digit()) {
                stem
            } else {
                prefix
            };
            (0..8)
                .map(|n| format!("{stem}{n}"))
                .filter(|name| {
                    name.len() <= 15
                        && scopes
                            .iter()
                            .all(|scope| scope.links.iter().all(|link| link.name != *name))
                })
                .collect()
        }
        "Namespace name" | "Group name" | "Host name" => {
            let stem = if prefix.is_empty() {
                if form.action == Action::CreateHost {
                    "host"
                } else {
                    "lab"
                }
            } else {
                prefix
            };
            (1..=5)
                .map(|n| format!("{stem}{n}"))
                .filter(|name| scopes.iter().all(|scope| scope.name != *name))
                .collect()
        }
        "Source · optional" => completion::addresses(scoped(), false),
        "Table" | "Table · optional" => completion::routing_tables(scoped()),
        "Source selector" | "Destination selector" => {
            let mut addresses = completion::addresses(scoped(), true);
            addresses.push("all".into());
            addresses
        }
        "Destination" if matches!(form.action, Action::Ping | Action::RouteLookup) => {
            completion::addresses(scopes.iter().copied(), false)
        }
        "Destination" => {
            let mut routes: Vec<_> = namespace
                .routes
                .iter()
                .filter_map(|route| route["dst"].as_str().map(str::to_owned))
                .collect();
            routes.push("default".into());
            routes
        }
        _ => Vec::new(),
    };
    completion::candidates(
        if explicit && values.contains(prefix) {
            ""
        } else {
            prefix
        },
        values,
        str::to_owned,
    )
}

fn cycle(form: &mut Form, scope: &Scope, scopes: &[&Scope], direction: i32) {
    let choices = form.choices_in(scope, scopes);
    if choices.is_empty() {
        return;
    }
    let value = &mut form.values[form.field];
    let index = match choices.iter().position(|(choice, _)| choice == value) {
        Some(index) => (index as i32 + direction).rem_euclid(choices.len() as i32) as usize,
        None if direction < 0 => choices.len() - 1,
        None => 0,
    };
    value.clone_from(&choices[index].0);
}

fn resources(verb: Verb) -> Vec<Resource> {
    let mut items = Vec::new();
    for entry in OPERATIONS.iter().filter(|entry| entry.verb == verb) {
        if !items.contains(&entry.resource) {
            items.push(entry.resource);
        }
    }
    items
}

fn operations(verb: Verb, resource: Resource) -> Vec<&'static Operation> {
    OPERATIONS
        .iter()
        .filter(|entry| entry.verb == verb && entry.resource == resource)
        .collect()
}

pub(super) fn render(
    frame: &mut Frame,
    area: Rect,
    wizard: &Wizard,
    scope: &Scope,
    scopes: &[Scope],
    has_output: bool,
) -> HitAreas {
    let filtered = wizard.scopes(scopes);
    let scopes = filtered.as_slice();
    let scope = scopes
        .iter()
        .find(|s| s.name == scope.name)
        .or_else(|| scopes.first())
        .copied()
        .unwrap_or(scope);
    let mut hits = HitAreas::default();
    let preview = match &wizard.stage {
        Stage::Options(form) => Some(if let Some(edit) = form.group_edit() {
            let name = form.values[0].trim();
            let name = if name.is_empty() {
                "‹group name›"
            } else {
                name
            };
            (
                format!("{} {name}", form.action.operation().title),
                edit.err(),
                true,
            )
        } else {
            let (command, mut error) = form.preview_in(scope, scopes);
            if wizard.needs_group_leaf(form) {
                error = Some("Enter a name inside the scoped group".into());
            }
            (command, error, false)
        }),
        _ => None,
    };
    let width = area.width.saturating_sub(2).min(100);
    let available = area.height.saturating_sub(2);
    let pad_x = dialog_inset(width) + u16::from(width >= 72);
    let content_width = width.saturating_sub(2 + 2 * pad_x);
    let command = preview.as_ref().map(|(line, error, group)| {
        let padding = Padding::horizontal(pad_x);
        if *group {
            Paragraph::new(Line::styled(line.as_str(), theme::HEADING))
                .wrap(Wrap { trim: false })
                .block(panel(" Namespace group ", error.is_none()).padding(padding))
        } else {
            command_line(line, error.is_none()).block(panel(" Command ", false).padding(padding))
        }
    });
    let command_height = command
        .as_ref()
        .map_or(0, |line| preview_height(line, content_width, available));
    let context = match &wizard.stage {
        Stage::Options(form) => format!("{}   ·   {}", scope.name, form.action.operation().help),
        Stage::Operations(_, _) => "Select the action to configure".into(),
        Stage::Resources(_) => "Choose the type of resource".into(),
    };
    let context = Paragraph::new(context)
        .wrap(Wrap { trim: true })
        .style(theme::MUTED);
    let context_height = context.line_count(content_width).clamp(1, 2) as u16;
    let (suggestions, selected_suggestion) = match &wizard.stage {
        Stage::Options(form) => form
            .values
            .get(form.field)
            .map_or((Vec::new(), 0), |value| {
                let suggestions = wizard
                    .completion
                    .active(value)
                    .map(<[_]>::to_vec)
                    .unwrap_or_else(|| form_suggestions(form, scope, scopes, false));
                let selected = wizard
                    .completion
                    .selected(value)
                    .or_else(|| suggestions.iter().position(|choice| &choice.value == value))
                    .unwrap_or(0);
                (suggestions, selected)
            }),
        _ => (Vec::new(), 0),
    };
    let hint = if matches!(wizard.stage, Stage::Options(_)) {
        Some(Line::styled(
            "Tab / Shift+Tab cycle suggestions · ↑↓ change field",
            theme::MUTED,
        ))
    } else {
        None
    };
    let error = preview.as_ref().and_then(|(_, error, _)| error.as_deref());
    let controls_height = 1 + u16::from(hint.is_some()) + u16::from(error.is_some());
    let (body_height, body_gaps) = match &wizard.stage {
        Stage::Resources(verb) => {
            let tiles: Vec<_> = resources(*verb).into_iter().map(Resource::tile).collect();
            let (columns, tile_height) = grid_size(content_width, &tiles);
            let rows = tiles.len().div_ceil(columns) as u16;
            (rows * tile_height, rows.saturating_sub(1))
        }
        Stage::Operations(verb, resource) => {
            let count = operations(*verb, *resource).len() as u16;
            (2 * count + count.saturating_sub(1), 0)
        }
        Stage::Options(form) => {
            let fields = form.fields.len() as u16;
            let choices_height = suggestions.len().min(5) as u16;
            let help_height = u16::from(fields > 0);
            (
                fields + choices_height + help_height,
                fields.saturating_sub(1) + help_height + u16::from(choices_height > 0),
            )
        }
    };
    let bare_height = 2 + context_height + body_height + controls_height + command_height;
    let spare = available.saturating_sub(bare_height);
    let section_gaps = spare.min(3 + u16::from(command_height > 0));
    let space_body = spare - section_gaps >= body_gaps;
    let block = center(
        area,
        width,
        bare_height + section_gaps + if space_body { body_gaps } else { 0 },
    );
    let [modal, _, strip] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(u16::from(section_gaps >= 3 && command_height > 0)),
        Constraint::Length(command_height),
    ])
    .areas(block);
    frame.render_widget(Clear, block);
    if let Some(command) = command {
        frame.render_widget(command, strip);
    }
    let label = match wizard.stage {
        Stage::Resources(verb) => format!("{} / 1  Resource", verb.label()),
        Stage::Operations(verb, resource) => {
            format!("{} / {} / 2  Action", verb.label(), resource.tile().1)
        }
        Stage::Options(ref form) => format!("{} / 3  Options", form.action.operation().title),
    };
    let top = u16::from(section_gaps >= if command_height > 0 { 4 } else { 3 });
    let frame_block =
        panel(format!(" Actions  ·  {label} "), true).padding(Padding::new(pad_x, pad_x, top, 0));
    let inner = frame_block.inner(modal);
    frame.render_widget(frame_block, modal);
    if inner.width < 3 || inner.height < 2 {
        return hits;
    }
    let footer_height =
        controls_height.min(inner.height.saturating_sub(u16::from(body_height > 0)));
    let header_height = context_height.min(
        inner
            .height
            .saturating_sub(footer_height + u16::from(body_height > 0)),
    );
    let [header, _, body, _, footer] = Layout::vertical([
        Constraint::Length(header_height),
        Constraint::Length(u16::from(section_gaps >= 1)),
        Constraint::Min(0),
        Constraint::Length(u16::from(section_gaps >= 2)),
        Constraint::Length(footer_height),
    ])
    .areas(inner);
    frame.render_widget(context, header);
    match &wizard.stage {
        Stage::Resources(verb) => {
            let tiles = resources(*verb)
                .iter()
                .map(|resource| resource.tile())
                .collect::<Vec<_>>();
            grid(frame, body, &tiles, wizard.cursor, space_body, &mut hits);
        }
        Stage::Operations(verb, resource) => {
            let entries = operations(*verb, *resource);
            let stride = if body.height >= body_height { 3 } else { 2 };
            let visible = (body.height + stride - 2) / stride;
            for (index, entry) in entries
                .into_iter()
                .enumerate()
                .skip(window(wizard.cursor, usize::from(visible)))
            {
                let y = body.y + (hits.rows.len() as u16) * stride;
                if y >= body.bottom() {
                    break;
                }
                let row = Rect::new(body.x, y, body.width, 2.min(body.bottom() - y));
                hits.rows.push((row, index));
                frame.render_widget(
                    Paragraph::new(vec![
                        Line::styled(
                            format!(
                                "{} {}",
                                if wizard.cursor == index { "▸" } else { " " },
                                entry.title
                            ),
                            highlight(wizard.cursor == index),
                        ),
                        Line::styled(format!("  {}", entry.help), theme::MUTED),
                    ]),
                    row,
                );
            }
        }
        Stage::Options(form) => {
            options(
                frame,
                body,
                form,
                (&suggestions, selected_suggestion),
                space_body,
                &mut hits,
            );
        }
    }
    let back = if matches!(wizard.stage, Stage::Resources(_)) {
        "[ Close · Esc ]"
    } else {
        "[ Back · Esc ]"
    };
    hits.back = button(frame, footer, 0, back);
    if let Some((_, None, _)) = &preview {
        hits.run = button(frame, footer, hits.back.width + 2, "[ Run · Enter ]");
    } else if has_output && matches!(wizard.stage, Stage::Resources(_)) {
        hits.output = button(frame, footer, hits.back.width + 2, "[ Output · 4 ]");
    }
    if let Some(hint) = hint.filter(|_| footer.height > 1) {
        frame.render_widget(hint, Rect::new(footer.x, footer.y + 1, footer.width, 1));
    }
    if let Some(error) = error.filter(|_| footer.height > 2) {
        frame.render_widget(
            Line::styled(error, Style::default().fg(theme::ERROR)),
            Rect::new(footer.x, footer.y + 2, footer.width, 1),
        );
    }
    hits
}

fn grid_size(width: u16, tiles: &[(&str, &str, &str)]) -> (usize, u16) {
    let columns = if width >= 68 {
        3
    } else if width >= 37 {
        2
    } else {
        1
    };
    let (_, tile_width) = tile_columns(width, columns);
    let inset = tile_inset(tile_width);
    let wraps = tiles.iter().any(|(_, _, help)| {
        Line::raw(*help).width() + 2 + 2 * usize::from(inset) > usize::from(tile_width)
    });
    (columns, if wraps { 5 } else { 4 })
}

fn tile_inset(width: u16) -> u16 {
    u16::from(width >= 16)
}

fn tile_columns(width: u16, columns: usize) -> (u16, u16) {
    let columns = columns as u16;
    let gap = u16::from(width / columns >= 23);
    (gap, (width - gap * (columns - 1)) / columns)
}

fn grid(
    frame: &mut Frame,
    area: Rect,
    tiles: &[(&str, &str, &str)],
    selected: usize,
    spaced: bool,
    hits: &mut HitAreas,
) {
    let (columns, preferred) = grid_size(area.width, tiles);
    hits.columns = columns;
    let tile_height =
        if area.height < preferred || (area.height < preferred * 2 && tiles.len() > columns) {
            3.min(area.height.max(1))
        } else {
            preferred
        };
    let row_gap = u16::from(spaced);
    let stride = tile_height + row_gap;
    let shown = (area.height.saturating_add(row_gap) / stride).max(1).into();
    let first = window(selected / columns, shown) * columns;
    let (gap, width) = tile_columns(area.width, columns);
    let padding = Padding::horizontal(tile_inset(width));
    for (relative, (icon, title, help)) in tiles.iter().skip(first).enumerate() {
        let index = first + relative;
        let y = area.y + (relative / columns) as u16 * stride;
        if y >= area.bottom() {
            break;
        }
        let x = area.x + (relative % columns) as u16 * (width + gap);
        let tile = Rect::new(x, y, width, tile_height.min(area.bottom() - y));
        hits.rows.push((tile, index));
        let lines = vec![
            Line::styled(format!("{icon} {title}"), highlight(index == selected)),
            Line::styled(*help, theme::MUTED),
        ];
        frame.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: true })
                .block(panel("", index == selected).padding(padding)),
            tile,
        );
    }
}

fn options(
    frame: &mut Frame,
    area: Rect,
    form: &Form,
    suggestions: (&[Candidate], usize),
    spaced: bool,
    hits: &mut HitAreas,
) {
    let Some(active) = form.fields.get(form.field) else {
        return;
    };
    let (choices, selected) = suggestions;
    let has_help = area.height > if choices.is_empty() { 1 } else { 2 };
    let help_gap = u16::from(spaced && has_help);
    let choice_gap = u16::from(spaced && !choices.is_empty());
    let choice_rows = (choices.len().min(5) as u16).min(
        area.height
            .saturating_sub(1 + u16::from(has_help) + help_gap + choice_gap),
    );
    let fields_height = area
        .height
        .saturating_sub(u16::from(has_help) + choice_rows + help_gap + choice_gap);
    let max_label = form
        .fields
        .iter()
        .map(|field| Line::raw(field.label).width())
        .max()
        .unwrap_or(0);
    let label_width = ((max_label + 4) as u16).min(area.width * 2 / 5);
    let stride = 1 + u16::from(spaced);
    let visible = usize::from(fields_height.div_ceil(stride));
    let first = window(form.field, visible);
    for (offset, (index, field)) in form
        .fields
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .enumerate()
    {
        let y = area.y + offset as u16 * stride;
        let row = Rect::new(area.x, y, area.width, 1);
        hits.rows.push((row, index));
        let selected = form.field == index;
        let style = highlight(selected);
        let raw = form.values[index].as_str();
        let value = if let Input::Choice(items) = field.input {
            items
                .iter()
                .find_map(|(key, label)| (*key == raw).then_some(*label))
                .unwrap_or(raw)
        } else {
            raw
        };
        frame.render_widget(
            Line::styled(
                format!("{} {}", if selected { "▸" } else { " " }, field.label),
                style,
            ),
            Rect::new(area.x, y, label_width, 1),
        );
        let editor = Rect::new(area.x + label_width, y, area.width - label_width, 1);
        let text = field.input.is_text();
        let cursor = if selected && text { "▏" } else { "" };
        let label = if value.is_empty() && cursor.is_empty() {
            "—"
        } else {
            value
        };
        let line = Line::from(vec![
            Span::styled(if text { " " } else { "‹ " }, theme::MUTED),
            Span::styled(label, style),
            Span::styled(cursor, theme::FOCUSED),
            Span::styled(if text { "" } else { " ›" }, theme::MUTED),
        ]);
        let skip = if selected && text {
            line.width().saturating_sub(usize::from(editor.width)) as u16
        } else {
            0
        };
        frame.render_widget(Paragraph::new(line).scroll((0, skip)), editor);
    }

    if has_help {
        frame.render_widget(
            Line::styled(active.help, theme::MUTED),
            Rect::new(area.x, area.bottom() - 1, area.width, 1),
        );
    }

    let first_choice_row =
        area.y + (hits.rows.len() as u16 * stride).saturating_sub(stride - 1) + choice_gap;
    let menu = Rect::new(
        area.x + label_width,
        first_choice_row,
        area.width - label_width,
        choice_rows,
    );
    hits.choices = completion::menu(frame, menu, choices, selected);
}

fn window(selected: usize, height: usize) -> usize {
    selected.saturating_sub(height.saturating_sub(1))
}

pub(super) fn button(frame: &mut Frame, area: Rect, x: u16, label: &'static str) -> Rect {
    let line = Line::styled(label, theme::HEADING);
    let rect = Rect::new(
        area.x + x.min(area.width),
        area.y,
        (line.width() as u16).min(area.width.saturating_sub(x)),
        1,
    );
    frame.render_widget(line, rect);
    rect
}

fn highlight(active: bool) -> Style {
    if active {
        theme::FOCUSED
    } else {
        Style::default()
    }
}

pub(super) fn command_line(command: &str, valid: bool) -> Paragraph<'static> {
    let command = if command.is_empty() { "…" } else { command };
    let line = Line::from(vec![
        Span::styled("$ ", Style::default().fg(theme::FOCUS)),
        Span::styled(
            command.to_string(),
            if valid {
                Style::default()
            } else {
                theme::MUTED
            },
        ),
    ]);
    Paragraph::new(line)
        .wrap(Wrap { trim: false })
        .block(panel(" Command ", false))
}

pub(super) fn preview_height(line: &Paragraph, width: u16, available: u16) -> u16 {
    let height = line.line_count(width).clamp(3, 6) as u16;
    height.min(available.saturating_sub(5))
}

#[cfg(test)]
#[path = "action_ui_tests.rs"]
mod coverage;
