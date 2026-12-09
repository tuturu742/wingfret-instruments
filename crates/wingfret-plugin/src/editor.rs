//! Plugin window: a code-drawn horizontal fretboard with live fingering, plus the main
//! performance controls.
//!
//! The neck, frets, strings, pickups and bridge are drawn from the instrument file in real-world
//! units: one pixels-per-millimetre scale for the whole instrument (architecture section 15).
//! Body and headstock vector assets arrive in M6; until then the body is a plain silhouette.

use crate::params::WingfretParams;
use crate::shared::{Shared, Snapshot};
use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use nice_plug::context::gui::GuiContext;
use nice_plug_egui::{NiceEguiApp, widgets};
use std::sync::Arc;
use wingfret_instrument::{InstrumentDef, PickupKind};
use wingfret_perform::Articulation;

pub const WINDOW_W: f32 = 1100.0;
pub const WINDOW_H: f32 = 380.0;

/// Neck dimensions not (yet) in the instrument file, millimetres.
const NUT_SPREAD_MM: f32 = 35.0;
const BRIDGE_SPREAD_MM: f32 = 52.0;
const BOARD_MARGIN_MM: f32 = 3.5;
/// How far the body silhouette extends past the bridge.
const BODY_TAIL_MM: f32 = 60.0;
/// Room left of the nut for string names.
const LEFT_PAD_PX: f32 = 34.0;

const INLAYS: [u32; 10] = [3, 5, 7, 9, 12, 15, 17, 19, 21, 24];

/// Colours: slate from the concept silhouettes, with one warm accent.
mod col {
    use egui::Color32;
    pub const BG: Color32 = Color32::from_rgb(0x1b, 0x20, 0x29);
    pub const PANEL: Color32 = Color32::from_rgb(0x25, 0x2d, 0x3a);
    pub const BODY: Color32 = Color32::from_rgb(0x2f, 0x39, 0x49);
    pub const BOARD: Color32 = Color32::from_rgb(0x3a, 0x2f, 0x2b);
    pub const FRET: Color32 = Color32::from_rgb(0xb8, 0xbd, 0xc6);
    pub const NUT: Color32 = Color32::from_rgb(0xe6, 0xe1, 0xd3);
    pub const INLAY: Color32 = Color32::from_rgb(0x8e, 0x95, 0xa3);
    pub const STRING: Color32 = Color32::from_rgb(0xd5, 0xd8, 0xde);
    pub const WOUND: Color32 = Color32::from_rgb(0xc9, 0xb3, 0x8a);
    pub const PICKUP: Color32 = Color32::from_rgb(0x12, 0x15, 0x1b);
    pub const TEXT: Color32 = Color32::from_rgb(0xc4, 0xcb, 0xd6);
    pub const DIM: Color32 = Color32::from_rgb(0x7d, 0x87, 0x97);
    pub const ACCENT: Color32 = Color32::from_rgb(0xe8, 0xa3, 0x3c);
}

pub struct Editor {
    params: Arc<WingfretParams>,
    shared: Arc<Shared>,
    inst: InstrumentDef,
    gui: Option<GuiContext>,
}

impl Editor {
    pub fn new(params: Arc<WingfretParams>, shared: Arc<Shared>, inst: InstrumentDef) -> Self {
        Self { params, shared, inst, gui: None }
    }
}

impl NiceEguiApp for Editor {
    fn build(
        &mut self,
        egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        let mut style = (*egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = col::BG;
        style.visuals.window_fill = col::BG;
        style.visuals.selection.bg_fill = col::ACCENT.gamma_multiply(0.6);
        egui_ctx.set_global_style(style);
        self.gui = Some(nice_gui_ctx);
        Ok(())
    }

    fn editor_closed(&mut self) {
        self.gui = None;
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut nice_plug_egui::Frame) {
        let Some(gui) = self.gui.as_ref() else { return };
        let setter = gui.param_setter();
        let snap = self.shared.snapshot();
        let p = &self.params;

        egui::Frame::new().fill(col::BG).inner_margin(10.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("WINGFRET").color(col::ACCENT).strong().size(16.0));
                ui.label(egui::RichText::new(&self.inst.name).color(col::TEXT).size(16.0));
                ui.add_space(24.0);
                ui.label("Articulation");
                ui.add(widgets::ParamSlider::for_param(&p.articulation, &setter).with_width(110.0));
                ui.label("Palm mute");
                ui.add(widgets::ParamSlider::for_param(&p.palm_mute, &setter).with_width(90.0));
                ui.label("Hand");
                ui.add(widgets::ParamSlider::for_param(&p.hand_position, &setter).with_width(80.0));
                if snap.dropped > 0 || snap.out_of_range > 0 {
                    ui.add_space(12.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "{} dropped, {} out of range",
                            snap.dropped, snap.out_of_range
                        ))
                        .color(col::ACCENT),
                    );
                }
            });
            ui.add_space(8.0);

            let clicked = draw_fretboard(ui, &self.inst, p, &snap);
            if let Some(fret) = clicked {
                setter.begin_set_parameter(&p.hand_position);
                setter.set_parameter(&p.hand_position, fret);
                setter.end_set_parameter(&p.hand_position);
            }

            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Click a fret to hold the fretting hand there; click the nut or right-click to \
                     return to automatic fingering.",
                )
                .color(col::DIM)
                .size(11.0),
            );
            ui.add_space(8.0);
            egui::Grid::new("controls").num_columns(8).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Pickup");
                ui.add(widgets::ParamSlider::for_param(&p.pickup, &setter).with_width(150.0));
                ui.label("Pick position");
                ui.add(widgets::ParamSlider::for_param(&p.pick_position, &setter));
                ui.label("Pick hardness");
                ui.add(widgets::ParamSlider::for_param(&p.pick_hardness, &setter));
                ui.label("Output trim");
                ui.add(widgets::ParamSlider::for_param(&p.output_trim, &setter));
                ui.end_row();
                ui.label("Auto legato");
                ui.add(widgets::ParamSlider::for_param(&p.auto_legato, &setter).with_width(150.0));
                ui.label("Vibrato depth");
                ui.add(widgets::ParamSlider::for_param(&p.vibrato_depth, &setter));
                ui.label("Vibrato rate");
                ui.add(widgets::ParamSlider::for_param(&p.vibrato_rate, &setter));
                ui.label("Bend range");
                ui.add(widgets::ParamSlider::for_param(&p.bend_range, &setter));
                ui.end_row();
            });
        });
    }
}

/// Geometry of the drawing, in screen space.
struct Geo {
    px_per_mm: f32,
    scale_mm: f32,
    nut_x: f32,
    mid_y: f32,
    n: usize,
}

impl Geo {
    /// x of a point `d_mm` from the nut along the neck.
    fn x(&self, d_mm: f32) -> f32 {
        self.nut_x + d_mm * self.px_per_mm
    }

    /// x of fret wire `f`.
    fn wire_x(&self, f: f32) -> f32 {
        self.x(self.scale_mm * (1.0 - (-f / 12.0).exp2()))
    }

    /// x at a distance from the bridge.
    fn bridge_dist_x(&self, d_m: f32) -> f32 {
        self.x(self.scale_mm - d_m * 1000.0)
    }

    /// Half-width of the string spread at `x`, pixels.
    fn spread(&self, x: f32) -> f32 {
        let t = ((x - self.nut_x) / (self.scale_mm * self.px_per_mm)).clamp(0.0, 1.0);
        0.5 * (NUT_SPREAD_MM + (BRIDGE_SPREAD_MM - NUT_SPREAD_MM) * t) * self.px_per_mm
    }

    /// y of string `s` (0 = highest, drawn at the top as in tablature) at `x`.
    fn string_y(&self, s: usize, x: f32) -> f32 {
        let half = self.spread(x);
        if self.n < 2 {
            return self.mid_y;
        }
        self.mid_y - half + 2.0 * half * s as f32 / (self.n - 1) as f32
    }
}

fn note_name(note: f32) -> &'static str {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    NAMES[(note.round() as i32).rem_euclid(12) as usize]
}

/// Draws the instrument and returns a fret to lock the hand at (0 = automatic) when clicked.
pub fn draw_fretboard(
    ui: &mut egui::Ui,
    inst: &InstrumentDef,
    p: &WingfretParams,
    snap: &Snapshot,
) -> Option<i32> {
    let n = inst.strings.len().min(wingfret_instrument::MAX_STRINGS);
    let scale_mm = inst.strings.iter().map(|s| s.scale_length_m).fold(0.0, f32::max) * 1000.0;
    let frets = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
    let width = ui.available_width();
    let px_per_mm = (width - LEFT_PAD_PX - 8.0) / (scale_mm + BODY_TAIL_MM);
    let height = (BRIDGE_SPREAD_MM + 2.0 * BOARD_MARGIN_MM + 24.0) * px_per_mm + 30.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let g = Geo {
        px_per_mm,
        scale_mm,
        nut_x: rect.left() + LEFT_PAD_PX,
        mid_y: rect.top() + 0.5 * (height - 18.0),
        n,
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, col::PANEL);

    // Body silhouette from the end of the fretboard past the bridge (vector body in M6).
    let board_end_x = g.wire_x(frets) + 6.0 * px_per_mm;
    let body = Rect::from_min_max(
        pos2(board_end_x - 20.0 * px_per_mm, g.mid_y - g.spread(g.x(scale_mm)) - 40.0 * px_per_mm),
        pos2(g.x(scale_mm + BODY_TAIL_MM), g.mid_y + g.spread(g.x(scale_mm)) + 40.0 * px_per_mm),
    )
    .intersect(rect.shrink(2.0));
    painter.rect_filled(body, 18.0, col::BODY);

    // Fretboard (tapered).
    let m = BOARD_MARGIN_MM * px_per_mm;
    let board = vec![
        pos2(g.nut_x, g.mid_y - g.spread(g.nut_x) - m),
        pos2(board_end_x, g.mid_y - g.spread(board_end_x) - m),
        pos2(board_end_x, g.mid_y + g.spread(board_end_x) + m),
        pos2(g.nut_x, g.mid_y + g.spread(g.nut_x) + m),
    ];
    painter.add(egui::Shape::convex_polygon(board, col::BOARD, Stroke::NONE));

    // Inlays and fret numbers.
    for &f in INLAYS.iter().filter(|&&f| f as f32 <= frets) {
        let x = 0.5 * (g.wire_x(f as f32 - 1.0) + g.wire_x(f as f32));
        let r = 2.2 * px_per_mm;
        if f % 12 == 0 {
            let dy = 0.45 * g.spread(x);
            painter.circle_filled(pos2(x, g.mid_y - dy), r, col::INLAY);
            painter.circle_filled(pos2(x, g.mid_y + dy), r, col::INLAY);
        } else {
            painter.circle_filled(pos2(x, g.mid_y), r, col::INLAY);
        }
        painter.text(
            pos2(x, rect.bottom() - 9.0),
            Align2::CENTER_CENTER,
            f.to_string(),
            FontId::proportional(11.0),
            col::DIM,
        );
    }

    // Hand position band.
    let hand = snap.hand.max(1.0);
    let band = Rect::from_min_max(
        pos2(g.wire_x(hand - 1.0), g.mid_y - g.spread(g.wire_x(hand)) - m),
        pos2(g.wire_x((hand + 3.0).min(frets)), g.mid_y + g.spread(g.wire_x(hand + 3.0)) + m),
    );
    painter.rect_filled(band, 3.0, col::ACCENT.gamma_multiply(0.10));
    if snap.hand_locked {
        painter.rect_stroke(band, 3.0, Stroke::new(1.5, col::ACCENT), StrokeKind::Inside);
    }

    // Fret wires and nut.
    for f in 1..=frets as u32 {
        let x = g.wire_x(f as f32);
        let h = g.spread(x) + m;
        painter.line_segment(
            [pos2(x, g.mid_y - h), pos2(x, g.mid_y + h)],
            Stroke::new(1.6, col::FRET),
        );
    }
    let h = g.spread(g.nut_x) + m;
    painter.line_segment(
        [pos2(g.nut_x, g.mid_y - h), pos2(g.nut_x, g.mid_y + h)],
        Stroke::new(3.0 * px_per_mm.max(1.0), col::NUT),
    );

    // Pickups (angled: treble and bass ends at their own distances from the bridge).
    for pu in &inst.pickups {
        let x_t = g.bridge_dist_x(pu.treble_m);
        let x_b = g.bridge_dist_x(pu.bass_m);
        let half_w = 0.5 * pu.aperture_m.max(0.008) * 1000.0 * px_per_mm;
        let coils: &[f32] = match pu.kind {
            PickupKind::Humbucker => &[-0.5, 0.5],
            _ => &[0.0],
        };
        let spacing = pu.coil_spacing_m * 1000.0 * px_per_mm;
        for &c in coils {
            let dx = c * spacing;
            let top = pos2(x_t + dx, g.string_y(0, x_t) - 4.0 * px_per_mm);
            let bot = pos2(x_b + dx, g.string_y(n.saturating_sub(1), x_b) + 4.0 * px_per_mm);
            let quad = vec![
                pos2(top.x - half_w, top.y),
                pos2(top.x + half_w, top.y),
                pos2(bot.x + half_w, bot.y),
                pos2(bot.x - half_w, bot.y),
            ];
            painter.add(egui::Shape::convex_polygon(quad, col::PICKUP, Stroke::new(1.0, col::DIM)));
        }
    }

    // Palm mute shading and pick position.
    let bridge_x = g.x(scale_mm);
    if snap.palm > 0.0 {
        let palm_x = g.bridge_dist_x(p.palm_position.value() * 1e-3);
        let r = Rect::from_min_max(
            pos2(palm_x - 6.0 * px_per_mm, g.mid_y - g.spread(bridge_x) - m),
            pos2(bridge_x, g.mid_y + g.spread(bridge_x) + m),
        );
        painter.rect_filled(r, 4.0, col::ACCENT.gamma_multiply(0.15 + 0.35 * snap.palm));
    }
    let pick_x = g.bridge_dist_x(p.pick_position.value() * 1e-3);
    let ty = g.mid_y - g.spread(pick_x) - m - 2.0;
    painter.add(egui::Shape::convex_polygon(
        vec![pos2(pick_x - 5.0, ty - 8.0), pos2(pick_x + 5.0, ty - 8.0), pos2(pick_x, ty)],
        col::ACCENT,
        Stroke::NONE,
    ));

    // Bridge.
    let bh = g.spread(bridge_x) + 2.0 * px_per_mm;
    painter.line_segment(
        [pos2(bridge_x, g.mid_y - bh), pos2(bridge_x, g.mid_y + bh)],
        Stroke::new(4.0, col::FRET),
    );

    // Strings, names and live fingering. Labels and dots are sized from the local string spacing.
    let gap_at = |x: f32| 2.0 * g.spread(x) / (n.max(2) - 1) as f32;
    let label_px = (gap_at(g.nut_x) * 0.95).clamp(7.0, 12.0);
    for (s, def) in inst.strings.iter().take(n).enumerate() {
        let a = pos2(g.nut_x, g.string_y(s, g.nut_x));
        let b = pos2(bridge_x, g.string_y(s, bridge_x));
        let w = (def.gauge_in * 25.4 * px_per_mm).clamp(0.8, 3.0);
        let c = if def.wound { col::WOUND } else { col::STRING };
        painter.line_segment([a, b], Stroke::new(w, c));
        painter.text(
            pos2(rect.left() + LEFT_PAD_PX * 0.45, a.y),
            Align2::CENTER_CENTER,
            note_name(def.note),
            FontId::monospace(label_px),
            col::TEXT,
        );
        if let Some(f) = snap.frets[s] {
            let held = snap.held[s];
            let x = if f <= 0.0 {
                g.nut_x - 0.5 * gap_at(g.nut_x) - 3.0
            } else {
                // Fingers sit just behind the fret wire.
                g.wire_x(f) - 0.35 * (g.wire_x(f) - g.wire_x(f - 1.0))
            };
            let r = (0.42 * gap_at(x)).clamp(2.5, 8.0);
            let pos = pos2(x, g.string_y(s, x));
            if f <= 0.0 || !held {
                painter.circle_stroke(pos, r - 0.75, Stroke::new(1.5, col::ACCENT));
            } else {
                painter.circle_filled(pos, r, col::ACCENT);
            }
            if snap.articulation == Articulation::PalmMute || snap.palm > 0.0 {
                painter.circle_stroke(pos, r + 1.5, Stroke::new(1.0, col::DIM));
            }
        }
    }

    // Manual override: click a fret to lock the hand there; nut or right-click returns to auto.
    if resp.secondary_clicked() {
        return Some(0);
    }
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        return Some(fret_at(&g, pos, frets));
    }
    None
}

/// Fret under a click (0 = at or before the nut).
fn fret_at(g: &Geo, pos: Pos2, frets: f32) -> i32 {
    if pos.x <= g.nut_x + 2.0 {
        return 0;
    }
    for f in 1..=frets as i32 {
        if pos.x <= g.wire_x(f as f32) {
            return f;
        }
    }
    frets as i32
}
