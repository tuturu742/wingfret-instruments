//! Plugin window: a code-drawn horizontal fretboard with live fingering, plus the main
//! performance controls.
//!
//! The neck, frets, strings, pickups and bridge are drawn from the instrument file in real-world
//! units: one pixels-per-millimetre scale for the whole instrument (architecture section 15).
//! Body and headstock vector assets arrive in M6; until then the body is a plain silhouette.

use crate::params::WingfretParams;
use crate::shared::{Shared, Snapshot};
use egui::{Align2, FontId, Pos2, Rect, Sense, Stroke, pos2, vec2};
use nice_plug::context::gui::GuiContext;
use nice_plug_egui::{NiceEguiApp, widgets};
use std::sync::Arc;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS, PickupKind};
use wingfret_perform::Articulation;

/// Window sizes: the bass entry is wider for the longer neck.
pub const WINDOW_W: f32 = 1100.0;
pub const WINDOW_H: f32 = 380.0;
pub const BASS_WINDOW_W: f32 = 1300.0;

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
    inst_gen: u32,
    gui: Option<GuiContext>,
}

impl Editor {
    pub fn new(params: Arc<WingfretParams>, shared: Arc<Shared>, inst: InstrumentDef) -> Self {
        Self { params, shared, inst, inst_gen: 0, gui: None }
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
        if let Some((g, def)) = self.shared.instrument_since(self.inst_gen) {
            self.inst = def;
            self.inst_gen = g;
        }
        let p = &self.params;

        egui::Frame::new().fill(col::BG).inner_margin(10.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("WINGFRET").color(col::ACCENT).strong().size(16.0));
                ui.add(widgets::ParamSlider::for_param(&p.instrument, &setter).with_width(110.0));
                ui.add_space(16.0);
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
            egui::Grid::new("controls").num_columns(10).spacing([10.0, 6.0]).show(ui, |ui| {
                ui.label("Pickup");
                ui.add(widgets::ParamSlider::for_param(&p.pickup, &setter).with_width(150.0));
                ui.label("Plucking");
                ui.add(widgets::ParamSlider::for_param(&p.plucking, &setter));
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
                ui.label("Fretless");
                ui.add(widgets::ParamSlider::for_param(&p.fretless, &setter));
                ui.end_row();
            });
        });
    }
}

/// Geometry of the drawing, in screen space. Every string has its own scale length (multiscale);
/// the strings line up at the neutral fret, so the nut, frets and bridge fan out around it.
struct Geo {
    px_per_mm: f32,
    /// x of the leftmost point of the nut.
    x0: f32,
    mid_y: f32,
    n: usize,
    /// Scale length and nut offset from `x0` per string, millimetres.
    scale_mm: [f32; MAX_STRINGS],
    nut_mm: [f32; MAX_STRINGS],
    /// Leftmost nut to the furthest bridge, millimetres.
    length_mm: f32,
}

impl Geo {
    fn new(inst: &InstrumentDef, px_per_mm: f32, x0: f32, mid_y: f32) -> Self {
        let n = inst.strings.len().min(MAX_STRINGS);
        let mut scale_mm = [0.0; MAX_STRINGS];
        let mut nut_mm = [0.0; MAX_STRINGS];
        let k = 1.0 - (-inst.neutral_fret / 12.0).exp2();
        let neutral_max =
            inst.strings.iter().take(n).map(|d| d.scale_length_m * 1000.0 * k).fold(0.0, f32::max);
        let mut length_mm = 0.0f32;
        for (s, d) in inst.strings.iter().take(n).enumerate() {
            scale_mm[s] = d.scale_length_m * 1000.0;
            nut_mm[s] = neutral_max - scale_mm[s] * k;
            length_mm = length_mm.max(nut_mm[s] + scale_mm[s]);
        }
        Self { px_per_mm, x0, mid_y, n, scale_mm, nut_mm, length_mm }
    }

    /// Millimetres needed from the leftmost nut to the furthest bridge.
    fn length_for(inst: &InstrumentDef) -> f32 {
        Geo::new(inst, 1.0, 0.0, 0.0).length_mm
    }

    /// x of fret wire `f` (continuous; 0 = nut) on string `s`.
    fn fret_x(&self, s: usize, f: f32) -> f32 {
        let l = self.scale_mm[s];
        self.x0 + (self.nut_mm[s] + l * (1.0 - (-f / 12.0).exp2())) * self.px_per_mm
    }

    /// x of fret `f` in the middle of the neck (for inlays, numbers and clicks).
    fn wire_x(&self, f: f32) -> f32 {
        let last = self.n.saturating_sub(1);
        0.5 * (self.fret_x(0, f) + self.fret_x(last, f))
    }

    fn bridge_x(&self, s: usize) -> f32 {
        self.x0 + (self.nut_mm[s] + self.scale_mm[s]) * self.px_per_mm
    }

    /// x at a distance from the bridge along string `s`.
    fn bridge_dist_x(&self, s: usize, d_m: f32) -> f32 {
        self.bridge_x(s) - d_m * 1000.0 * self.px_per_mm
    }

    /// Half-width of the string spread at `x`, pixels.
    fn spread(&self, x: f32) -> f32 {
        let t = ((x - self.x0) / (self.length_mm * self.px_per_mm)).clamp(0.0, 1.0);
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

    /// A line across all strings at fret `f` (or the bridge when `None`), `margin` pixels past
    /// the outer strings.
    fn across(&self, f: Option<f32>, margin: f32) -> [Pos2; 2] {
        let last = self.n.saturating_sub(1);
        let x = |s| match f {
            Some(f) => self.fret_x(s, f),
            None => self.bridge_x(s),
        };
        let a = pos2(x(0), self.string_y(0, x(0)));
        let b = pos2(x(last), self.string_y(last, x(last)));
        let d = b - a;
        let len = d.length().max(1e-3);
        let u = d / len;
        [a - u * margin, b + u * margin]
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
    let n = inst.strings.len().min(MAX_STRINGS);
    let last = n.saturating_sub(1);
    let frets = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
    let fretless = inst.fret_count == 0 || p.fretless.value();
    let width = ui.available_width();
    let length_mm = Geo::length_for(inst);
    let px_per_mm = (width - LEFT_PAD_PX - 8.0) / (length_mm + BODY_TAIL_MM);
    let height = (BRIDGE_SPREAD_MM + 2.0 * BOARD_MARGIN_MM + 24.0) * px_per_mm + 30.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let g =
        Geo::new(inst, px_per_mm, rect.left() + LEFT_PAD_PX, rect.top() + 0.5 * (height - 18.0));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, col::PANEL);
    let m = BOARD_MARGIN_MM * px_per_mm;

    // Body silhouette from the end of the fretboard past the bridge (vector body in M6).
    let end = frets + 0.3;
    let board_end_x = g.fret_x(0, end).min(g.fret_x(last, end));
    let far_bridge = (0..n).map(|s| g.bridge_x(s)).fold(0.0, f32::max);
    let body = Rect::from_min_max(
        pos2(board_end_x - 20.0 * px_per_mm, g.mid_y - g.spread(far_bridge) - 40.0 * px_per_mm),
        pos2(
            far_bridge + BODY_TAIL_MM * px_per_mm,
            g.mid_y + g.spread(far_bridge) + 40.0 * px_per_mm,
        ),
    )
    .intersect(rect.shrink(2.0));
    painter.rect_filled(body, 18.0, col::BODY);

    // Fretboard: from the (slanted) nut to the (slanted) end of the board.
    let [nut_a, nut_b] = g.across(Some(0.0), m);
    let [end_a, end_b] = g.across(Some(end), m);
    painter.add(egui::Shape::convex_polygon(
        vec![nut_a, end_a, end_b, nut_b],
        col::BOARD,
        Stroke::NONE,
    ));

    // Inlays (side dots on a fretless neck) and fret numbers.
    for &f in INLAYS.iter().filter(|&&f| f as f32 <= frets) {
        let x = 0.5 * (g.wire_x(f as f32 - 1.0) + g.wire_x(f as f32));
        let r = 2.2 * px_per_mm;
        if fretless {
            painter.circle_filled(pos2(x, g.mid_y - g.spread(x) - 0.6 * m), 0.5 * r, col::INLAY);
        } else if f % 12 == 0 {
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

    // Hand position band (follows the fan).
    let hand = snap.hand.max(1.0);
    let top = hand - 1.0;
    let bot = (hand + 3.0).min(frets);
    let [ta, tb] = g.across(Some(top), m);
    let [ba, bb] = g.across(Some(bot), m);
    painter.add(egui::Shape::convex_polygon(
        vec![ta, ba, bb, tb],
        col::ACCENT.gamma_multiply(0.10),
        if snap.hand_locked { Stroke::new(1.5, col::ACCENT) } else { Stroke::NONE },
    ));

    // Fret wires (or fret lines on a fretless board) and nut.
    for f in 1..=frets as u32 {
        let line = g.across(Some(f as f32), m);
        let stroke = if fretless {
            Stroke::new(0.8, col::INLAY.gamma_multiply(0.6))
        } else {
            Stroke::new(1.6, col::FRET)
        };
        painter.line_segment(line, stroke);
    }
    painter.line_segment([nut_a, nut_b], Stroke::new(3.0 * px_per_mm.max(1.0), col::NUT));

    // Pickups (angled: treble and bass ends at their own distances from the bridge).
    for pu in &inst.pickups {
        let x_t = g.bridge_dist_x(0, pu.treble_m);
        let x_b = g.bridge_dist_x(last, pu.bass_m);
        let half_w = 0.5 * pu.aperture_m.max(0.008) * 1000.0 * px_per_mm;
        let coils: &[f32] = match pu.kind {
            PickupKind::Humbucker => &[-0.5, 0.5],
            _ => &[0.0],
        };
        let spacing = pu.coil_spacing_m * 1000.0 * px_per_mm;
        for &c in coils {
            let dx = c * spacing;
            let top = pos2(x_t + dx, g.string_y(0, x_t) - 4.0 * px_per_mm);
            let bot = pos2(x_b + dx, g.string_y(last, x_b) + 4.0 * px_per_mm);
            let quad = vec![
                pos2(top.x - half_w, top.y),
                pos2(top.x + half_w, top.y),
                pos2(bot.x + half_w, bot.y),
                pos2(bot.x - half_w, bot.y),
            ];
            painter.add(egui::Shape::convex_polygon(quad, col::PICKUP, Stroke::new(1.0, col::DIM)));
        }
    }

    // Palm mute shading and pick position (measured from each string's bridge).
    if snap.palm > 0.0 {
        let d = p.palm_position.value() * 1e-3;
        let pa = pos2(g.bridge_dist_x(0, d) - 6.0 * px_per_mm, g.string_y(0, g.bridge_x(0)) - m);
        let pb = pos2(
            g.bridge_dist_x(last, d) - 6.0 * px_per_mm,
            g.string_y(last, g.bridge_x(last)) + m,
        );
        let shade = vec![pa, pos2(g.bridge_x(0), pa.y), pos2(g.bridge_x(last), pb.y), pb];
        painter.add(egui::Shape::convex_polygon(
            shade,
            col::ACCENT.gamma_multiply(0.15 + 0.35 * snap.palm),
            Stroke::NONE,
        ));
    }
    let pick_x = g.bridge_dist_x(0, p.pick_position.value() * 1e-3);
    let ty = g.string_y(0, pick_x) - m - 2.0;
    painter.add(egui::Shape::convex_polygon(
        vec![pos2(pick_x - 5.0, ty - 8.0), pos2(pick_x + 5.0, ty - 8.0), pos2(pick_x, ty)],
        col::ACCENT,
        Stroke::NONE,
    ));

    // Bridge (slanted on a multiscale instrument).
    painter.line_segment(g.across(None, 2.0 * px_per_mm), Stroke::new(4.0, col::FRET));

    // Strings, names and live fingering. Labels and dots are sized from the local string spacing.
    let gap_at = |x: f32| 2.0 * g.spread(x) / (n.max(2) - 1) as f32;
    let label_px = (gap_at(g.x0) * 0.95).clamp(7.0, 12.0);
    for (s, def) in inst.strings.iter().take(n).enumerate() {
        let nut_x = g.fret_x(s, 0.0);
        let a = pos2(nut_x, g.string_y(s, nut_x));
        let b = pos2(g.bridge_x(s), g.string_y(s, g.bridge_x(s)));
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
                nut_x - 0.5 * gap_at(nut_x) - 3.0
            } else if fretless {
                // On a fretless neck the fingertip sits on the line.
                g.fret_x(s, f)
            } else {
                // Fingers sit just behind the fret wire.
                g.fret_x(s, f) - 0.35 * (g.fret_x(s, f) - g.fret_x(s, f - 1.0))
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
    if pos.x <= g.wire_x(0.0) + 2.0 {
        return 0;
    }
    for f in 1..=frets as i32 {
        if pos.x <= g.wire_x(f as f32) {
            return f;
        }
    }
    frets as i32
}
