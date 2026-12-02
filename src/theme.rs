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
const LINK_UP: Color = Color::LightGreen;
const LINK_DOWN: Color = Color::Indexed(196);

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
        "UP" => HEADING.fg(LINK_UP),
        "DOWN" | "LOWERLAYERDOWN" | "NOTPRESENT" => HEADING.fg(LINK_DOWN),
        _ => MUTED,
    }
}

use serde::{Deserialize, Serialize};

pub const ROLE_NAMES: [&str; 9] = [
    "Focus",
    "Border",
    "Warning",
    "Error",
    "Address",
    "Gateway",
    "Interface",
    "Link up",
    "Link down",
];
pub const SWATCHES: [[u8; 3]; 16] = [
    [0, 0, 0],
    [128, 128, 128],
    [192, 192, 192],
    [255, 255, 255],
    [255, 85, 85],
    [255, 170, 0],
    [255, 255, 85],
    [85, 255, 85],
    [0, 170, 170],
    [85, 255, 255],
    [85, 170, 255],
    [85, 85, 255],
    [170, 85, 255],
    [255, 85, 255],
    [255, 170, 170],
    [170, 255, 170],
];
const ORIGINAL: [Color; ROLE_NAMES.len()] = [
    Color::Cyan,
    Color::DarkGray,
    Color::Yellow,
    Color::LightRed,
    Color::LightCyan,
    Color::LightMagenta,
    Color::LightBlue,
    LINK_UP,
    LINK_DOWN,
];
const PATH: &str = "/var/lib/vis-virt-net/theme.json";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Palette {
    pub colors: [[u8; 3]; ROLE_NAMES.len()],
    pub bold_headings: bool,
}
impl Default for Palette {
    fn default() -> Self {
        Self {
            colors: [
                [0, 170, 170],
                [85, 85, 85],
                [255, 255, 0],
                [255, 85, 85],
                [85, 255, 255],
                [255, 85, 255],
                [85, 170, 255],
                [85, 255, 85],
                [255, 85, 85],
            ],
            bold_headings: true,
        }
    }
}
impl Palette {
    pub fn preset(index: usize) -> Self {
        match index % 3 {
            1 => Self {
                colors: [
                    [255, 190, 80],
                    [130, 100, 80],
                    [255, 220, 90],
                    [255, 100, 100],
                    [150, 220, 230],
                    [220, 150, 240],
                    [130, 190, 255],
                    [120, 230, 130],
                    [255, 110, 105],
                ],
                bold_headings: true,
            },
            2 => Self {
                colors: [
                    [120, 220, 160],
                    [90, 110, 100],
                    [255, 210, 100],
                    [255, 110, 120],
                    [150, 220, 240],
                    [220, 160, 240],
                    [150, 190, 255],
                    [120, 220, 160],
                    [255, 110, 120],
                ],
                bold_headings: false,
            },
            _ => Self::default(),
        }
    }
    pub fn load() -> std::io::Result<Self> {
        let data = std::fs::read(PATH)?;
        serde_json::from_slice(&data).map_err(std::io::Error::other)
    }
    pub fn save(&self) -> std::io::Result<()> {
        use std::{fs, io::Write, os::unix::fs::OpenOptionsExt, path::Path};
        let path = Path::new(PATH);
        let directory = path.parent().expect("theme path has a parent");
        fs::create_dir_all(directory)?;
        let temporary = directory.join(format!(".theme-{}.tmp", std::process::id()));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        let result = (|| {
            serde_json::to_writer_pretty(&mut file, self)?;
            file.write_all(b"\n")?;
            fs::rename(&temporary, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(temporary);
        }
        result
    }
    pub fn color(&self, role: usize) -> Color {
        let [r, g, b] = self.colors[role];
        Color::Rgb(r, g, b)
    }
    pub fn recolor(&self, buffer: &mut ratatui::buffer::Buffer) {
        for cell in &mut buffer.content {
            for (original, rgb) in ORIGINAL.iter().zip(self.colors) {
                if cell.fg == *original {
                    cell.fg = Color::Rgb(rgb[0], rgb[1], rgb[2]);
                    break;
                }
            }
            if !self.bold_headings {
                cell.modifier.remove(Modifier::BOLD);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};

    #[test]
    fn palette_round_trips_and_recolors_semantic_roles() {
        let mut palette = Palette::preset(1);
        palette.colors[0] = [12, 34, 56];
        let json = serde_json::to_vec(&palette).unwrap();
        assert_eq!(serde_json::from_slice::<Palette>(&json).unwrap(), palette);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 2, 1));
        buffer[(0, 0)].fg = FOCUS;
        buffer[(1, 0)].fg = LINK_DOWN;
        palette.recolor(&mut buffer);
        assert_eq!(buffer[(0, 0)].fg, Color::Rgb(12, 34, 56));
        assert_eq!(buffer[(1, 0)].fg, palette.color(8));
    }
}
