use crate::{
    explorer::Node,
    model::{Edge, Snapshot},
    namespaces::{self, Group},
    theme,
    traffic::Traffic,
};
use ratatui::{
    layout::{Position, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Clear, Paragraph},
    Frame,
};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    time::Instant,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Zoom(u16);

impl Default for Zoom {
    fn default() -> Self {
        Self(100)
    }
}

impl Zoom {
    pub fn percent(self) -> u16 {
        self.0
    }

    pub fn step(self, delta: i32) -> Self {
        Self((i32::from(self.0) + delta * 10).clamp(10, 100) as u16)
    }

    fn detail(self) -> Detail {
        match self.0 {
            90.. => Detail::Summary,
            50.. => Detail::Interfaces,
            30.. => Detail::Ports,
            _ => Detail::Outline,
        }
    }

    fn spacing(self) -> Spacing {
        // The maximum interpolates halfway between the previous 50% and 75% presets.
        let lerp = |min: u16, max: u16| min + ((max - min) * (self.0 - 10) + 45) / 90;
        Spacing {
            width: lerp(7, 20),
            title_limit: lerp(16, 32),
            inset: 1,
            padding: lerp(0, 1),
            pitch: lerp(1, 2),
            card_gap: lerp(1, 4),
            wire_gap: lerp(5, 9),
            lane_pitch: lerp(1, 2),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Detail {
    Outline,
    Ports,
    Interfaces,
    Summary,
}

#[derive(Clone, Copy)]
pub(super) enum ScopeView<'a> {
    All,
    Namespace(usize),
    Group(&'a str),
}

struct Spacing {
    width: u16,
    title_limit: u16,
    inset: u16,
    padding: u16,
    pitch: u16,
    card_gap: u16,
    wire_gap: u16,
    lane_pitch: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Camera {
    pub x: i32,
    pub y: i32,
}

impl Camera {
    pub fn world_at(self, area: Rect, point: Position) -> (i32, i32) {
        (
            self.x + i32::from(point.x) - i32::from(area.x),
            self.y + i32::from(point.y) - i32::from(area.y),
        )
    }
}

#[derive(Clone, Copy)]
pub(super) enum ZoomAction {
    Out,
    In,
    Fit,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub scope: usize,
    pub node: Node,
}

impl Target {
    pub fn new(scope: usize, node: Node) -> Self {
        Self { scope, node }
    }
}

#[derive(Default)]
pub(super) struct Hits {
    areas: Vec<(Rect, usize)>,
}

impl Hits {
    pub fn at(&self, position: Position) -> Option<usize> {
        self.areas
            .iter()
            .rev()
            .find_map(|(area, target)| area.contains(position).then_some(*target))
    }
}

struct Card {
    bounds: Rect,
    label: String,
    target: usize,
    links: Vec<usize>,
    stack: bool,
}

#[derive(Clone, Copy)]
struct Port {
    scope: usize,
    column: usize,
    card: usize,
    y: u16,
}

struct Wire {
    path: [Position; 4],
    target: usize,
}

impl Wire {
    fn point_at(&self, progress: f32) -> Position {
        let distance =
            |a: Position, b: Position| u32::from(a.x.abs_diff(b.x)) + u32::from(a.y.abs_diff(b.y));
        let length = self
            .path
            .windows(2)
            .map(|pair| distance(pair[0], pair[1]))
            .sum::<u32>();
        let mut remaining = (length as f32 * progress) as u32;
        for pair in self.path.windows(2) {
            let [a, b] = [pair[0], pair[1]];
            let segment = distance(a, b);
            if remaining <= segment {
                let axis = |from, to| {
                    if from == to {
                        from
                    } else if from < to {
                        from + remaining as u16
                    } else {
                        from - remaining as u16
                    }
                };
                return Position::new(axis(a.x, b.x), axis(a.y, b.y));
            }
            remaining -= segment;
        }
        self.path[3]
    }
}

pub(super) struct Diagram {
    pub zoom: Zoom,
    spacing: Spacing,
    cards: Vec<Card>,
    wires: Vec<Wire>,
    targets: Vec<(Position, Target)>,
    connected_ports: HashSet<(usize, u16, bool)>,
    width: u16,
    height: u16,
}

struct Layout<'a> {
    diagram: Diagram,
    snapshot: &'a Snapshot,
    ports: HashMap<(&'a str, &'a str), Port>,
    connected: HashSet<(&'a str, &'a str)>,
    indent: u16,
    scoped: bool,
}

impl Layout<'_> {
    fn group(&mut self, group: &Group, column: usize, y: u16, depth: u16, w: u16) -> u16 {
        let spacing = &self.diagram.spacing;
        let x = depth * self.indent;
        let detail = self.diagram.zoom.detail();
        let stack = detail == Detail::Summary && self.scoped && group.scope.is_some();
        let top = 1 + spacing.padding;
        let stack_gap = u16::from(stack);
        let base = 1 + top * 2 + stack_gap;
        let available = u16::MAX - y;
        if available < base {
            return y;
        }
        let scope = group.scope.map(|id| &self.snapshot.scopes[id]);
        let links: Vec<_> = scope
            .into_iter()
            .flat_map(|scope| scope.links.iter().enumerate())
            .filter(|(_, link)| {
                if scope.is_some_and(|scope| scope.host) && !self.scoped && link.kind == "loopback"
                {
                    return false;
                }
                detail > Detail::Outline
                    || self
                        .connected
                        .contains(&(group.name.as_str(), link.name.as_str()))
            })
            .take(usize::from(1 + (available - base) / spacing.pitch))
            .collect();
        let rows = links.len() as u16;
        let node = if scope.is_some() {
            Node::Namespace
        } else {
            Node::NamespaceGroup(group.name.clone())
        };
        let target = self.diagram.targets.len();
        self.diagram.targets.push((
            Position::new(x + w / 2, y),
            Target::new(group.scope.unwrap_or(usize::MAX), node),
        ));
        let index = self.diagram.cards.len();
        let own_height = if rows == 0 {
            if stack {
                3 + spacing.padding
            } else if group.children.is_empty() {
                3
            } else {
                2 + spacing.padding
            }
        } else {
            base + rows.saturating_sub(1) * spacing.pitch
        };
        self.diagram.cards.push(Card {
            bounds: Rect::new(x, y, w, own_height),
            label: group.label.clone(),
            target,
            links: if detail > Detail::Outline {
                links.iter().map(|(index, _)| *index).collect()
            } else {
                Vec::new()
            },
            stack,
        });
        if let (Some(scope_index), Some(scope)) = (group.scope, scope) {
            for (row, (_, link)) in links.into_iter().enumerate() {
                let y = y + top + stack_gap + row as u16 * spacing.pitch;
                if detail > Detail::Outline {
                    self.diagram.targets.push((
                        Position::new(x + w / 2, y),
                        Target::new(scope_index, Node::Link(link.name.clone())),
                    ));
                }
                self.ports.insert(
                    (&scope.name, &link.name),
                    Port {
                        scope: scope_index,
                        column,
                        card: index,
                        y,
                    },
                );
            }
        }
        if let Some(scope) = group.scope.filter(|_| stack) {
            for (index, node) in [Node::Addresses, Node::Routes, Node::Rules]
                .into_iter()
                .enumerate()
            {
                let cell = Self::stack_cell(Rect::new(x, y, w, own_height), index);
                self.diagram.targets.push((
                    Position::new(cell.x + cell.width / 2, cell.y),
                    Target::new(scope, node),
                ));
            }
        }
        let sibling_gap = u16::from(spacing.padding > 0);
        let mut bottom = y + own_height;
        for (index, child) in group.children.iter().enumerate() {
            // Keep the first child close to the parent contents, while retaining
            // the normal gap between sibling cards.
            let gap = if index == 0 { 0 } else { sibling_gap };
            let start = bottom.saturating_add(gap);
            let end = self.group(child, column, start, depth + 1, w - 2 * self.indent);
            if end == start {
                break;
            }
            bottom = end;
        }
        if bottom > y + own_height {
            bottom = bottom.saturating_add(1);
        }
        self.diagram.cards[index].bounds.height = bottom - y;
        bottom
    }

    fn stack_cell(bounds: Rect, index: usize) -> Rect {
        let inner = bounds.width - 2;
        let start = index as u16 * inner / 3;
        let end = (index as u16 + 1) * inner / 3;
        Rect::new(bounds.x + 1 + start, bounds.y + 1, end - start, 1)
    }

    fn wire(&mut self, card_columns: &[usize]) {
        let mut lanes: [Vec<u16>; 3] = Default::default();
        let mut connections: Vec<_> = self
            .snapshot
            .edges
            .iter()
            .filter_map(|edge| {
                let a = *self.ports.get(&(edge.a_scope.as_str(), edge.a.as_str()))?;
                let b = *self.ports.get(&(edge.b_scope.as_str(), edge.b.as_str()))?;
                Some((a, b, edge))
            })
            .collect();
        connections.sort_by_key(|(a, b, _)| (a.y.min(b.y), a.y.max(b.y)));
        let routed: Vec<_> = connections
            .into_iter()
            .map(|(a, b, edge)| {
                // Same-column links use an outside channel. Cross-column links use the middle.
                let channel = if a.column == b.column {
                    a.column * 2
                } else {
                    1
                };
                let tracks = &mut lanes[channel];
                let start = a.y.min(b.y);
                let end = a.y.max(b.y);
                let track = tracks
                    .iter()
                    .position(|last| *last < start)
                    .unwrap_or(tracks.len());
                if track == tracks.len() {
                    tracks.push(end);
                } else {
                    tracks[track] = end;
                }
                (a, b, edge, channel, track)
            })
            .collect();
        let spacing = &self.diagram.spacing;
        let lane_width = |channel: usize| {
            u16::try_from(lanes[channel].len())
                .unwrap_or(u16::MAX)
                .saturating_mul(spacing.lane_pitch)
                .saturating_add(3)
                .min(8000)
        };
        let left = if lanes[0].is_empty() {
            0
        } else {
            lane_width(0)
        };
        let mut widths = [0, 0];
        for (card, &column) in self.diagram.cards.iter().zip(card_columns) {
            widths[column] = widths[column].max(card.bounds.right());
        }
        let middle = lane_width(1).max(spacing.wire_gap);
        let right = left + widths[0] + middle;
        let offsets = [left, right];
        let ends = [left + widths[0], right + widths[1]];
        for (card, column) in self
            .diagram
            .cards
            .iter_mut()
            .zip(card_columns.iter().copied())
        {
            let x = offsets[column];
            card.bounds.x += x;
            for (point, _) in self
                .diagram
                .targets
                .iter_mut()
                .skip(card.target)
                .take(card.links.len() + 1 + if card.stack { 3 } else { 0 })
            {
                point.x += x;
            }
        }
        self.diagram.width = if card_columns.contains(&1) {
            ends[1]
                + if lanes[2].is_empty() {
                    0
                } else {
                    lane_width(2)
                }
        } else {
            ends[0]
        };

        for (a, b, edge, channel, track) in routed {
            let offset = 2 + (track as u16).saturating_mul(spacing.lane_pitch).min(7997);
            let lane = match channel {
                0 => left.saturating_sub(offset),
                1 => (ends[0] + offset).min(right - 2),
                _ => ends[1] + offset,
            };
            let mut port_at = |port: Port| {
                let bounds = self.diagram.cards[port.card].bounds;
                let exits_right = lane >= bounds.right();
                self.diagram
                    .connected_ports
                    .insert((port.card, port.y, exits_right));
                let x = if exits_right {
                    bounds.right()
                } else {
                    bounds.x.saturating_sub(1)
                };
                Position::new(x, port.y)
            };
            let start = port_at(a);
            let end = port_at(b);
            let target = self.diagram.targets.len();
            self.diagram.targets.push((
                Position::new(lane, a.y.min(b.y) + a.y.abs_diff(b.y) / 2),
                Target::new(a.scope, Node::Connection(edge.clone())),
            ));
            let path = [
                start,
                Position::new(lane, a.y),
                Position::new(lane, b.y),
                end,
            ];
            self.diagram.wires.push(Wire { path, target });
        }
    }
}

fn arrange_groups<'a>(snapshot: &Snapshot, roots: &'a [Group]) -> [Vec<&'a Group>; 2] {
    let mut columns = [Vec::new(), Vec::new()];
    let mut load = [0usize; 2];
    let mut locations = HashMap::new();
    for group in roots {
        let column = usize::from(load[1] < load[0]);
        let row = columns[column].len();
        columns[column].push(group);
        group.visit(0, &mut |entry, _| {
            load[column] += 1;
            if let Some(index) = entry.scope {
                let scope = &snapshot.scopes[index];
                load[column] += scope.links.len().max(1);
                locations.insert(scope.name.as_str(), (column, row));
            }
        });
    }
    let mut neighbors = vec![(0usize, 0usize); columns[1].len()];
    for edge in &snapshot.edges {
        let (Some(&(a_col, a_row)), Some(&(b_col, b_row))) = (
            locations.get(edge.a_scope.as_str()),
            locations.get(edge.b_scope.as_str()),
        ) else {
            continue;
        };
        if a_col != b_col {
            let (left, right) = if a_col == 0 {
                (a_row, b_row)
            } else {
                (b_row, a_row)
            };
            neighbors[right].0 += left;
            neighbors[right].1 += 1;
        }
    }
    // Order connected groups by the mean position of their neighbors across the gap.
    // Disconnected groups keep their slots, so adding one does not reorder the rest.
    let mut connected: Vec<_> = neighbors
        .iter()
        .enumerate()
        .filter_map(|(index, &(sum, count))| (count > 0).then_some((index, sum, count)))
        .collect();
    let slots: Vec<_> = connected.iter().map(|&(index, ..)| index).collect();
    connected.sort_by(|&(_, a, a_count), &(_, b, b_count)| (a * b_count).cmp(&(b * a_count)));
    let original = columns[1].clone();
    for (slot, (index, _, _)) in slots.into_iter().zip(connected) {
        columns[1][slot] = original[index];
    }
    columns
}

impl Diagram {
    pub fn new(
        snapshot: &Snapshot,
        zoom: Zoom,
        folders: &BTreeSet<String>,
        view: ScopeView<'_>,
    ) -> Self {
        let detail = zoom.detail();
        let tree = namespaces::hierarchy(&snapshot.scopes, folders);
        let roots = match view {
            ScopeView::Namespace(index)
                if snapshot.scopes.get(index).is_some_and(|scope| scope.host) =>
            {
                Group::for_scope(&tree, index)
                    .into_iter()
                    .map(|mut group| {
                        group.children.clear();
                        group
                    })
                    .collect()
            }
            ScopeView::Namespace(index) => flatten_scope(Group::for_scope(&tree, index)),
            ScopeView::Group(name) => flatten_scope(Group::find(&tree, name)),
            ScopeView::All => tree,
        };
        let spacing = zoom.spacing();
        let indent = 1;
        let mut visible = HashSet::new();
        if detail == Detail::Outline {
            for group in &roots {
                group.visit(0, &mut |group, _| {
                    if let Some(index) = group.scope {
                        visible.insert(snapshot.scopes[index].name.as_str());
                    }
                });
            }
        }
        let connected = snapshot
            .edges
            .iter()
            .filter(|edge| {
                visible.contains(edge.a_scope.as_str()) && visible.contains(edge.b_scope.as_str())
            })
            .flat_map(|edge| {
                [
                    (edge.a_scope.as_str(), edge.a.as_str()),
                    (edge.b_scope.as_str(), edge.b.as_str()),
                ]
            })
            .collect();
        let mut layout = Layout {
            indent,
            scoped: !matches!(view, ScopeView::All),
            snapshot,
            ports: HashMap::new(),
            connected,
            diagram: Self {
                zoom,
                spacing,
                cards: Vec::new(),
                wires: Vec::new(),
                targets: Vec::new(),
                connected_ports: HashSet::new(),
                width: 0,
                height: 0,
            },
        };
        let mut card_columns = Vec::new();
        for (column, groups) in arrange_groups(snapshot, &roots).into_iter().enumerate() {
            let mut y = 0;
            for group in groups {
                let spacing = &layout.diagram.spacing;
                let mut width = spacing.width;
                group.visit(0, &mut |entry, depth| {
                    let host = entry.scope.is_some_and(|index| snapshot.scopes[index].host);
                    let title = (Line::raw(&entry.label).width() + 4 + if host { 2 } else { 0 })
                        .min(usize::from(spacing.title_limit))
                        as u16;
                    width = width.max(title.max(spacing.width) + 2 * indent * depth as u16);
                });
                let end = layout.group(group, column, y, 0, width);
                let gap = if layout.scoped {
                    1
                } else {
                    layout.diagram.spacing.card_gap
                };
                y = end.saturating_add(gap);
                layout.diagram.height = layout.diagram.height.max(end);
                card_columns.resize(layout.diagram.cards.len(), column);
            }
        }
        layout.wire(&card_columns);
        layout.diagram
    }

    pub fn fit(
        snapshot: &Snapshot,
        area: Rect,
        folders: &BTreeSet<String>,
        view: ScopeView<'_>,
    ) -> Self {
        for percent in (1..=10).rev().map(|step| step * 10) {
            let diagram = Self::new(snapshot, Zoom(percent), folders, view);
            if (diagram.width <= area.width && diagram.height <= area.height) || percent == 10 {
                return diagram;
            }
        }
        unreachable!()
    }

    pub fn centered(&self, area: Rect) -> Camera {
        Camera {
            x: (i32::from(self.width) - i32::from(area.width)).min(0) / 2,
            y: (i32::from(self.height) - i32::from(area.height)).min(0) / 2,
        }
    }

    pub fn anchored_camera(
        &self,
        old: &Self,
        camera: Camera,
        area: Rect,
        point: Position,
        target: Option<&Target>,
    ) -> Camera {
        let (world_x, world_y) = camera.world_at(area, point);
        let scale = |offset: i32, new, old: u16| {
            (i64::from(offset) * i64::from(new) / i64::from(old.max(1))) as i32
        };
        let (x, y) = if let Some((before, after)) =
            target.and_then(|target| old.location(target).zip(self.location(target)))
        {
            (
                i32::from(after.x) + scale(world_x - i32::from(before.x), self.width, old.width),
                i32::from(after.y) + scale(world_y - i32::from(before.y), self.height, old.height),
            )
        } else {
            (
                scale(world_x, self.width, old.width),
                scale(world_y, self.height, old.height),
            )
        };
        let mut camera = Camera {
            x: camera.x + x - world_x,
            y: camera.y + y - world_y,
        };
        self.pan(&mut camera, area, 0, 0);
        camera
    }

    fn location(&self, target: &Target) -> Option<Position> {
        self.targets
            .iter()
            .find(|(_, item)| item == target)
            .map(|(position, _)| *position)
    }

    pub fn target(&self, index: usize) -> Option<&Target> {
        self.targets.get(index).map(|(_, target)| target)
    }

    pub fn next(&self, current: &Target, step: i32) -> Option<&Target> {
        let index = self
            .targets
            .iter()
            .position(|(_, target)| target == current)
            .unwrap_or(0);
        self.target(
            index
                .saturating_add_signed(step as isize)
                .min(self.targets.len().saturating_sub(1)),
        )
    }

    pub fn pan(&self, camera: &mut Camera, area: Rect, dx: i32, dy: i32) {
        let within = |origin: i32, delta: i32, extent: u16, visible: u16| {
            let margin = i32::from(visible / 2);
            (origin + delta).clamp(-margin, (i32::from(extent) - margin).max(0))
        };
        camera.x = within(camera.x, dx, self.width, area.width);
        camera.y = within(camera.y, dy, self.height, area.height);
    }

    pub fn reveal(&self, camera: &mut Camera, area: Rect, target: &Target) {
        if let Some(point) = self.location(target) {
            let x = i32::from(point.x);
            let y = i32::from(point.y);
            let half_width = if matches!(target.node, Node::Connection(_)) {
                0
            } else {
                i32::from((self.spacing.width / 2).min(area.width.saturating_sub(1) / 2))
            };
            camera.x = camera
                .x
                .min(x - half_width)
                .max(x + half_width + 1 - i32::from(area.width));
            camera.y = camera.y.min(y).max(y + 1 - i32::from(area.height));
        }
    }

    pub fn draw(
        &self,
        frame: &mut Frame,
        area: Rect,
        camera: Camera,
        snapshot: &Snapshot,
        selected: &Target,
        traffic: &Traffic,
    ) -> Hits {
        let mut surface = Surface {
            frame,
            area,
            camera,
            hits: Hits::default(),
        };
        surface.grid();
        if self.cards.is_empty() {
            let row = Rect::new(area.x, area.y + area.height / 2, area.width, 1);
            surface.frame.render_widget(
                Line::styled("No descendant namespaces", theme::MUTED).centered(),
                row,
            );
            return surface.hits;
        }
        let route_devices = selected_route(snapshot, selected)
            .map(crate::routing::devices)
            .unwrap_or_default();
        for (index, card) in self.cards.iter().enumerate() {
            self.draw_card(
                &mut surface,
                index,
                card,
                snapshot,
                selected,
                &route_devices,
            );
        }
        let now = Instant::now();
        let mut dots = Vec::new();
        // Paint highlighted wires on top when channels overlap.
        for highlight_pass in [false, true] {
            for wire in &self.wires {
                let target = &self.targets[wire.target].1;
                let Node::Connection(edge) = &target.node else {
                    unreachable!()
                };
                let route_edge = snapshot.scopes.get(selected.scope).is_some_and(|scope| {
                    (edge.a_scope == scope.name && route_devices.contains(&edge.a.as_str()))
                        || (edge.b_scope == scope.name && route_devices.contains(&edge.b.as_str()))
                });
                let active = target == selected || route_edge;
                if active != highlight_pass {
                    continue;
                }
                let (horizontal, vertical, style) = wire_style(&edge.kind);
                let style = if active {
                    style.patch(theme::SELECTED)
                } else {
                    style
                };
                let [a, b, c, d] = wire.path;
                for (from, to) in [(a, b), (c, d)] {
                    surface.stroke(
                        Rect::new(from.x.min(to.x), from.y, from.x.abs_diff(to.x) + 1, 1),
                        horizontal,
                        style,
                        wire.target,
                    );
                }
                if b.y != c.y {
                    let low = b.y.min(c.y);
                    let high = b.y.max(c.y);
                    surface.stroke(
                        Rect::new(b.x, low + 1, 1, high - low - 1),
                        vertical,
                        style,
                        wire.target,
                    );
                    for (end, turn) in [(a, b), (d, c)] {
                        let corner = match (turn.y == low, end.x < turn.x) {
                            (true, true) => '╮',
                            (true, false) => '╭',
                            (false, true) => '╯',
                            (false, false) => '╰',
                        };
                        surface.stroke(Rect::new(turn.x, turn.y, 1, 1), corner, style, wire.target);
                    }
                }
                for (direction, progress) in traffic.progress(edge, now).into_iter().enumerate() {
                    if let Some(progress) = progress {
                        dots.push((
                            wire.point_at(if direction == 0 {
                                progress
                            } else {
                                1.0 - progress
                            }),
                            style,
                        ));
                    }
                }
            }
        }
        for (point, style) in dots {
            surface.text(
                Rect::new(point.x, point.y, 1, 1),
                Line::styled("•", style.add_modifier(ratatui::style::Modifier::BOLD)),
                None,
            );
        }
        surface.hits
    }

    fn draw_card(
        &self,
        surface: &mut Surface<'_, '_>,
        index: usize,
        card: &Card,
        snapshot: &Snapshot,
        selected: &Target,
        route_devices: &[&str],
    ) {
        let scope_index = self.targets[card.target].1.scope;
        let scope = snapshot.scopes.get(scope_index);
        let spacing = &self.spacing;
        let detail = self.zoom.detail();
        let bounds = card.bounds;
        let x = bounds.x;
        let Some((visible, _)) = surface.clip(bounds) else {
            return;
        };
        surface.frame.render_widget(Clear, visible);
        surface.hit(bounds, card.target);
        let border = Style::default().fg(
            if self.targets[card.target].1 == *selected
                || selected.scope == scope_index && scope.is_some()
            {
                theme::FOCUS
            } else {
                theme::BORDER
            },
        );
        let host = scope.is_some_and(|scope| scope.host);
        surface.outline(bounds, border, host);
        let flag = match scope {
            Some(scope) if detail >= Detail::Interfaces && scope.current => " ◉",
            Some(scope) if detail >= Detail::Interfaces && !scope.available => " !",
            None if detail > Detail::Outline => " ▸",
            _ => "",
        };
        let width = bounds.width - 2;
        let label = if host {
            format!(
                "▣ {}",
                compact_label(&card.label, usize::from(width.saturating_sub(4).max(1)))
            )
        } else {
            compact_label(&card.label, usize::from(width - 2))
        };
        let flag = if Line::raw(&label).width() + Line::raw(flag).width() + 2 <= usize::from(width)
        {
            flag
        } else {
            ""
        };
        surface.text(
            Rect::new(x + 1, bounds.y, width, 1),
            Line::raw(format!(" {label}{flag} ")),
            Some(self.mark(card.target, selected, theme::HEADING)),
        );
        if detail == Detail::Outline {
            for y in (bounds.y + 1)..(bounds.bottom() - 1) {
                for (port_x, right) in [(x, false), (bounds.right() - 1, true)] {
                    if self.connected_ports.contains(&(index, y, right)) {
                        surface.text(Rect::new(port_x, y, 1, 1), Line::styled("◆", border), None);
                    }
                }
            }
            return;
        }
        let Some(scope) = scope else {
            return;
        };
        if card.stack {
            let addresses: usize = scope.links.iter().map(|link| link.addresses.len()).sum();
            for (offset, (short, count)) in [
                ("IP", addresses),
                ("RT", scope.routes.len()),
                ("RP", scope.rules.len()),
            ]
            .into_iter()
            .enumerate()
            {
                let cell = Layout::stack_cell(bounds, offset);
                let badge = format!("[{short}{count}]");
                let label = if badge.len() <= usize::from(cell.width) {
                    badge
                } else {
                    short.into()
                };
                let id = card.target + card.links.len() + 1 + offset;
                surface.hit(cell, id);
                let margin = (cell.width.saturating_sub(label.len() as u16)) / 2;
                surface.text(
                    Rect::new(cell.x + margin, cell.y, cell.width - margin, 1),
                    Line::raw(label),
                    Some(self.mark(id, selected, theme::ADDRESS)),
                );
            }
        }
        for (row, &link_index) in card.links.iter().enumerate() {
            let link = &scope.links[link_index];
            let id = card.target + row + 1;
            let y = self.targets[id].0.y;
            let inset = spacing.inset + 1;
            let node = if host {
                Rect::new(x + 1, y, bounds.width - 2, 1)
            } else if detail == Detail::Ports {
                Rect::new(x + (bounds.width - 3) / 2, y, 3, 1)
            } else {
                Rect::new(x + inset, y, bounds.width - 2 * inset, 1)
            };
            surface.hit(node, id);
            let route_link =
                selected.scope == scope_index && route_devices.contains(&link.name.as_str());
            let outline = if self.targets[id].1 == *selected || route_link {
                theme::FOCUSED
            } else {
                border
            };
            if !host {
                for (column, glyph) in [(node.x, "["), (node.right() - 1, "]")] {
                    surface.text(
                        Rect::new(column, y, 1, 1),
                        Line::styled(glyph, outline),
                        None,
                    );
                }
            }
            let state = if link.admin_up {
                link.operstate.as_str()
            } else {
                "DOWN"
            };
            let symbol = match state {
                "UP" => "●",
                "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => "○",
                _ => "◌",
            };
            let state_style = theme::link_state(state);
            let label = if detail == Detail::Ports {
                Line::styled(symbol, state_style)
            } else {
                Line::from(vec![
                    Span::styled(format!("{symbol} "), state_style),
                    Span::raw(link.name.as_str()),
                ])
            };
            let style = if route_link {
                theme::SELECTED
            } else {
                Style::default()
            };
            let inset = u16::from(!host);
            surface.text(
                Rect::new(node.x + inset, y, node.width - inset * 2, 1),
                label,
                Some(self.mark(id, selected, style)),
            );
            for exits_right in [false, true] {
                if !self.connected_ports.contains(&(index, y, exits_right)) {
                    continue;
                }
                let edge_x = if exits_right { bounds.right() - 1 } else { x };
                let stub_x = if exits_right { node.right() } else { x + 1 };
                let stub_width = if exits_right {
                    edge_x - stub_x
                } else {
                    node.x - stub_x
                };
                surface.text(
                    Rect::new(stub_x, y, stub_width, 1),
                    Line::styled("─".repeat(usize::from(stub_width)), border),
                    Some(self.mark(id, selected, border)),
                );
                surface.text(
                    Rect::new(edge_x, y, 1, 1),
                    Line::styled("◆", border),
                    Some(self.mark(id, selected, border)),
                );
            }
        }
    }

    fn mark(&self, id: usize, selected: &Target, style: Style) -> (usize, Style) {
        let style = if self.targets[id].1 == *selected {
            style.patch(theme::SELECTED)
        } else {
            style
        };
        (id, style)
    }
}

fn compact_label(label: &str, width: usize) -> String {
    if Line::raw(label).width() <= width {
        return label.into();
    }

    let left = (width - 1).div_ceil(2);
    let right = width - 1 - left;
    let prefix_end = label
        .char_indices()
        .find(|&(index, ch)| Line::raw(&label[..index + ch.len_utf8()]).width() > left)
        .map_or(0, |(index, _)| index);
    let suffix_start = label
        .char_indices()
        .rev()
        .find(|&(index, _)| Line::raw(&label[index..]).width() > right)
        .map_or(label.len(), |(index, ch)| index + ch.len_utf8());
    format!("{}…{}", &label[..prefix_end], &label[suffix_start..])
}

/// A scoped canvas shows descendant blocks, with labels relative to the selected scope.
fn flatten_scope(root: Option<Group>) -> Vec<Group> {
    fn collect(mut group: Group, prefix: &str, output: &mut Vec<Group>) {
        let children = std::mem::take(&mut group.children);
        if group.scope.is_some() || children.is_empty() {
            if let Some(relative) = group.name.strip_prefix(prefix) {
                group.label = relative.into();
            }
            output.push(group);
        }
        for child in children {
            collect(child, prefix, output);
        }
    }

    let mut groups = Vec::new();
    if let Some(root) = root {
        let prefix = format!("{}.", root.name);
        for child in root.children {
            collect(child, &prefix, &mut groups);
        }
    }
    groups
}

struct Surface<'a, 'frame> {
    frame: &'a mut Frame<'frame>,
    area: Rect,
    camera: Camera,
    hits: Hits,
}

impl Surface<'_, '_> {
    fn hit(&mut self, rect: Rect, target: usize) {
        if let Some((display, _)) = self.clip(rect) {
            self.hits.areas.push((display, target));
        }
    }

    fn clip(&self, rect: Rect) -> Option<(Rect, u16)> {
        let x = i32::from(rect.x) + i32::from(self.area.x) - self.camera.x;
        let y = i32::from(rect.y) + i32::from(self.area.y) - self.camera.y;
        let left = x.max(i32::from(self.area.x));
        let top = y.max(i32::from(self.area.y));
        let right = (x + i32::from(rect.width)).min(i32::from(self.area.right()));
        let bottom = (y + i32::from(rect.height)).min(i32::from(self.area.bottom()));
        (left < right && top < bottom).then(|| {
            (
                Rect::new(
                    left as u16,
                    top as u16,
                    (right - left) as u16,
                    (bottom - top) as u16,
                ),
                (left - x) as u16,
            )
        })
    }

    fn grid(&mut self) {
        let x = (-self.camera.x).rem_euclid(5) as u16;
        let y = (-self.camera.y).rem_euclid(3) as u16;
        let style = theme::MUTED.fg(theme::BORDER);
        for row in (y..self.area.height).step_by(3) {
            for column in (x..self.area.width).step_by(5) {
                self.frame.buffer_mut()[(self.area.x + column, self.area.y + row)]
                    .set_symbol("·")
                    .set_style(style);
            }
        }
    }

    fn outline(&mut self, bounds: Rect, style: Style, host: bool) {
        let (top_left, top_right, bottom_left, bottom_right, horizontal, vertical) = if host {
            ('╔', '╗', '╚', '╝', "═", "║")
        } else {
            ('╭', '╮', '╰', '╯', "─", "│")
        };
        let middle = horizontal.repeat(usize::from(bounds.width - 2));
        for (y, text) in [
            (bounds.y, format!("{top_left}{middle}{top_right}")),
            (
                bounds.bottom() - 1,
                format!("{bottom_left}{middle}{bottom_right}"),
            ),
        ] {
            self.text(
                Rect::new(bounds.x, y, bounds.width, 1),
                Line::styled(text, style),
                None,
            );
        }
        for x in [bounds.x, bounds.right() - 1] {
            let side = Rect::new(x, bounds.y + 1, 1, bounds.height - 2);
            if let Some((visible, _)) = self.clip(side) {
                for point in visible.positions() {
                    self.frame.buffer_mut()[point]
                        .set_symbol(vertical)
                        .set_style(style);
                }
            }
        }
    }

    fn text(&mut self, rect: Rect, line: Line<'_>, target: Option<(usize, Style)>) {
        if let Some((display, skip)) = self.clip(rect) {
            let style = if let Some((id, style)) = target {
                self.hits.areas.push((display, id));
                style
            } else {
                Style::default()
            };
            self.frame
                .render_widget(Paragraph::new(line).style(style).scroll((0, skip)), display);
        }
    }

    fn stroke(&mut self, rect: Rect, glyph: char, style: Style, target: usize) {
        if let Some((display, _)) = self.clip(rect) {
            self.hits.areas.push((display, target));
            let mut encoded = [0; 4];
            let glyph: &str = glyph.encode_utf8(&mut encoded);
            for cell in display.positions() {
                let buffer = &mut self.frame.buffer_mut()[cell];
                // A cell can show one glyph. Draw the upper wire without a junction marker.
                buffer.reset();
                buffer.set_symbol(glyph).set_style(style);
            }
        }
    }
}

fn selected_route<'a>(snapshot: &'a Snapshot, selected: &Target) -> Option<&'a serde_json::Value> {
    if let Node::Route(index) = selected.node {
        snapshot.scopes.get(selected.scope)?.routes.get(index)
    } else {
        None
    }
}

pub(super) fn relationship_label(edge: &Edge) -> &str {
    match edge.kind.as_str() {
        "veth" => "Veth pair",
        "bridge" => "Bridge membership",
        "vlan" => "VLAN parent",
        "master" => "Master interface",
        _ => &edge.kind,
    }
}

fn wire_style(kind: &str) -> (char, char, Style) {
    let (h, v, color) = match kind {
        "veth" => ('─', '│', Color::LightCyan),
        "bridge" => ('┄', '┆', Color::LightMagenta),
        "vlan" => ('═', '║', Color::LightYellow),
        _ => ('┈', '┊', Color::LightBlue),
    };
    (h, v, Style::default().fg(color))
}

pub(super) fn legend(width: u16) -> Line<'static> {
    let mut line = Line::default();
    for (label, kind) in [
        ("─ veth", "veth"),
        (" ┄ bridge", "bridge"),
        (" ═ VLAN", "vlan"),
        (" ┈ master", "master"),
    ] {
        let span = Span::styled(label, wire_style(kind).2);
        if line.width() + span.width() > usize::from(width) {
            break;
        }
        line.spans.push(span);
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Link, Scope};

    #[test]
    fn scoped_namespaces_shrink_without_adding_the_parent_stack() {
        let peer = "lab.fabric.peer-router-with-long-name";
        let snapshot = Snapshot {
            scopes: [("lab", "host0"), ("lab.blue", "blue0"), (peer, "peer0")]
                .map(|(name, link)| Scope {
                    name: name.into(),
                    links: vec![Link {
                        name: link.into(),
                        ..Link::default()
                    }],
                    ..Scope::default()
                })
                .into(),
            edges: [
                ("lab", "host0", "lab.blue", "blue0"),
                ("lab.blue", "blue0", peer, "peer0"),
            ]
            .map(|(a_scope, a, b_scope, b)| Edge {
                a_scope: a_scope.into(),
                a: a.into(),
                b_scope: b_scope.into(),
                b: b.into(),
                kind: "veth".into(),
            })
            .into(),
            ..Snapshot::default()
        };
        let folders = BTreeSet::new();
        let scoped = Diagram::new(
            &snapshot,
            Zoom::default(),
            &folders,
            ScopeView::Namespace(0),
        );
        assert_eq!(scoped.cards.len(), 2);
        assert_eq!(scoped.cards[0].label, "blue");
        assert_eq!(scoped.cards[1].label, "fabric.peer-router-with-long-name");
        assert!(!scoped.cards[0].bounds.intersects(scoped.cards[1].bounds));
        assert_eq!(scoped.wires.len(), 1);
        assert!(matches!(
            &scoped.targets[scoped.wires[0].target].1.node,
            Node::Connection(edge) if edge.a_scope == "lab.blue" && edge.b_scope == peer
        ));

        let outline = Diagram::new(&snapshot, Zoom(10), &folders, ScopeView::Namespace(0));
        assert_eq!(outline.cards.len(), 2);
        assert_eq!(outline.wires.len(), 1);
        assert_eq!(outline.targets.len(), 3);
        for (small, large) in outline.cards.iter().zip(&scoped.cards) {
            assert!(small.bounds.width < large.bounds.width);
            assert!(small.bounds.height < large.bounds.height);
        }
        assert!(outline.width < scoped.width && outline.height < scoped.height);
        assert_eq!(
            compact_label("fabric.peer-router-with-long-name", 12),
            "fabric…-name"
        );

        let overview = Diagram::new(&snapshot, Zoom::default(), &folders, ScopeView::All);
        assert!(overview.cards[0]
            .bounds
            .intersects(overview.cards[1].bounds));

        let leaf = Diagram::new(
            &snapshot,
            Zoom::default(),
            &folders,
            ScopeView::Namespace(1),
        );
        assert!(leaf.cards.is_empty());
    }

    #[test]
    fn connected_group_order_follows_the_opposite_column() {
        let snapshot = Snapshot {
            scopes: ["a", "b", "c", "d"]
                .map(|name| Scope {
                    name: name.into(),
                    ..Scope::default()
                })
                .into(),
            edges: [("a", "d"), ("c", "b")]
                .map(|(a, b)| Edge {
                    a_scope: a.into(),
                    b_scope: b.into(),
                    kind: "veth".into(),
                    ..Edge::default()
                })
                .into(),
            ..Snapshot::default()
        };
        let roots = namespaces::hierarchy(&snapshot.scopes, &BTreeSet::new());
        let [left, right] = arrange_groups(&snapshot, &roots).map(|column| {
            column
                .into_iter()
                .map(|group| group.name.as_str())
                .collect::<Vec<_>>()
        });
        assert_eq!(left, ["a", "c"]);
        assert_eq!(right, ["d", "b"]);
    }
}
