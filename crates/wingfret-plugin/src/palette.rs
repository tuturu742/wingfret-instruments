//! The Wingfret palette (`docs/palette.md`): Spinus's neutrals with Wingfret's amber accent.

use egui::Color32;

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

// Interface.
pub const BG: Color32 = hex(0x1e2227);
pub const PANEL: Color32 = hex(0x2a2f36);
pub const RAISED: Color32 = hex(0x343a42);
pub const HOVER: Color32 = hex(0x3e454e);
pub const BORDER: Color32 = hex(0x14171b);
pub const TEXT: Color32 = hex(0xe6e9ec);
pub const DIM: Color32 = hex(0x9aa3ad);
pub const ACCENT: Color32 = hex(0xe8a33c);
pub const ACCENT_INK: Color32 = hex(0xa8620c);
pub const ACCENT_ALT: Color32 = hex(0x5c8dd6);
pub const DANGER: Color32 = hex(0xe05252);

// Instrument drawing.
pub const BODY: Color32 = hex(0x3a414b);
pub const BODY_EDGE: Color32 = hex(0x56606c);
pub const BOARD: Color32 = hex(0x3a2f2b);
pub const FRET: Color32 = hex(0xb8bdc6);
pub const NUT: Color32 = hex(0xe6e1d3);
pub const INLAY: Color32 = hex(0x8e959f);
pub const STRING: Color32 = hex(0xd5d8de);
pub const WOUND: Color32 = hex(0xc9b38a);
pub const PICKUP: Color32 = BORDER;

/// Every colour by its name in `docs/palette.md`.
pub const ALL: [(&str, Color32); 20] = [
    ("BG", BG),
    ("PANEL", PANEL),
    ("RAISED", RAISED),
    ("HOVER", HOVER),
    ("BORDER", BORDER),
    ("TEXT", TEXT),
    ("DIM", DIM),
    ("ACCENT", ACCENT),
    ("ACCENT_INK", ACCENT_INK),
    ("ACCENT_ALT", ACCENT_ALT),
    ("DANGER", DANGER),
    ("BODY", BODY),
    ("BODY_EDGE", BODY_EDGE),
    ("BOARD", BOARD),
    ("FRET", FRET),
    ("NUT", NUT),
    ("INLAY", INLAY),
    ("STRING", STRING),
    ("WOUND", WOUND),
    ("PICKUP", PICKUP),
];

/// The egui look: dark, Spinus's neutrals, amber for what is active.
pub fn visuals() -> egui::Visuals {
    use egui::Stroke;
    let mut v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, BORDER);
    v.faint_bg_color = PANEL;
    v.extreme_bg_color = BORDER;
    v.hyperlink_color = ACCENT_ALT;
    v.error_fg_color = DANGER;
    v.warn_fg_color = ACCENT;
    v.selection.bg_fill = ACCENT.gamma_multiply(0.6);
    v.selection.stroke = Stroke::new(1.0, TEXT);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = PANEL;
    w.noninteractive.weak_bg_fill = PANEL;
    w.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    w.noninteractive.fg_stroke = Stroke::new(1.0, DIM);
    for (s, fill) in [(&mut w.inactive, RAISED), (&mut w.hovered, HOVER), (&mut w.open, HOVER)] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.fg_stroke = Stroke::new(1.0, TEXT);
    }
    w.hovered.bg_stroke = Stroke::new(1.0, DIM);
    w.active.bg_fill = ACCENT.gamma_multiply(0.75);
    w.active.weak_bg_fill = ACCENT.gamma_multiply(0.75);
    w.active.bg_stroke = Stroke::new(1.0, ACCENT);
    w.active.fg_stroke = Stroke::new(1.5, BG);
    v
}

#[cfg(test)]
mod tests {
    #[test]
    fn matches_the_palette_document() {
        let doc = include_str!("../../../docs/palette.md");
        let mut seen = 0;
        for line in doc.lines() {
            let cells: Vec<&str> = line.split('|').map(|c| c.trim().trim_matches('`')).collect();
            if cells.len() < 3 || !cells[2].starts_with('#') {
                continue;
            }
            let (name, hex) = (cells[1], cells[2]);
            let c = super::ALL
                .iter()
                .find(|(n, _)| *n == name)
                .unwrap_or_else(|| panic!("{name} is in docs/palette.md but not in palette.rs"))
                .1;
            assert_eq!(hex, format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b()), "{name}");
            seen += 1;
        }
        assert_eq!(seen, super::ALL.len(), "every colour is documented");
    }

    #[test]
    fn the_logo_uses_the_palette() {
        let tool = include_str!("../../../design/tools/make_logo.py");
        for name in ["ACCENT", "ACCENT_INK", "BG"] {
            let c = super::ALL.iter().find(|(n, _)| *n == name).unwrap().1;
            let hex = format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b());
            assert!(tool.contains(&hex), "make_logo.py does not use {name} {hex}");
        }
    }
}
