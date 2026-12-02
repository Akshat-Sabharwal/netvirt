use ratatui::layout::{Position, Rect};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum View {
    Topology,
    Inspector,
    Explorer,
}

impl View {
    pub const ALL: [Self; 3] = [Self::Topology, Self::Inspector, Self::Explorer];

    pub fn label(self) -> &'static str {
        match self {
            Self::Topology => "Topology",
            Self::Inspector => "Inspector",
            Self::Explorer => "Network Explorer",
        }
    }
}

pub(super) struct Workspace {
    pub views: Vec<View>,
    pub focused: usize,
    pub dragging: Option<usize>,
    split: Option<u16>,
    triple: Option<[u16; 2]>,
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            views: vec![View::Topology, View::Inspector],
            focused: 0,
            dragging: None,
            split: None,
            triple: None,
        }
    }
}

#[derive(Default)]
pub(super) struct Split {
    pub panes: Vec<Rect>,
    pub dividers: Vec<Rect>,
    pub stacked: bool,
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

    pub fn toggle_third(&mut self) {
        if self.views.len() == 3 {
            self.views.pop();
            self.focused = self.focused.min(1);
        } else {
            let missing = View::ALL
                .into_iter()
                .find(|view| !self.views.contains(view))
                .expect("a view is available for the third pane");
            self.views.push(missing);
        }
        self.dragging = None;
    }

    pub fn show_inspector(&mut self) -> usize {
        if let Some(pane) = self.views.iter().position(|view| *view == View::Inspector) {
            return pane;
        }
        let pane = 1 - self.focused;
        self.views[pane] = View::Inspector;
        pane
    }

    pub fn focus_next(&mut self, reverse: bool) {
        let len = self.views.len();
        self.focused = (self.focused + if reverse { len - 1 } else { 1 }) % len;
    }

    pub fn resize_by(&mut self, area: Rect, percent: i32) {
        let layout = self.layout(area);
        let divider = self.focused.min(layout.dividers.len() - 1);
        let bounds = layout.dividers[divider];
        let shift = |position, span| {
            (i32::from(position) + i32::from(span) * percent / 100).clamp(0, i32::from(u16::MAX))
                as u16
        };
        let point = if layout.stacked {
            Position::new(bounds.x, shift(bounds.y, area.height))
        } else {
            Position::new(shift(bounds.x, area.width), bounds.y)
        };
        self.resize_at(area, divider, point);
    }

    pub fn resize_at(&mut self, area: Rect, divider: usize, point: Position) {
        let layout = self.layout(area);
        let stacked = layout.stacked;
        let start = |rect: Rect| {
            if stacked {
                rect.y.saturating_sub(area.y)
            } else {
                rect.x.saturating_sub(area.x)
            }
        };
        let sizes = self.sizes(area, stacked);
        let mut positions: Vec<_> = layout
            .dividers
            .iter()
            .map(|bounds| start(*bounds))
            .collect();
        let lower = start(layout.panes[divider]) + sizes.minimum;
        let upper = start(layout.panes[divider + 1])
            + if stacked {
                layout.panes[divider + 1].height
            } else {
                layout.panes[divider + 1].width
            };
        positions[divider] = start(Rect::new(point.x, point.y, 0, 0)).clamp(
            lower.min(upper),
            upper
                .saturating_sub(sizes.minimum + sizes.handle)
                .max(lower.min(upper)),
        );
        let ratio = |index: usize| {
            let cells = u32::from(positions[index].saturating_sub(index as u16 * sizes.handle));
            (cells * 10_000 / u32::from(sizes.space.max(1))) as u16
        };
        if positions.len() == 1 {
            self.split = Some(ratio(0));
        } else {
            self.triple = Some([ratio(0), ratio(1)]);
        }
    }

    pub fn layout(&self, area: Rect) -> Split {
        let stacked = area.width < if self.views.len() == 3 { 96 } else { 60 };
        let Sizes {
            space,
            minimum,
            handle,
        } = self.sizes(area, stacked);
        let ratios = self.ratios(area, stacked);
        let place = |offset, length| {
            if stacked {
                Rect::new(area.x, area.y + offset, area.width, length)
            } else {
                Rect::new(area.x + offset, area.y, length, area.height)
            }
        };
        let mut result = Split {
            stacked,
            ..Split::default()
        };
        let mut previous = 0;
        for (index, ratio) in ratios.into_iter().take(self.views.len()).enumerate() {
            let remaining = (self.views.len() - index - 1) as u16;
            let end = if remaining == 0 {
                space
            } else {
                ((u32::from(space) * u32::from(ratio) + 5000) / 10_000) as u16
            }
            .clamp(previous + minimum, space - minimum * remaining);
            let offset = index as u16 * handle;
            result.panes.push(place(previous + offset, end - previous));
            if remaining > 0 {
                result.dividers.push(place(end + offset, handle));
            }
            previous = end;
        }
        result
    }

    fn sizes(&self, area: Rect, stacked: bool) -> Sizes {
        let count = self.views.len() as u16;
        let span = if stacked { area.height } else { area.width };
        let handle = u16::from(span >= count - 1);
        let space = span - handle * (count - 1);
        let minimum = (if stacked { 3 } else { 17 }).min(space / count);
        Sizes {
            space,
            minimum,
            handle,
        }
    }

    fn ratios(&self, area: Rect, stacked: bool) -> [u16; 3] {
        if self.views.len() == 3 {
            if let Some([first, second]) = self.triple {
                return [first, second, 10_000];
            }
            let mut sum = 0;
            return std::array::from_fn(|index| {
                sum += if self.views[index] == View::Topology && !stacked {
                    4800
                } else if stacked {
                    3333
                } else {
                    2600
                };
                sum
            });
        }
        let first = self.split.unwrap_or_else(|| {
            let browser = if stacked {
                5600
            } else {
                (520_000 / u32::from(area.width - 1)).max(5600) as u16
            };
            match self.views[..] {
                [View::Topology, _] => browser,
                [_, View::Topology] => 10_000 - browser,
                _ => 5000,
            }
        });
        [first, 10_000, 10_000]
    }
}

struct Sizes {
    space: u16,
    minimum: u16,
    handle: u16,
}
