use crate::{step, theme, ui::panel};
use crossterm::event::KeyCode;
use ratatui::{
    layout::{Constraint, Layout, Margin, Position, Rect},
    text::Line,
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

struct Topic {
    group: &'static str,
    title: &'static str,
    sections: &'static [(&'static str, &'static str)],
}

const TOPICS: &[Topic] = &[
    Topic { group: "Workspace", title: "Layout and navigation", sections: &[
        ("Open and arrange views", "Use [+] or P to add a view, [×] or X to close one, and p to change the focused pane’s view. Tab and Shift+Tab move focus. L previews layouts. Z maximizes or restores a pane."),
        ("Move and resize", "Drag a title onto another pane to swap it or near an edge to dock. Shift+drag forces a swap. M starts keyboard move mode. Tab and Shift+Tab cycle targets, arrows pick an edge, Space selects swap, and Enter applies it. Drag the right or bottom divider to resize a pane. Its leading edge stays fixed and panes beyond it slide. Alt+arrows moves the nearest divider."),
        ("Small terminals", "When a layout cannot fit, the workspace uses a compact arrangement. If only one pane fits, use Tab and Shift+Tab to cycle panes. Widen the terminal to restore the saved layout."),
    ] },
    Topic { group: "Workspace", title: "Scopes and selection", sections: &[
        ("Shared scope", "Use n in the workspace or g in a network pane. A scope change updates the linked panes. Within a pane’s Scope picker, Space selects This pane only. Follow shared scope links it again."),
        ("Selection", "A click on a link, namespace, route, or connection changes the inspected object. Click empty space in Topology to clear it. Dotted names appear in groups, and a scoped topology includes descendants."),
    ] },
    Topic { group: "Panes", title: "Topology", sections: &[
        ("Move around the canvas", "Drag to pan, use Ctrl+wheel or − and + to zoom, and press 0 to fit. Use brackets to cycle objects, and Home to reveal the current selection."),
        ("Focus and inspect", "Select a frame and press f or Enter to focus its scope. Backspace returns to the overview. Click interface labels or IP, RT, and RP badges to inspect the associated resources. Moving dots show activity inferred from link counters."),
    ] },
    Topic { group: "Panes", title: "Network Explorer", sections: &[
        ("Navigate the tree", "Arrow keys move through rows and expand or collapse branches. Enter follows a peer or routing device. Click the disclosure marker to expand a branch and click a row to inspect it."),
        ("Narrow the tree", "Use g or the Scope picker to browse one namespace or a group. The tree and Inspector can use independent scopes."),
    ] },
    Topic { group: "Panes", title: "Inspector", sections: &[
        ("Read metadata", "Select a network object to see its details. Press j to toggle JSON. Press 1 for namespace details, 2 for routes, and 3 for policy rules. Arrow keys and Page Up/Down scroll."),
        ("Follow routes", "Clickable route rows reveal the route and its egress in Explorer and Topology. The Scope picker can keep Inspector on an independent namespace."),
    ] },
    Topic { group: "Panes", title: "Traffic", sections: &[
        ("Record and select", "Press F7 for packet history. Live recording starts by default and covers the shared scope and any independent Traffic scope. F2 pauses and resumes it. The packet list follows selection within scope. Press v for the whole scope."),
        ("Filter and inspect", "Press / for guided filters or F5 for expressions. Use Tab and Shift+Tab to cycle suggestions, arrows to move between fields, and Enter to apply. Ctrl-X clears the guided form. F3 changes the sort order. Select a packet and press Enter. Tab and Shift+Tab switch between Summary and Bytes. Arrow keys or Page Up/Down page through the hex view."),
        ("Capture a specific interface", "Select an interface and press F6 to open manual capture. Press F2 to start or stop it. The capture retains frames for the current session until cache cleanup."),
        ("Export and archive", "Open Export in Traffic or press F4 while it is focused. Choose filtered packets, the complete packet history, or a network inventory export. The up and down arrows choose the export type. Tab and Shift+Tab cycle file path completions. Enter saves. Packet history is stored on disk; the in-memory cache clears every four hours and ends with the session."),
    ] },
    Topic { group: "Panes", title: "Command output", sections: &[
        ("Review a command", "Press 4 to open the latest command output alongside Inspector. Add the view from the pane picker to keep it open. Use arrows or Page Up/Down to scroll long output."),
    ] },
    Topic { group: "Panes", title: "Guides", sections: &[
        ("Keep documentation open", "Press F1 or click Guides to open this full-screen reference. Use arrows to pick a topic and Enter to read it. Left or Backspace returns to topics. Press p from the full-screen guide to open it as a pane."),
    ] },
    Topic { group: "Actions", title: "Guided forms", sections: &[
        ("Choose an operation", "The bottom row opens Create (c), Add (a), Set (s), Connect (w), Remove (d), and Inspect (i). Choose a resource, then its operation. Escape moves back."),
        ("Edit fields and run", "Use up and down to change fields, Tab and Shift+Tab to cycle suggestions, and Ctrl-U to clear text. You can click a suggestion. Review the command below the form and press Enter to run it. Press 4 to review the result."),
        ("Work within a scope", "Available namespaces and interfaces follow the focused pane’s scope. Select an interface to fill it in. Clear the selection on the canvas to choose from the namespace or group."),
    ] },
    Topic { group: "Actions", title: "Native command bar", sections: &[
        ("Enter a command", "Press : to open the command bar. Tab and Shift+Tab cycle suggestions, arrows choose an entry, and clicking a suggestion fills it. Enter runs the previewed command. Escape closes the editor."),
        ("Command context", "The focused pane determines the default namespace. An explicit namespace option on ip takes priority. The command preview shows which command will run. Press 4 to check the output."),
    ] },
    Topic { group: "Configuration", title: "Theme and shortcuts", sections: &[
        ("Customize the display", "Press C or open Config. Choose a preset with 1–3, select a role with up and down, and click a color swatch. Left and right select an RGB channel. + and − adjust it, and b toggles bold headings."),
        ("Find a shortcut", "Press ? for the categorized key reference. Scroll with the arrows or Page Up/Down. Home and End jump to the start and end, and Escape closes it."),
    ] },
    Topic { group: "Workflows", title: "Build and inspect a lab", sections: &[
        ("Create the workspace", "Choose Create → Namespace to build a network stack or Create → Host for a standalone virtual device. Use dotted names for groups. Use Create namespace group for an empty folder. Select the scope to see the lab’s descendants."),
        ("Build and verify", "Choose Create → Interface → Create veth pair. Fill in both endpoint names and namespaces. Use Set link state and Add address to configure them. Inspect the result in Topology and Explorer, then use the Ping action from the appropriate pane scope."),
    ] },
    Topic { group: "Workflows", title: "Trace and save traffic", sections: &[
        ("Find a flow", "Open Traffic with F7 and select a connection in Topology. Use / to choose a protocol and endpoint. Press Enter on a matching packet, then Tab to inspect its bytes."),
        ("Save the evidence", "Press F4 in Traffic to export only the filtered records or archive the full recording. The file is a separate copy. Leave the Traffic pane open to continue observing the live list."),
    ] },
];

#[derive(Default)]
pub(super) struct Guide {
    selected: usize,
    reading: bool,
    scroll: usize,
}

#[derive(Default)]
pub(super) struct HitAreas {
    topics: Vec<(Rect, usize)>,
    pub back: Rect,
    pub open_pane: Rect,
    pub close: Rect,
    article: Rect,
    max_scroll: usize,
}

impl Guide {
    fn open(&mut self, index: usize) {
        self.selected = index;
        self.reading = true;
        self.scroll = 0;
    }

    fn scroll(&mut self, delta: isize, hits: &HitAreas) {
        self.scroll = self
            .scroll
            .min(hits.max_scroll)
            .saturating_add_signed(delta)
            .min(hits.max_scroll);
    }

    pub fn key(&mut self, code: KeyCode, hits: &HitAreas) -> bool {
        match code {
            KeyCode::Left | KeyCode::Backspace => self.reading = false,
            KeyCode::Enter | KeyCode::Right => self.open(self.selected),
            KeyCode::Up | KeyCode::Down if !self.reading => {
                self.selected = step(
                    self.selected,
                    if code == KeyCode::Up { -1 } else { 1 },
                    TOPICS.len(),
                );
            }
            KeyCode::Up => self.scroll(-1, hits),
            KeyCode::Down => self.scroll(1, hits),
            KeyCode::PageUp => self.scroll(-(hits.article.height as isize), hits),
            KeyCode::PageDown => self.scroll(hits.article.height as isize, hits),
            KeyCode::Home => {
                if self.reading {
                    self.scroll = 0;
                } else {
                    self.selected = 0;
                }
            }
            KeyCode::End => {
                if self.reading {
                    self.scroll = hits.max_scroll;
                } else {
                    self.selected = TOPICS.len() - 1;
                }
            }
            _ => return false,
        }
        true
    }

    pub fn cycle_topic(&mut self, reverse: bool) {
        let topic = crate::cycle_index(self.selected, reverse, TOPICS.len());
        if self.reading {
            self.open(topic);
        } else {
            self.selected = topic;
        }
    }

    pub fn mouse(&mut self, point: Position, down: bool, wheel: i32, hits: &HitAreas) {
        if wheel != 0 {
            if self.reading && hits.article.contains(point) {
                self.scroll((wheel * 3) as isize, hits);
            } else {
                self.selected = step(self.selected, wheel, TOPICS.len());
                self.reading = false;
            }
        } else if down && hits.back.contains(point) {
            self.reading = false;
        } else if let Some((_, index)) = hits
            .topics
            .iter()
            .find(|(row, _)| down && row.contains(point))
        {
            self.open(*index);
        }
    }
}

pub(super) fn render(frame: &mut Frame, area: Rect, guide: &Guide, fullscreen: bool) -> HitAreas {
    let mut hits = HitAreas::default();
    let (area, footer) = if fullscreen {
        let block = panel(" Guides ", true);
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let [content, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
        (content, footer)
    } else {
        (area, Rect::default())
    };
    if area.is_empty() {
        return hits;
    }
    let wide = area.width >= 75;
    let [index, article] = if wide {
        Layout::horizontal([Constraint::Length(28), Constraint::Min(0)]).areas(area)
    } else if guide.reading {
        [Rect::default(), area]
    } else {
        [area, Rect::default()]
    };
    if !index.is_empty() {
        let body = if wide {
            let divider = Block::default()
                .borders(Borders::RIGHT)
                .border_style(ratatui::style::Style::default().fg(theme::BORDER));
            let inner = divider.inner(index);
            frame.render_widget(divider, index);
            inner
        } else {
            index
        };
        let mut rows = Vec::new();
        let mut previous = "";
        for (i, topic) in TOPICS.iter().enumerate() {
            if topic.group != previous {
                rows.push((topic.group, None));
                previous = topic.group;
            }
            rows.push((topic.title, Some(i)));
        }
        let cursor = rows
            .iter()
            .position(|(_, topic)| *topic == Some(guide.selected))
            .unwrap_or(0);
        let first = cursor.saturating_sub(usize::from(body.height.saturating_sub(1)));
        for (offset, (label, topic)) in rows
            .into_iter()
            .skip(first)
            .take(usize::from(body.height))
            .enumerate()
        {
            let row = Rect::new(body.x, body.y + offset as u16, body.width, 1);
            let line = if let Some(i) = topic {
                hits.topics.push((row, i));
                let active = i == guide.selected;
                Line::styled(
                    format!(" {} {label}", if active { "▸" } else { " " }),
                    if active {
                        theme::SELECTED
                    } else {
                        Default::default()
                    },
                )
            } else {
                Line::styled(format!(" {label}"), theme::FOCUSED)
            };
            frame.render_widget(line, row);
        }
    }
    let article = article.inner(Margin::new(u16::from(article.width >= 20), 0));
    if !article.is_empty() {
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(article);
        if guide.reading {
            let topic = &TOPICS[guide.selected];
            let label = format!("‹ Topics   {} › {}", topic.group, topic.title);
            frame.render_widget(Line::styled(label, theme::FOCUSED), head);
            hits.back = Rect::new(head.x, head.y, head.width.min(9), 1);
            let mut lines = Vec::new();
            for (title, description) in topic.sections {
                lines.extend([
                    Line::default(),
                    Line::styled(*title, theme::HEADING),
                    Line::raw(*description),
                ]);
            }
            let text = Paragraph::new(lines).wrap(Wrap { trim: true });
            hits.article = body;
            hits.max_scroll = text
                .line_count(body.width)
                .saturating_sub(usize::from(body.height));
            frame.render_widget(
                text.scroll((guide.scroll.min(hits.max_scroll) as u16, 0)),
                body,
            );
        } else {
            frame.render_widget(
                Line::styled("Select a topic · ↑↓ and Enter", theme::MUTED),
                head,
            );
        }
    }
    if !footer.is_empty() {
        hits.open_pane = crate::action_ui::button(frame, footer, 1, "[ Open as pane · p ]");
        hits.close =
            crate::action_ui::button(frame, footer, hits.open_pane.width + 3, "[ Close · Esc ]");
    }
    hits
}
