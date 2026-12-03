use crate::{
    action_ui::button,
    center, theme,
    ui::{dialog_inset, panel},
};
use ratatui::{
    layout::{Constraint, Layout, Position, Rect},
    text::Line,
    widgets::{block::Padding, Clear, Paragraph, Wrap},
    Frame,
};

const PAGES: &[(&str, &[&str])] = &[
    ("Find your way", &[
        "Click a canvas object to inspect it. Use Scope to show a namespace and its descendants. Drag to pan, use + or - to zoom, and press 0 to fit.",
        "Open Namespace with n to switch scopes. Dots in names such as lab.router create visual groups. Use + in a pane title to choose a view to add. Drag a pane title onto another pane to move or stack it.",
        "To explore without applying changes, start the app with sudo and --demo. The following pages walk through a small live lab.",
    ]),
    ("Create a two-namespace lab", &[
        "Press c or click Create at the bottom. Choose Namespace, then Create namespace. Enter lab-a and run the command. Repeat for lab-b.",
        "The app selects each new namespace after creation. Press c to start another Create action.",
        "Choose Create → Interface → Create veth pair. Set the endpoint to a0 in lab-a and the peer to b0 in lab-b.",
    ]),
    ("Connect and inspect", &[
        "Follow the solid veth line between its endpoints, or select an endpoint and press Enter. Click a pane title for Network Explorer or drag the divider to resize.",
        "Use Set → Interface → Set link state to bring a0 and b0 UP in their respective namespaces.",
        "Use Add → IP address → Add address to give a0 192.0.2.1/24 and b0 192.0.2.2/24. Select an interface to see its addresses and routes in the inspector.",
    ]),
    ("Configure and run actions", &[
        "Edit each value in its row. Click a field or press Tab to move to it. Left and Right cycle choices.",
        "The command strip below the form updates as you edit. Enter or Run executes the command when its required fields are filled.",
        "After submitting an action, press 4 or choose Output in the toolbar to see the result.",
    ]),
    ("Check routes and connectivity", &[
        "Press 2 for routes and 3 for rules. Click a route in Inspector to highlight its row in Network Explorer and its interfaces in Topology. Press j for JSON.",
        "Inspect → IP address → Ping from lab-a to 192.0.2.2 checks reachability. Inspect → Route → Route lookup shows the route Linux would choose.",
        "Use Add for a route or policy rule, and Set for route replacement or forwarding settings.",
    ]),
    ("Use native commands and clean up", &[
        "Press : to open the native command bar. Try ip -br address show. The command strip shows the effective namespace. Enter runs the command.",
        "When you finish the lab, use Remove → Namespace → Delete namespace for lab-a and lab-b. Deleting the active namespace selects current.",
        "Use ? for keyboard shortcuts and t to reopen this tour.",
    ]),
];

#[derive(Default)]
pub(super) struct Tour {
    page: usize,
    scroll: u16,
}

#[derive(Default)]
pub(super) struct HitAreas {
    back: Rect,
    next: Rect,
    close: Rect,
    pub max_scroll: u16,
}

impl Tour {
    pub fn advance(&mut self) -> bool {
        if self.page + 1 == PAGES.len() {
            return false;
        }
        self.page += 1;
        self.scroll = 0;
        true
    }

    pub fn back(&mut self) {
        if self.page > 0 {
            self.page -= 1;
            self.scroll = 0;
        }
    }

    pub fn scroll(&mut self, delta: i32, maximum: u16) {
        self.scroll =
            (i32::from(self.scroll.min(maximum)) + delta).clamp(0, i32::from(maximum)) as u16;
    }

    pub fn click(&mut self, point: Position, hits: &HitAreas) -> bool {
        if hits.close.contains(point) {
            return false;
        }
        if hits.next.contains(point) {
            return self.advance();
        }
        if hits.back.contains(point) {
            self.back();
        }
        true
    }
}

pub(super) fn render(frame: &mut Frame, area: Rect, tour: &Tour) -> HitAreas {
    let mut hits = HitAreas::default();
    let (title, paragraphs) = PAGES[tour.page];
    let mut lines = vec![Line::styled(title, theme::HEADING), Line::raw("")];
    for (index, paragraph) in paragraphs.iter().enumerate() {
        if index > 0 {
            lines.push(Line::raw(""));
        }
        lines.push(Line::raw(*paragraph));
    }
    let content = Paragraph::new(lines).wrap(Wrap { trim: true });
    let width = area.width.saturating_sub(2).min(78);
    let pad = dialog_inset(width);
    let content_rows = content.line_count(width.saturating_sub(2 + 2 * pad)) as u16;
    let available = area.height.saturating_sub(2);
    let gap = u16::from(available >= 7);
    let modal = center(area, width, (content_rows + 3 + gap).min(available));
    let border = panel(
        format!(" Tour · {} of {} ", tour.page + 1, PAGES.len()),
        true,
    )
    .padding(Padding::horizontal(pad));
    let inner = border.inner(modal);
    frame.render_widget(Clear, modal);
    frame.render_widget(border, modal);
    if inner.height < 2 {
        return hits;
    }
    let [body, _, footer] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(gap),
        Constraint::Length(1),
    ])
    .areas(inner);
    hits.max_scroll = content
        .line_count(body.width)
        .saturating_sub(usize::from(body.height))
        .min(usize::from(u16::MAX)) as u16;
    frame.render_widget(content.scroll((tour.scroll.min(hits.max_scroll), 0)), body);

    hits.close = button(frame, footer, 0, "[ Close · Esc ]");
    if tour.page > 0 {
        hits.back = button(frame, footer, hits.close.width + 1, "[ Back ]");
    }
    let label = if tour.page + 1 == PAGES.len() {
        "[ Done ]"
    } else {
        "[ Next ]"
    };
    hits.next = button(frame, footer, hits.close.width + hits.back.width + 2, label);
    hits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_advance_to_completion_and_go_back_without_underflow() {
        let mut tour = Tour::default();
        tour.back();
        assert_eq!(tour.page, 0);
        for page in 1..PAGES.len() {
            assert!(tour.advance());
            assert_eq!(tour.page, page);
        }
        assert!(!tour.advance());
        tour.back();
        assert_eq!(tour.page, PAGES.len() - 2);
    }
}
