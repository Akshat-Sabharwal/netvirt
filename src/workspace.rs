use ratatui::layout::{Position, Rect};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

const SCALE: u32 = 10_000;
const PATH: &str = "/var/lib/vis-virt-net/layout.json";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum View {
    Topology,
    Inspector,
    Explorer,
    Traffic,
    Output,
    Guides,
}

impl View {
    pub const ALL: [Self; 6] = [
        Self::Topology,
        Self::Inspector,
        Self::Explorer,
        Self::Traffic,
        Self::Output,
        Self::Guides,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Topology => "Topology",
            Self::Inspector => "Inspector",
            Self::Explorer => "Network Explorer",
            Self::Traffic => "Traffic",
            Self::Output => "Command output",
            Self::Guides => "Guides",
        }
    }

    fn minimum(self) -> Size {
        match self {
            Self::Topology => Size(30, 8),
            Self::Inspector => Size(24, 7),
            Self::Explorer => Size(26, 7),
            Self::Traffic => Size(32, 10),
            Self::Output => Size(24, 7),
            Self::Guides => Size(30, 9),
        }
    }

    fn preferred(self) -> Size {
        match self {
            Self::Topology => Size(54, 18),
            Self::Inspector => Size(42, 13),
            Self::Explorer => Size(38, 14),
            Self::Traffic => Size(50, 17),
            Self::Output => Size(46, 12),
            Self::Guides => Size(54, 20),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Axis {
    Columns,
    Rows,
}

#[derive(Clone, Copy)]
pub(super) enum Preset {
    Grid,
    Columns,
    Rows,
    Reset,
}

impl Preset {
    pub const ALL: [Self; 4] = [Self::Grid, Self::Columns, Self::Rows, Self::Reset];

    pub fn label(self) -> &'static str {
        match self {
            Self::Grid => "Grid",
            Self::Columns => "Side by side",
            Self::Rows => "Stacked",
            Self::Reset => "Reset to Topology and Inspector",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Dock {
    Left,
    Right,
    Above,
    Below,
    Swap,
}

impl Dock {
    pub fn at(bounds: Rect, point: Position) -> Self {
        let x = point.x.saturating_sub(bounds.x);
        let y = point.y.saturating_sub(bounds.y);
        let columns = (bounds.width / 4).min(3);
        let rows = (bounds.height / 4).min(2);
        let edges = [
            (x, columns, Self::Left),
            (
                bounds.right().saturating_sub(point.x.saturating_add(1)),
                columns,
                Self::Right,
            ),
            (y, rows, Self::Above),
            (
                bounds.bottom().saturating_sub(point.y.saturating_add(1)),
                rows,
                Self::Below,
            ),
        ];
        edges
            .into_iter()
            .filter(|(distance, margin, _)| distance < margin)
            .min_by_key(|(distance, _, _)| *distance)
            .map_or(Self::Swap, |(_, _, side)| side)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "Dock left",
            Self::Right => "Dock right",
            Self::Above => "Dock above",
            Self::Below => "Dock below",
            Self::Swap => "Swap panes",
        }
    }
}

#[derive(Clone, Copy)]
struct Size(u16, u16);
impl Size {
    fn fits(self, area: Rect) -> bool {
        area.width >= self.0 && area.height >= self.1
    }

    fn along(self, axis: Axis) -> u16 {
        match axis {
            Axis::Columns => self.0,
            Axis::Rows => self.1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Tile {
    Pane(usize),
    Split {
        axis: Axis,
        ratio: u16,
        first: Box<Tile>,
        second: Box<Tile>,
    },
}

impl Tile {
    fn split(axis: Axis, first: Self, second: Self) -> Self {
        Self::Split {
            axis,
            ratio: (SCALE / 2) as u16,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn find_mut(&mut self, pane: usize) -> Option<&mut Self> {
        match self {
            Self::Pane(id) if *id == pane => Some(self),
            Self::Pane(_) => None,
            Self::Split { first, second, .. } => {
                first.find_mut(pane).or_else(|| second.find_mut(pane))
            }
        }
    }

    fn remove(self, pane: usize) -> Option<Self> {
        match self {
            Self::Pane(id) => (id != pane).then_some(Self::Pane(id - usize::from(id > pane))),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } => match (first.remove(pane), second.remove(pane)) {
                (Some(first), Some(second)) => Some(Self::Split {
                    axis,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (first, second) => first.or(second),
            },
        }
    }

    fn visit(&self, visit: &mut impl FnMut(usize)) {
        match self {
            Self::Pane(id) => visit(*id),
            Self::Split { first, second, .. } => {
                first.visit(visit);
                second.visit(visit);
            }
        }
    }

    fn contains(&self, pane: usize) -> bool {
        let mut found = false;
        self.visit(&mut |id| found |= id == pane);
        found
    }

    fn minimum(&self, views: &[View]) -> Size {
        match self {
            Self::Pane(id) => views[*id].minimum(),
            Self::Split {
                axis,
                first,
                second,
                ..
            } => {
                let (Size(w1, h1), Size(w2, h2)) = (first.minimum(views), second.minimum(views));
                match axis {
                    Axis::Columns => Size(w1 + 1 + w2, h1.max(h2)),
                    Axis::Rows => Size(w1.max(w2), h1 + 1 + h2),
                }
            }
        }
    }

    fn at(&self, path: &[bool]) -> &Self {
        let Some((side, tail)) = path.split_first() else {
            return self;
        };
        let Self::Split { first, second, .. } = self else {
            unreachable!("path points to a split")
        };
        if *side {
            second.at(tail)
        } else {
            first.at(tail)
        }
    }

    fn at_mut(&mut self, path: &[bool]) -> &mut Self {
        let Some((side, tail)) = path.split_first() else {
            return self;
        };
        let Self::Split { first, second, .. } = self else {
            unreachable!("path points to a split")
        };
        if *side {
            second.at_mut(tail)
        } else {
            first.at_mut(tail)
        }
    }

    fn resize(&mut self, path: &[bool], next: u16) {
        let Self::Split { ratio, .. } = self.at_mut(path) else {
            unreachable!("path points to a split")
        };
        *ratio = next;
    }

    fn trailing_slack(&self, views: &[View], along: Axis, span: u16) -> u16 {
        match self {
            Self::Pane(id) => span - views[*id].minimum().along(along),
            Self::Split {
                axis,
                ratio,
                first,
                second,
            } if *axis == along => {
                let space = span - 1;
                let cut = split_cut(
                    space,
                    *ratio,
                    first.minimum(views).along(along),
                    second.minimum(views).along(along),
                );
                second.trailing_slack(views, along, space - cut)
            }
            Self::Split { first, second, .. } => first
                .trailing_slack(views, along, span)
                .min(second.trailing_slack(views, along, span)),
        }
    }

    // Keep leading boundaries in place within this subtree. A smaller span
    // takes space from the far edge first, then from the preceding panes.
    fn resize_trailing(&mut self, views: &[View], along: Axis, old_span: u16, new_span: u16) {
        if old_span == new_span {
            return;
        }
        let Self::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        else {
            return;
        };
        if *axis != along {
            first.resize_trailing(views, along, old_span, new_span);
            second.resize_trailing(views, along, old_span, new_span);
            return;
        }
        let old_space = old_span - 1;
        let new_space = new_span - 1;
        let first_min = first.minimum(views).along(along);
        let second_min = second.minimum(views).along(along);
        let old_cut = split_cut(old_space, *ratio, first_min, second_min);
        let new_cut = old_cut.min(new_space - second_min);
        first.resize_trailing(views, along, old_cut, new_cut);
        second.resize_trailing(views, along, old_space - old_cut, new_space - new_cut);
        *ratio = ratio_for_cut(new_space, new_cut);
    }

    fn collect_bands(&self, views: &[View], along: Axis, span: u16, bands: &mut Vec<Band>) {
        if let Self::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            if *axis == along {
                let space = span - 1;
                let cut = split_cut(
                    space,
                    *ratio,
                    first.minimum(views).along(along),
                    second.minimum(views).along(along),
                );
                first.collect_bands(views, along, cut, bands);
                second.collect_bands(views, along, space - cut, bands);
                return;
            }
        }
        bands.push(Band {
            span,
            resized: span,
            minimum: self.minimum(views).along(along),
            trailing_slack: self.trailing_slack(views, along, span),
        });
    }

    fn apply_bands(
        &mut self,
        views: &[View],
        along: Axis,
        bands: &mut std::slice::Iter<'_, Band>,
    ) -> (u16, u16) {
        if let Self::Split {
            axis,
            ratio,
            first,
            second,
        } = self
        {
            if *axis == along {
                let (old_first, new_first) = first.apply_bands(views, along, bands);
                let (old_second, new_second) = second.apply_bands(views, along, bands);
                let old_space = old_first + old_second;
                let new_space = new_first + new_second;
                if old_space != new_space || old_first != new_first {
                    *ratio = ratio_for_cut(new_space, new_first);
                }
                return (old_space + 1, new_space + 1);
            }
        }
        let band = bands.next().expect("each band has a size");
        self.resize_trailing(views, along, band.span, band.resized);
        (band.span, band.resized)
    }

    fn valid_ratios(&self) -> bool {
        match self {
            Self::Pane(_) => true,
            Self::Split {
                ratio,
                first,
                second,
                ..
            } => u32::from(*ratio) <= SCALE && first.valid_ratios() && second.valid_ratios(),
        }
    }
}

fn split_cut(space: u16, ratio: u16, first_min: u16, second_min: u16) -> u16 {
    let desired = ((u32::from(space) * u32::from(ratio) + SCALE / 2) / SCALE) as u16;
    desired.clamp(first_min, space - second_min)
}

fn ratio_for_cut(space: u16, cut: u16) -> u16 {
    ((u32::from(cut) * SCALE + u32::from(space) / 2) / u32::from(space)) as u16
}

fn arrange(panes: &[usize], axis: Axis) -> Tile {
    match panes {
        [pane] => Tile::Pane(*pane),
        _ => {
            let count = panes.len().div_ceil(2);
            let (first, second) = panes.split_at(count);
            let mut result = Tile::split(axis, arrange(first, axis), arrange(second, axis));
            result.resize(&[], (SCALE * count as u32 / panes.len() as u32) as u16);
            result
        }
    }
}

fn grid(panes: &[usize]) -> Tile {
    if panes.len() <= 2 {
        return arrange(panes, Axis::Columns);
    }
    let (left, right) = panes.split_at(panes.len() / 2);
    Tile::split(
        Axis::Columns,
        arrange(left, Axis::Rows),
        arrange(right, Axis::Rows),
    )
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SavedLayout {
    version: u8,
    views: Vec<View>,
    tree: Tile,
}

impl SavedLayout {
    fn read(path: &Path) -> io::Result<Self> {
        let mut bytes = Vec::new();
        File::open(path)?.take(16_385).read_to_end(&mut bytes)?;
        let layout: Self = serde_json::from_slice(&bytes)?;
        let mut ids = Vec::new();
        layout.tree.visit(&mut |id| ids.push(id));
        ids.sort_unstable();
        let valid = bytes.len() <= 16_384
            && layout.version == 1
            && (1..=View::ALL.len()).contains(&layout.views.len())
            && (0..layout.views.len()).eq(ids)
            && layout
                .views
                .iter()
                .enumerate()
                .all(|(i, view)| !layout.views[..i].contains(view))
            && layout.tree.valid_ratios();
        if !valid {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid workspace layout",
            ));
        }
        Ok(layout)
    }

    fn write(&self, path: &Path) -> io::Result<()> {
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        fs::create_dir_all(parent)?;
        let mut temp = path.as_os_str().to_owned();
        temp.push(format!(".{}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)?;
        let result = (|| {
            serde_json::to_writer_pretty(&mut file, self)?;
            file.write_all(b"\n")?;
            fs::rename(&temp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result
    }

    pub fn save(&self) -> io::Result<()> {
        self.write(Path::new(PATH))
    }
}

#[derive(Clone)]
pub(super) struct Workspace {
    pub views: Vec<View>,
    pub focused: usize,
    pub dragging: Option<usize>,
    pub zoomed: bool,
    tree: Tile,
    compact: Option<(Presentation, Tile)>,
}

impl Default for Workspace {
    fn default() -> Self {
        let mut tree = Tile::split(Axis::Columns, Tile::Pane(0), Tile::Pane(1));
        tree.resize(&[], 5700);
        Self {
            views: vec![View::Topology, View::Inspector],
            focused: 0,
            dragging: None,
            zoomed: false,
            tree,
            compact: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Presentation {
    Planned,
    CompactGrid,
    CompactStack,
    CompactColumns,
    Focus,
    Zoom,
}

impl Presentation {
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::Planned => None,
            Self::Zoom => Some("Pane maximized · Z restore · Tab switch"),
            Self::Focus => Some("Small terminal · Tab switch panes"),
            _ => Some("Compact layout · saved layout restores with space"),
        }
    }
}

pub(super) struct Split {
    pub panes: Vec<Rect>,
    pub dividers: Vec<Rect>,
    pub stacked: Vec<bool>,
    pub presentation: Presentation,
    geometry: Vec<Divider>,
    tree: Tile,
}

struct Divider {
    bounds: Rect,
    path: Vec<bool>,
    axis: Axis,
}

struct Band {
    span: u16,
    resized: u16,
    minimum: u16,
    trailing_slack: u16,
}

impl Workspace {
    pub fn load() -> io::Result<Self> {
        let saved = SavedLayout::read(Path::new(PATH))?;
        Ok(Self {
            views: saved.views,
            tree: saved.tree,
            ..Self::default()
        })
    }

    pub fn saved(&self) -> SavedLayout {
        SavedLayout {
            version: 1,
            views: self.views.clone(),
            tree: self.tree.clone(),
        }
    }

    pub fn apply_preset(&mut self, preset: Preset) {
        if matches!(preset, Preset::Reset) {
            *self = Self::default();
            return;
        }
        let panes = self.order();
        self.tree = match preset {
            Preset::Columns => arrange(&panes, Axis::Columns),
            Preset::Rows => arrange(&panes, Axis::Rows),
            Preset::Grid => grid(&panes),
            Preset::Reset => unreachable!(),
        };
        self.finish_structure();
    }

    pub fn order(&self) -> Vec<usize> {
        let mut panes = Vec::with_capacity(self.views.len());
        self.tree.visit(&mut |pane| panes.push(pane));
        panes
    }

    fn finish_structure(&mut self) {
        self.compact = None;
        self.dragging = None;
        self.zoomed = false;
    }

    pub fn focused_view(&self) -> View {
        self.views[self.focused]
    }

    pub fn set_view(&mut self, pane: usize, view: View) {
        if let Some(other) = self.views.iter().position(|active| *active == view) {
            self.views.swap(pane, other);
        } else {
            self.views[pane] = view;
        }
        self.focused = pane;
        self.compact = None;
    }

    pub fn missing(&self) -> Vec<View> {
        View::ALL
            .into_iter()
            .filter(|view| !self.views.contains(view))
            .collect()
    }

    pub fn add_beside(&mut self, pane: usize, view: View, area: Rect) {
        let columns = self.views[pane].minimum().0 + view.minimum().0 + 1;
        let axis = if area.width >= columns {
            Axis::Columns
        } else {
            Axis::Rows
        };
        self.focused = self.insert(pane, view, axis);
    }

    fn insert(&mut self, pane: usize, view: View, axis: Axis) -> usize {
        let id = self.views.len();
        let first = u32::from(self.views[pane].preferred().along(axis));
        let second = u32::from(view.preferred().along(axis));
        let mut split = Tile::split(axis, Tile::Pane(pane), Tile::Pane(id));
        split.resize(&[], (SCALE * first / (first + second)) as u16);
        *self.tree.find_mut(pane).expect("pane exists") = split;
        self.views.push(view);
        self.finish_structure();
        id
    }

    pub fn close(&mut self, pane: usize) {
        if self.views.len() <= 1 {
            return;
        }
        let order = self.order();
        let focused = if self.focused == pane {
            let index = order.iter().position(|id| *id == pane).unwrap();
            order
                .get(index + 1)
                .copied()
                .unwrap_or(order[index.saturating_sub(1)])
        } else {
            self.focused
        };
        self.tree = self.tree.clone().remove(pane).expect("another pane exists");
        self.views.remove(pane);
        self.focused = focused - usize::from(focused > pane);
        self.finish_structure();
    }

    pub fn show_traffic(&mut self) {
        self.focused = self
            .views
            .iter()
            .position(|view| *view == View::Traffic)
            .unwrap_or_else(|| {
                let pane = self
                    .views
                    .iter()
                    .position(|view| *view == View::Inspector)
                    .unwrap_or_else(|| self.last());
                self.insert(pane, View::Traffic, Axis::Rows)
            });
    }

    pub fn show_inspector(&mut self) -> usize {
        self.show(View::Inspector, Axis::Columns)
    }

    pub fn show_output(&mut self) -> usize {
        self.show(View::Output, Axis::Rows)
    }

    pub fn show_guides(&mut self) -> usize {
        self.show(View::Guides, Axis::Columns)
    }

    fn show(&mut self, view: View, axis: Axis) -> usize {
        if let Some(pane) = self.views.iter().position(|active| *active == view) {
            return pane;
        }
        self.insert(self.focused, view, axis)
    }

    pub fn last(&self) -> usize {
        self.order().last().copied().unwrap_or(0)
    }

    pub fn focus_next(&mut self, reverse: bool) {
        let order = self.order();
        let index = order.iter().position(|id| *id == self.focused).unwrap_or(0);
        self.focused = order[(index + if reverse { order.len() - 1 } else { 1 }) % order.len()];
    }

    pub fn docked(&self, source: usize, target: usize, side: Dock, area: Rect) -> Option<Self> {
        if source == target {
            return None;
        }
        let mut next = self.clone();
        let (axis, before) = match side {
            Dock::Above => (Axis::Rows, true),
            Dock::Below => (Axis::Rows, false),
            Dock::Left => (Axis::Columns, true),
            Dock::Right => (Axis::Columns, false),
            Dock::Swap => {
                next.views.swap(source, target);
                next.focused = target;
                return Some(next);
            }
        };
        let view = next.views[source];
        next.close(source);
        let target = target - usize::from(source < target);
        let id = next.views.len();
        let anchor = Tile::Pane(target);
        let moving = Tile::Pane(id);
        let (first, second) = if before {
            (moving, anchor)
        } else {
            (anchor, moving)
        };
        *next.tree.find_mut(target)? = Tile::split(axis, first, second);
        next.views.push(view);
        next.focused = id;
        next.tree.minimum(&next.views).fits(area).then_some(next)
    }

    pub fn resize_by(&mut self, area: Rect, axis: Axis, cells: i32) {
        let layout = self.layout(area);
        let Some(id) = layout.geometry.iter().rposition(|divider| {
            divider.axis == axis && layout.tree.at(&divider.path).contains(self.focused)
        }) else {
            return;
        };
        let grip = layout.dividers[id];
        let slide = |from: u16| (i32::from(from) + cells).clamp(0, i32::from(u16::MAX)) as u16;
        let point = match axis {
            Axis::Columns => Position::new(slide(grip.x), grip.y),
            Axis::Rows => Position::new(grip.x, slide(grip.y)),
        };
        self.resize_at(area, id, point);
    }

    pub fn resize_at(&mut self, area: Rect, divider: usize, point: Position) {
        let mut layout = self.layout(area);
        let Some(grip) = layout.geometry.get(divider) else {
            return;
        };
        // Contiguous splits on the same axis form one run of panes. A
        // perpendicular split keeps the resize local to its row or column.
        let mut path = grip.path.as_slice();
        while let Some((_, parent)) = path.split_last() {
            if matches!(layout.tree.at(parent), Tile::Split { axis, .. } if *axis == grip.axis) {
                path = parent;
            } else {
                break;
            }
        }
        let bounds = layout
            .geometry
            .iter()
            .find(|item| item.path == path)
            .expect("resize group has a divider")
            .bounds;
        let edge = layout.dividers[divider];
        let (origin, span, edge, target) = match grip.axis {
            Axis::Rows => (bounds.y, bounds.height, edge.y, point.y),
            Axis::Columns => (bounds.x, bounds.width, edge.x, point.x),
        };
        let group = layout.tree.at_mut(path);
        let mut bands = Vec::new();
        group.collect_bands(&self.views, grip.axis, span, &mut bands);
        let active = bands
            .iter()
            .scan(origin, |start, band| {
                let end = *start + band.span;
                *start = end.saturating_add(1);
                Some(end)
            })
            .position(|end| end == edge)
            .expect("divider separates two bands");
        let (leading, trailing) = bands.split_at_mut(active + 1);
        let active = &mut leading[active];
        let room: u16 = trailing.iter().map(|band| band.span - band.minimum).sum();
        let delta = (i32::from(target) - i32::from(edge))
            .clamp(-i32::from(active.trailing_slack), i32::from(room));
        if delta == 0 {
            return;
        }
        active.resized = (i32::from(active.span) + delta) as u16;
        if delta < 0 {
            trailing
                .last_mut()
                .expect("a divider has panes after it")
                .resized += (-delta) as u16;
        } else {
            let mut remaining = delta as u16;
            for band in trailing.iter_mut().rev() {
                let take = remaining.min(band.span - band.minimum);
                band.resized -= take;
                remaining -= take;
            }
        }
        group.apply_bands(&self.views, grip.axis, &mut bands.iter());
        if layout.presentation == Presentation::Planned {
            self.tree = layout.tree;
        } else {
            self.compact = Some((layout.presentation, layout.tree));
        }
    }

    fn presentation(&self, area: Rect) -> (Presentation, Tile) {
        if self.zoomed {
            return (Presentation::Zoom, Tile::Pane(self.focused));
        }
        if self.tree.minimum(&self.views).fits(area) {
            return (Presentation::Planned, self.tree.clone());
        }
        let panes = self.order();
        let candidates = [
            (Presentation::CompactGrid, grid(&panes)),
            (Presentation::CompactStack, arrange(&panes, Axis::Rows)),
            (Presentation::CompactColumns, arrange(&panes, Axis::Columns)),
        ];
        for (kind, tree) in candidates {
            if tree.minimum(&self.views).fits(area) {
                let tree = self
                    .compact
                    .as_ref()
                    .filter(|(saved, _)| *saved == kind)
                    .map_or(tree, |(_, saved)| saved.clone());
                return (kind, tree);
            }
        }
        (Presentation::Focus, Tile::Pane(self.focused))
    }

    pub fn layout(&self, area: Rect) -> Split {
        let (presentation, tree) = self.presentation(area);
        let mut result = Split {
            panes: vec![Rect::default(); self.views.len()],
            dividers: Vec::new(),
            stacked: Vec::new(),
            geometry: Vec::new(),
            presentation,
            tree: tree.clone(),
        };
        self.place(&tree, area, &mut Vec::new(), &mut result);
        result
    }

    fn place(&self, tile: &Tile, area: Rect, path: &mut Vec<bool>, result: &mut Split) {
        let Tile::Split {
            axis,
            ratio,
            first,
            second,
        } = tile
        else {
            if let Tile::Pane(id) = tile {
                result.panes[*id] = area;
            }
            return;
        };
        let stacked = *axis == Axis::Rows;
        let space = if stacked {
            area.height - 1
        } else {
            area.width - 1
        };
        let cut = split_cut(
            space,
            *ratio,
            first.minimum(&self.views).along(*axis),
            second.minimum(&self.views).along(*axis),
        );
        let segment = |offset, length| {
            if stacked {
                Rect::new(area.x, area.y + offset, area.width, length)
            } else {
                Rect::new(area.x + offset, area.y, length, area.height)
            }
        };
        result.dividers.push(segment(cut, 1));
        result.stacked.push(stacked);
        result.geometry.push(Divider {
            bounds: area,
            path: path.clone(),
            axis: *axis,
        });
        path.push(false);
        self.place(first, segment(0, cut), path, result);
        path.pop();
        path.push(true);
        self.place(second, segment(cut + 1, space - cut), path, result);
        path.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four() -> Workspace {
        let mut workspace = Workspace::default();
        workspace.add_beside(1, View::Explorer, Rect::new(0, 0, 80, 35));
        workspace.show_traffic();
        workspace
    }

    #[test]
    fn presets_and_compact_layouts_keep_every_visible_pane_inside_the_terminal() {
        let mut workspace = four();
        for preset in [Preset::Columns, Preset::Rows, Preset::Grid] {
            workspace.apply_preset(preset);
            for width in [0, 1, 27, 44, 80, 132, 220] {
                for height in [0, 1, 9, 18, 37, 60] {
                    let area = Rect::new(3, 4, width, height);
                    let layout = workspace.layout(area);
                    for (index, pane) in layout
                        .panes
                        .iter()
                        .enumerate()
                        .filter(|(_, pane)| !pane.is_empty())
                    {
                        assert_eq!(pane.intersection(area), *pane);
                        for other in &layout.panes[..index] {
                            assert!(!pane.intersects(*other));
                        }
                        if layout.presentation != Presentation::Focus {
                            assert!(workspace.views[index].minimum().fits(*pane));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dividers_preserve_subtree_minimums_and_compact_changes_are_temporary() {
        let mut workspace = four();
        workspace.apply_preset(Preset::Columns);
        let wide = Rect::new(0, 0, 160, 40);
        let before = workspace.layout(wide);
        let edge = before.dividers[0];
        workspace.resize_at(wide, 0, Position::new(0, edge.y));
        let planned = workspace.layout(wide);
        assert_eq!(planned.panes[0], before.panes[0]);
        assert_eq!(planned.dividers[0].x, before.panes[1].x + 24);
        let desired = workspace.saved();

        let narrow = Rect::new(0, 0, 47, 41);
        let compact = workspace.layout(narrow);
        assert_eq!(compact.presentation, Presentation::CompactStack);
        workspace.resize_at(narrow, 0, Position::new(0, compact.dividers[0].y + 2));
        assert_eq!(workspace.saved(), desired);
        assert_eq!(workspace.layout(wide).dividers, planned.dividers);
    }

    #[test]
    fn a_nested_divider_pushes_panes_in_the_same_run() {
        let mut workspace = four();
        workspace.apply_preset(Preset::Columns);
        let area = Rect::new(3, 4, 220, 40);
        let [left, middle, next, last] = workspace.order().try_into().unwrap();
        let before = workspace.layout(area);
        let id = before
            .dividers
            .iter()
            .position(|edge| edge.x == before.panes[left].right())
            .unwrap();
        let edge = before.dividers[id];

        workspace.resize_at(area, id, Position::new(edge.x + 8, edge.y));
        let moved = workspace.layout(area);
        assert_eq!(moved.panes[left].width, before.panes[left].width + 8);
        for pane in [middle, next] {
            assert_eq!(moved.panes[pane].x, before.panes[pane].x + 8);
            assert_eq!(moved.panes[pane].width, before.panes[pane].width);
        }
        assert_eq!(moved.panes[last].right(), area.right());
        assert_eq!(moved.panes[last].width, before.panes[last].width - 8);

        workspace.resize_at(area, id, Position::new(area.right(), edge.y));
        let clamped = workspace.layout(area);
        for pane in [middle, next, last] {
            assert_eq!(clamped.panes[pane].width, workspace.views[pane].minimum().0);
        }
    }

    #[test]
    fn layout_round_trips_and_rejects_stale_or_duplicate_pane_ids() {
        let mut workspace = four();
        workspace.apply_preset(Preset::Grid);
        let layout = workspace.saved();
        let path = std::env::temp_dir().join(format!(
            "vis-virt-net-layout-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        layout.write(&path).unwrap();
        assert_eq!(SavedLayout::read(&path).unwrap(), layout);
        let duplicate = SavedLayout {
            tree: Tile::split(Axis::Columns, Tile::Pane(0), Tile::Pane(0)),
            ..layout
        };
        duplicate.write(&path).unwrap();
        assert_eq!(
            SavedLayout::read(&path).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        fs::remove_file(path).unwrap();
    }
}
