use ratatui::layout::{Position, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    Topology,
    Inspector,
    Explorer,
    Traffic,
}

impl View {
    pub const ALL: [Self; 4] = [
        Self::Topology,
        Self::Inspector,
        Self::Explorer,
        Self::Traffic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Topology => "Topology",
            Self::Inspector => "Inspector",
            Self::Explorer => "Network Explorer",
            Self::Traffic => "Traffic",
        }
    }
}

#[derive(Clone, Copy)]
enum Axis {
    Auto,
    Columns,
    Rows,
}

#[derive(Clone)]
enum Tile {
    Pane(usize),
    Split {
        axis: Axis,
        ratio: Option<u16>,
        first: Box<Tile>,
        second: Box<Tile>,
    },
}

impl Tile {
    fn split(axis: Axis, first: Self, second: Self) -> Self {
        Self::Split {
            axis,
            ratio: None,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn contains(&self, pane: usize) -> bool {
        match self {
            Self::Pane(id) => *id == pane,
            Self::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    fn pane_mut(&mut self, pane: usize) -> Option<&mut Self> {
        match self {
            Self::Pane(id) if *id == pane => Some(self),
            Self::Pane(_) => None,
            Self::Split { first, second, .. } => {
                first.pane_mut(pane).or_else(|| second.pane_mut(pane))
            }
        }
    }

    fn remove(self, pane: usize) -> Option<Self> {
        match self {
            Self::Pane(id) => {
                (id != pane).then_some(Self::Pane(if id > pane { id - 1 } else { id }))
            }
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

    fn weight(&self, views: &[View]) -> u16 {
        match self {
            Self::Pane(id) => {
                if views[*id] == View::Topology {
                    15
                } else {
                    10
                }
            }
            Self::Split { first, second, .. } => first.weight(views) + second.weight(views),
        }
    }

    fn ratio_mut(&mut self, path: &[bool]) -> Option<&mut Option<u16>> {
        let Self::Split {
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return None;
        };
        match path.split_first() {
            None => Some(ratio),
            Some((side, tail)) => {
                if *side {
                    second.ratio_mut(tail)
                } else {
                    first.ratio_mut(tail)
                }
            }
        }
    }
}

pub(super) struct Workspace {
    pub views: Vec<View>,
    pub focused: usize,
    pub dragging: Option<usize>,
    tree: Tile,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            views: vec![View::Topology, View::Inspector],
            focused: 0,
            dragging: None,
            tree: Tile::split(Axis::Auto, Tile::Pane(0), Tile::Pane(1)),
        }
    }
}

pub(super) struct Split {
    pub panes: Vec<Rect>,
    pub dividers: Vec<Rect>,
    pub stacked: Vec<bool>,
    bounds: Vec<Rect>,
    paths: Vec<Vec<bool>>,
}

impl Workspace {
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
    }

    pub fn can_add(&self) -> bool {
        self.views.len() < View::ALL.len()
    }

    pub fn insert_after(&mut self, pane: usize) {
        if let Some(view) = View::ALL
            .into_iter()
            .find(|view| !self.views.contains(view))
        {
            self.insert(pane, view, Axis::Auto);
        }
    }

    fn insert(&mut self, pane: usize, view: View, axis: Axis) -> usize {
        let id = self.views.len();
        *self.tree.pane_mut(pane).expect("pane exists") =
            Tile::split(axis, Tile::Pane(pane), Tile::Pane(id));
        self.views.push(view);
        id
    }

    pub fn close(&mut self, pane: usize) {
        if self.views.len() <= 1 {
            return;
        }
        self.tree = self.tree.clone().remove(pane).expect("another pane exists");
        self.views.remove(pane);
        self.focused = if self.focused > pane {
            self.focused - 1
        } else {
            self.focused.min(self.views.len() - 1)
        };
        self.dragging = None;
    }

    pub fn show_traffic(&mut self) {
        let pane = self
            .views
            .iter()
            .position(|view| *view == View::Traffic)
            .unwrap_or_else(|| self.insert(self.last(), View::Traffic, Axis::Rows));
        self.focused = pane;
    }

    pub fn last(&self) -> usize {
        let mut last = 0;
        self.tree.visit(&mut |id| last = id);
        last
    }

    pub fn show_inspector(&mut self) -> usize {
        if let Some(pane) = self.views.iter().position(|view| *view == View::Inspector) {
            return pane;
        }
        let pane = (0..self.views.len())
            .find(|pane| *pane != self.focused && self.views[*pane] != View::Traffic);
        if let Some(pane) = pane {
            self.views[pane] = View::Inspector;
            pane
        } else {
            self.insert(self.last(), View::Inspector, Axis::Auto)
        }
    }

    pub fn focus_next(&mut self, reverse: bool) {
        let mut order = Vec::with_capacity(self.views.len());
        self.tree.visit(&mut |id| order.push(id));
        let index = order.iter().position(|id| *id == self.focused).unwrap_or(0);
        self.focused = order[(index + if reverse { order.len() - 1 } else { 1 }) % order.len()];
    }

    pub fn dock(&mut self, source: usize, target: usize, bounds: Rect, point: Position) {
        if source == target || bounds.is_empty() {
            return;
        }
        let side = |offset: u16, span: u16| {
            if offset < (span / 4).max(1) {
                -1
            } else if offset >= span - (span / 4).max(1) {
                1
            } else {
                0
            }
        };
        let vertical = side(point.y.saturating_sub(bounds.y), bounds.height);
        let horizontal = side(point.x.saturating_sub(bounds.x), bounds.width);
        let (axis, before) = if vertical != 0 {
            (Axis::Rows, vertical < 0)
        } else if horizontal != 0 {
            (Axis::Columns, horizontal < 0)
        } else {
            self.views.swap(source, target);
            self.focused = target;
            return;
        };
        let view = self.views[source];
        self.close(source);
        let target = target - usize::from(source < target);
        let id = self.views.len();
        let moving = Tile::Pane(id);
        let anchor = Tile::Pane(target);
        let (first, second) = if before {
            (moving, anchor)
        } else {
            (anchor, moving)
        };
        *self.tree.pane_mut(target).expect("drop target exists") = Tile::split(axis, first, second);
        self.views.push(view);
        self.focused = id;
    }

    pub fn resize_by(&mut self, area: Rect, percent: i32) {
        let layout = self.layout(area);
        let mut choices = layout.paths.iter().enumerate().filter(|(_, path)| {
            let mut tile = &self.tree;
            for side in path.iter().copied() {
                let Tile::Split { first, second, .. } = tile else {
                    return false;
                };
                tile = if side { second } else { first };
            }
            tile.contains(self.focused)
        });
        let Some((id, _)) = choices.next_back() else {
            return;
        };
        let divider = layout.dividers[id];
        let stacked = layout.stacked[id];
        let span = if stacked {
            layout.bounds[id].height
        } else {
            layout.bounds[id].width
        };
        let delta = i32::from(span) * percent / 100;
        let slide = |value: u16| (i32::from(value) + delta).clamp(0, i32::from(u16::MAX)) as u16;
        let point = if stacked {
            Position::new(divider.x, slide(divider.y))
        } else {
            Position::new(slide(divider.x), divider.y)
        };
        self.resize_at(area, id, point);
    }

    pub fn resize_at(&mut self, area: Rect, divider: usize, point: Position) {
        let layout = self.layout(area);
        let Some(bounds) = layout.bounds.get(divider) else {
            return;
        };
        let (offset, span, threshold) = if layout.stacked[divider] {
            (point.y.saturating_sub(bounds.y), bounds.height, 3)
        } else {
            (point.x.saturating_sub(bounds.x), bounds.width, 17)
        };
        let available = span.saturating_sub(1);
        let minimum = threshold.min(available / 2);
        let cells = offset.clamp(minimum, available - minimum);
        let next = (u32::from(cells) * 10_000).div_ceil(u32::from(available.max(1))) as u16;
        if let Some(ratio) = self.tree.ratio_mut(&layout.paths[divider]) {
            *ratio = Some(next);
        }
    }

    pub fn layout(&self, area: Rect) -> Split {
        let mut result = Split {
            panes: vec![Rect::default(); self.views.len()],
            dividers: Vec::new(),
            stacked: Vec::new(),
            bounds: Vec::new(),
            paths: Vec::new(),
        };
        self.place(&self.tree, area, &mut Vec::new(), &mut result);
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
        let stacked = match axis {
            Axis::Rows => true,
            Axis::Columns => false,
            Axis::Auto => area.width < 60,
        };
        let span = if stacked { area.height } else { area.width };
        let gap = u16::from(span >= 3);
        let available = span - gap;
        let threshold = if stacked { 3 } else { 17 };
        let minimum = threshold.min(available / 2);
        let first_cells = if let Some(ratio) = ratio {
            (u32::from(available) * u32::from(*ratio) + 5000) / 10_000
        } else if self.views.len() == 2
            && !stacked
            && first.contains(
                self.views
                    .iter()
                    .position(|view| *view == View::Topology)
                    .unwrap_or(usize::MAX),
            )
        {
            52.max(u32::from(available) * 56 / 100)
        } else {
            let a = u32::from(first.weight(&self.views));
            let b = u32::from(second.weight(&self.views));
            u32::from(available) * a / (a + b)
        } as u16;
        let at = first_cells.clamp(minimum, available - minimum);
        let segment = |offset, length| {
            if stacked {
                Rect::new(area.x, area.y + offset, area.width, length)
            } else {
                Rect::new(area.x + offset, area.y, length, area.height)
            }
        };
        result.dividers.push(segment(at, gap));
        result.stacked.push(stacked);
        result.bounds.push(area);
        result.paths.push(path.clone());
        path.push(false);
        self.place(first, segment(0, at), path, result);
        path.pop();
        path.push(true);
        self.place(second, segment(at + gap, available - at), path, result);
        path.pop();
    }
}
