use ratatui::style::{Color, Modifier, Style};

pub const FOCUS: Color = Color::Cyan;
pub const WARNING: Color = Color::Yellow;
pub const ERROR: Color = Color::LightRed;
pub const BORDER: Color = Color::DarkGray;

pub const MUTED: Style = Style::new().add_modifier(Modifier::DIM);
pub const HEADING: Style = Style::new().add_modifier(Modifier::BOLD);
pub const FOCUSED: Style = HEADING.fg(FOCUS);
pub const SELECTED: Style = Style::new().add_modifier(Modifier::REVERSED);
pub const ADDRESS: Style = HEADING.fg(Color::LightCyan);
pub const GATEWAY: Style = HEADING.fg(Color::LightMagenta);
pub const INTERFACE: Style = HEADING.fg(Color::LightBlue);

pub fn network_field(key: &str, value: &str) -> Style {
    match key {
        "dst" | "src" | "prefsrc" | "from" | "to" | "local" if value != "all" => ADDRESS,
        "gateway" | "via" => GATEWAY,
        "dev" | "iif" | "oif" => INTERFACE,
        _ => Style::new(),
    }
}

pub fn link_state(state: &str) -> Style {
    match state {
        "UP" => HEADING.fg(Color::LightGreen),
        "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => HEADING.fg(Color::LightRed),
        _ => MUTED,
    }
}
