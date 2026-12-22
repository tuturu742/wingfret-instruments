//! Plugin window: a code-drawn horizontal fretboard with live fingering, plus the main
//! performance controls.
//!
//! The neck, frets, strings, pickups and bridge are drawn from the instrument file in real-world
//! units: one pixels-per-millimetre scale for the whole instrument (architecture section 15).
//! The body and headstock are vector assets in millimetres (see [`crate::art`]) placed at the bridge
//! and the nut. The left-handed view mirrors the whole drawing.

use crate::art::{self, Outline};
use crate::params::{CabParam, WingfretParams};
use crate::presets::Preset;
use crate::shared::{Shared, Snapshot};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use nice_plug::context::gui::{GuiContext, ParamSetter};
use nice_plug::prelude::Param;
use nice_plug_egui::{NiceEguiApp, widgets};
use std::sync::Arc;
use wingfret_instrument::{InstrumentDef, MAX_STRINGS, PickupKind};
use wingfret_perform::Articulation;

/// Window sizes: the bass entry is wider for the longer neck.
pub const WINDOW_W: f32 = 1100.0;
pub const WINDOW_H: f32 = 680.0;
pub const BASS_WINDOW_W: f32 = 1300.0;
/// Tallest the instrument drawing may be; a wider body makes the whole drawing smaller.
const MAX_DRAWING_H_PX: f32 = 400.0;

/// Neck dimensions not (yet) in the instrument file, millimetres.
const NUT_SPREAD_MM: f32 = 35.0;
const BRIDGE_SPREAD_MM: f32 = 52.0;
const BOARD_OVERHANG_FRETS: f32 = 0.3;
const BOARD_MARGIN_MM: f32 = 3.5;
/// Without a body asset: how far a plain body extends past the bridge.
const BODY_TAIL_MM: f32 = 60.0;
/// Headless instruments: the string anchor block left of the nut.
const HEADLESS_BLOCK_MM: f32 = 22.0;
/// Room around the drawing.
const PAD_PX: f32 = 10.0;

const INLAYS: [u32; 10] = [3, 5, 7, 9, 12, 15, 17, 19, 21, 24];

use crate::palette as col;

pub struct Editor {
    params: Arc<WingfretParams>,
    shared: Arc<Shared>,
    inst: InstrumentDef,
    instrument_files: &'static [&'static str],
    // The selector and host state can change while audio processing is suspended.
    selection: (usize, u32),
    warnings: Vec<String>,
    gui: Option<GuiContext>,
    /// User IR path being typed, and the watched-state counter when it was last synced.
    ir_text: String,
    ir_sets: u32,
    presets: Vec<Preset>,
    instruments: &'static [&'static str],
    /// Last preset chosen in this window (presets are not stored: the parameters are).
    preset: Option<usize>,
    logo: Option<egui::TextureHandle>,
    tab: Tab,
    /// Click-to-play: the press still held down (sequence numbers live on `Shared`).
    audition_down: Option<u16>,
}

/// What a click on the instrument drawing asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FretboardAction {
    /// Hold the fretting hand at this fret (0 = automatic fingering).
    Hand(i32),
    /// Play this string at this fret while the button is held.
    Play { string: usize, fret: i32 },
}

/// The pages of controls under the fretboard.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Play,
    Sound,
    Strummer,
    Feel,
    Amp,
    Midi,
}

impl Tab {
    const ALL: [(Tab, &'static str); 6] = [
        (Tab::Play, "Play"),
        (Tab::Sound, "Sound"),
        (Tab::Strummer, "Strummer"),
        (Tab::Feel, "Feel & DI"),
        (Tab::Amp, "Amp & cab"),
        (Tab::Midi, "MIDI & tuning"),
    ];
}

/// Label-and-control pairs per row of a tab.
const PER_ROW: usize = 4;
const SLIDER_W: f32 = 90.0;
const CHOICE_W: f32 = 150.0;

fn next_cell(ui: &mut egui::Ui, n: &mut usize) {
    *n += 1;
    if (*n).is_multiple_of(PER_ROW) {
        ui.end_row();
    }
}

/// An empty pair, to start the next group on a new row.
fn skip(ui: &mut egui::Ui, n: &mut usize) {
    ui.label("");
    ui.label("");
    next_cell(ui, n);
}

fn slider<P: Param>(ui: &mut egui::Ui, setter: &ParamSetter, n: &mut usize, label: &str, p: &P) {
    ui.label(label);
    ui.add(widgets::ParamSlider::for_param(p, setter).with_width(SLIDER_W));
    next_cell(ui, n);
}

/// A labelled drop-down menu for a stepped parameter (enums, switches) in a tab's grid.
fn choice<P: Param>(ui: &mut egui::Ui, setter: &ParamSetter, n: &mut usize, label: &str, p: &P) {
    ui.label(label);
    choice_box(ui, setter, label, p, CHOICE_W);
    next_cell(ui, n);
}

/// A drop-down menu listing every step of a parameter; `id` keeps menus apart.
fn choice_box<P: Param>(ui: &mut egui::Ui, setter: &ParamSetter, id: &str, p: &P, width: f32) {
    let steps = p.step_count().unwrap_or(1).max(1);
    let now = p.modulated_normalized_value();
    let pick = |i: usize| i as f32 / steps as f32;
    egui::ComboBox::from_id_salt(id)
        .selected_text(p.normalized_value_to_string(now, true))
        .width(width)
        .show_ui(ui, |ui| {
            for i in 0..=steps {
                let selected = (pick(i) - now).abs() < 0.5 / steps as f32;
                if ui
                    .selectable_label(selected, p.normalized_value_to_string(pick(i), true))
                    .clicked()
                {
                    setter.begin_set_parameter(p);
                    setter.set_parameter_normalized(p, pick(i));
                    setter.end_set_parameter(p);
                }
            }
        });
}

/// The logo for the header, drawn by `design/tools/make_logo.py` (RGBA, 2x for HiDPI).
const LOGO_RGBA: &[u8] = include_bytes!("../assets/logo-header.rgba");

/// GNU FreeFont 20120503 (GPL-3.0-or-later with the font exception), see assets/fonts/README.md.
const FREE_SANS: &[u8] = include_bytes!("../assets/fonts/FreeSans.ttf");
const FREE_MONO: &[u8] = include_bytes!("../assets/fonts/FreeMono.ttf");

/// The editor's fonts: FreeSans for text, FreeMono for numbers set in columns.
pub fn fonts() -> egui::FontDefinitions {
    use std::sync::Arc;
    let mut f = egui::FontDefinitions::empty();
    f.font_data.insert("FreeSans".into(), Arc::new(egui::FontData::from_static(FREE_SANS)));
    f.font_data.insert("FreeMono".into(), Arc::new(egui::FontData::from_static(FREE_MONO)));
    f.families.insert(egui::FontFamily::Proportional, vec!["FreeSans".into(), "FreeMono".into()]);
    f.families.insert(egui::FontFamily::Monospace, vec!["FreeMono".into(), "FreeSans".into()]);
    f
}
const LOGO_PX: [usize; 2] = [39, 64];

fn logo_image() -> egui::ColorImage {
    egui::ColorImage::from_rgba_unmultiplied(LOGO_PX, LOGO_RGBA)
}

/// The instrument the engine plays for the selector's instrument, with its warnings, without
/// writing project state: the project's copy, migrated and under its tuning, exactly as
/// `state::resolve` gives it to the engine.
fn selected_instrument(
    params: &WingfretParams,
    name: &str,
    file: &str,
) -> wingfret_instrument::Loaded {
    if let Ok(saved) = params.state.read()
        && saved.version > 0
        && saved.instrument == name
    {
        let copy = saved.clone();
        drop(saved);
        let resolved = copy.migrate(file).resolved(file);
        return wingfret_instrument::Loaded { def: resolved.def, warnings: resolved.warnings };
    }
    wingfret_instrument::parse(file).expect("built-in instrument is valid")
}

impl Editor {
    pub fn new(
        params: Arc<WingfretParams>,
        shared: Arc<Shared>,
        instrument_files: &'static [&'static str],
        presets: Vec<Preset>,
        instruments: &'static [&'static str],
    ) -> Self {
        let ir_text = params.user_ir.read().map(|p| p.clone()).unwrap_or_default();
        let ir_sets = params.user_ir.sets();
        let index = params.instrument.value().clamp(0, instruments.len() as i32 - 1) as usize;
        let selection = (index, params.state.sets());
        let loaded = selected_instrument(&params, instruments[index], instrument_files[index]);
        Self {
            params,
            shared,
            inst: loaded.def,
            instrument_files,
            selection,
            warnings: loaded.warnings,
            gui: None,
            ir_text,
            ir_sets,
            presets,
            instruments,
            preset: None,
            logo: None,
            tab: Tab::Play,
            audition_down: None,
        }
    }
}

impl NiceEguiApp for Editor {
    fn build(
        &mut self,
        egui_ctx: egui::Context,
        nice_gui_ctx: GuiContext,
        _frame: &mut nice_plug_egui::Frame,
    ) -> Result<(), nice_plug_egui::baseview::HandlerError> {
        egui_ctx.set_fonts(fonts());
        let mut style = (*egui_ctx.global_style()).clone();
        style.visuals = col::visuals();
        egui_ctx.set_global_style(style);
        self.logo = Some(egui_ctx.load_texture("logo", logo_image(), egui::TextureOptions::LINEAR));
        self.gui = Some(nice_gui_ctx);
        Ok(())
    }

    fn editor_closed(&mut self) {
        self.gui = None;
        self.logo = None;
        if let Some(seq) = self.audition_down.take() {
            self.shared.audition_release(seq);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut nice_plug_egui::Frame) {
        let Some(gui) = self.gui.as_ref() else { return };
        let setter = gui.param_setter();
        let snap = self.shared.snapshot();
        let p = &self.params;
        let index = p.instrument.value().clamp(0, self.instruments.len() as i32 - 1) as usize;
        let selection = (index, p.state.sets());
        if self.selection != selection {
            let loaded =
                selected_instrument(p, self.instruments[index], self.instrument_files[index]);
            self.inst = loaded.def;
            self.warnings = loaded.warnings;
            self.selection = selection;
        }
        let ir_sets = p.user_ir.sets();
        if ir_sets != self.ir_sets {
            self.ir_sets = ir_sets;
            self.ir_text = p.user_ir.read().map(|s| s.clone()).unwrap_or_default();
        }

        egui::Frame::new().fill(col::BG).inner_margin(10.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    let h = 32.0;
                    let w = h * LOGO_PX[0] as f32 / LOGO_PX[1] as f32;
                    ui.add(egui::Image::new((logo.id(), egui::vec2(w, h))));
                }
                ui.label(egui::RichText::new("WINGFRET").color(col::ACCENT).strong().size(16.0));
                choice_box(ui, &setter, "Instrument", &p.instrument, 110.0);
                let shown = self
                    .preset
                    .and_then(|i| self.presets.get(i))
                    .map_or("Preset...", |p| p.name.as_str());
                let mut chosen = None;
                egui::ComboBox::from_id_salt("preset").selected_text(shown).width(170.0).show_ui(
                    ui,
                    |ui| {
                        for (i, pr) in self.presets.iter().enumerate() {
                            if ui.selectable_label(self.preset == Some(i), &pr.name).clicked() {
                                chosen = Some(i);
                            }
                        }
                    },
                );
                if let Some(i) = chosen {
                    self.presets[i].apply(p, &setter, self.instruments);
                    self.preset = Some(i);
                }
                if !self.warnings.is_empty() {
                    ui.colored_label(
                        col::ACCENT,
                        format!("{} instrument warnings", self.warnings.len()),
                    )
                    .on_hover_text(self.warnings.join("\n"));
                }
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

            match draw_fretboard(ui, &self.inst, p, &snap, p.left_handed.value()) {
                Some(FretboardAction::Hand(fret)) => {
                    setter.begin_set_parameter(&p.hand_position);
                    setter.set_parameter(&p.hand_position, fret);
                    setter.end_set_parameter(&p.hand_position);
                }
                Some(FretboardAction::Play { string, fret }) => {
                    if let Some(seq) = self.audition_down.take() {
                        self.shared.audition_release(seq);
                    }
                    let seq = self.shared.next_audition_seq();
                    self.shared.audition_press(seq, string as u8, fret.clamp(0, 255) as u8);
                    self.audition_down = Some(seq);
                }
                None => {}
            }
            if let Some(seq) = self.audition_down
                && !ui.input(|i| i.pointer.primary_down())
            {
                self.shared.audition_release(seq);
                self.audition_down = None;
            }

            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Click a string to hear it at that fret (it sounds while held). Click the fret \
                     numbers to hold the fretting hand there; click the nut or right-click to \
                     return to automatic fingering.",
                )
                .color(col::DIM)
                .size(11.0),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (tab, name) in Tab::ALL {
                    ui.selectable_value(&mut self.tab, tab, name);
                }
            });
            ui.add_space(4.0);
            let n = &mut 0;
            egui::Grid::new(("controls", self.tab as u8))
                .num_columns(2 * PER_ROW)
                .spacing([8.0, 6.0])
                .show(ui, |ui| match self.tab {
                    Tab::Play => {
                        choice(ui, &setter, n, "Articulation", &p.articulation);
                        slider(ui, &setter, n, "Palm mute", &p.palm_mute);
                        slider(ui, &setter, n, "Palm depth", &p.palm_depth);
                        slider(ui, &setter, n, "Palm position", &p.palm_position);
                        choice(ui, &setter, n, "Auto legato", &p.auto_legato);
                        slider(ui, &setter, n, "Legato range", &p.legato_range);
                        slider(ui, &setter, n, "Vibrato depth", &p.vibrato_depth);
                        slider(ui, &setter, n, "Vibrato rate", &p.vibrato_rate);
                        slider(ui, &setter, n, "Hand position", &p.hand_position);
                        slider(ui, &setter, n, "Release mute", &p.release_mute);
                        choice(ui, &setter, n, "Idle mute", &p.idle_mute);
                        slider(ui, &setter, n, "Damping", &p.damping);
                    }
                    Tab::Sound => {
                        choice(ui, &setter, n, "Plucking", &p.plucking);
                        slider(ui, &setter, n, "Pick position", &p.pick_position);
                        slider(ui, &setter, n, "Pick hardness", &p.pick_hardness);
                        choice(ui, &setter, n, "String model", &p.string_model);
                        choice(ui, &setter, n, "Pickup", &p.pickup);
                        choice(ui, &setter, n, "Coil split", &p.coil_split);
                        slider(ui, &setter, n, "Piezo mix", &p.piezo_mix);
                        choice(ui, &setter, n, "Fretless", &p.fretless);
                        slider(ui, &setter, n, "Bridge level", &p.pu_bridge_level);
                        slider(ui, &setter, n, "Middle level", &p.pu_middle_level);
                        slider(ui, &setter, n, "Neck level", &p.pu_neck_level);
                        choice(ui, &setter, n, "Strings", &p.string_set);
                        slider(ui, &setter, n, "Bridge shift", &p.pu_bridge_shift);
                        slider(ui, &setter, n, "Middle shift", &p.pu_middle_shift);
                        slider(ui, &setter, n, "Neck shift", &p.pu_neck_shift);
                    }
                    Tab::Strummer => {
                        choice(ui, &setter, n, "Mode", &p.strum_mode);
                        choice(ui, &setter, n, "Voicing", &p.strum_voicing);
                        choice(ui, &setter, n, "Pattern", &p.strum_pattern);
                        choice(ui, &setter, n, "Direction", &p.strum_direction);
                        slider(ui, &setter, n, "Strum time", &p.strum_time);
                        slider(ui, &setter, n, "Curve", &p.strum_curve);
                        slider(ui, &setter, n, "Falloff", &p.strum_falloff);
                        slider(ui, &setter, n, "Upstroke strings", &p.strum_up_strings);
                        slider(ui, &setter, n, "Swing", &p.strum_swing);
                        choice(ui, &setter, n, "Lookahead", &p.lookahead);
                    }
                    Tab::Feel => {
                        slider(ui, &setter, n, "Noise", &p.noise);
                        slider(ui, &setter, n, "Fret buzz", &p.fret_buzz);
                        slider(ui, &setter, n, "Ghost velocity", &p.ghost_velocity);
                        slider(ui, &setter, n, "Pitch glide", &p.pitch_glide);
                        slider(ui, &setter, n, "Humanize", &p.humanize);
                        slider(ui, &setter, n, "Humanize seed", &p.humanize_seed);
                        slider(ui, &setter, n, "String beating", &p.string_beating);
                        skip(ui, n);
                        slider(ui, &setter, n, "Output trim", &p.output_trim);
                        slider(ui, &setter, n, "DI tilt", &p.di_tilt);
                        slider(ui, &setter, n, "DI resonance", &p.di_resonance);
                    }
                    Tab::Amp => {
                        choice(ui, &setter, n, "Amp", &p.amp_on);
                        choice(ui, &setter, n, "Voicing", &p.amp_voicing);
                        slider(ui, &setter, n, "Gain", &p.amp_gain);
                        slider(ui, &setter, n, "Level", &p.amp_level);
                        slider(ui, &setter, n, "Bass", &p.amp_bass);
                        slider(ui, &setter, n, "Mid", &p.amp_mid);
                        slider(ui, &setter, n, "Treble", &p.amp_treble);
                        skip(ui, n);
                        choice(ui, &setter, n, "Cabinet", &p.cab_on);
                        choice(ui, &setter, n, "Model", &p.cab_model);
                        slider(ui, &setter, n, "Mix", &p.cab_mix);
                    }
                    Tab::Midi => {
                        choice(ui, &setter, n, "Input", &p.input_mode);
                        slider(ui, &setter, n, "Guitar channel", &p.guitar_channel);
                        slider(ui, &setter, n, "Bend range", &p.bend_range);
                        slider(ui, &setter, n, "MPE bend range", &p.mpe_bend_range);
                        choice(ui, &setter, n, "Bend open strings", &p.bend_open);
                        choice(ui, &setter, n, "Wheel", &p.wheel_mode);
                        choice(ui, &setter, n, "Out of range", &p.out_of_range);
                        choice(ui, &setter, n, "Priority", &p.priority);
                        choice(ui, &setter, n, "Keyswitches", &p.keyswitches);
                        slider(ui, &setter, n, "Keyswitch base", &p.keyswitch_base);
                        slider(ui, &setter, n, "Palm mute CC", &p.palm_cc);
                        slider(ui, &setter, n, "Vibrato CC", &p.vibrato_cc);
                        slider(ui, &setter, n, "Reference", &p.reference);
                        slider(ui, &setter, n, "Capo", &p.capo);
                        choice(ui, &setter, n, "Left-handed", &p.left_handed);
                    }
                });
            if self.tab == Tab::Amp {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("IR file (WAV)");
                    ui.add(egui::TextEdit::singleline(&mut self.ir_text).desired_width(420.0));
                    if ui.button("Load").clicked() {
                        if let Ok(mut path) = p.user_ir.write() {
                            *path = self.ir_text.trim().to_string();
                        }
                        self.shared.request_ir_load();
                        if !self.ir_text.trim().is_empty() {
                            setter.begin_set_parameter(&p.cab_model);
                            setter.set_parameter(&p.cab_model, CabParam::User);
                            setter.end_set_parameter(&p.cab_model);
                        }
                    }
                    let status = self.shared.ir_status();
                    let status = if status.is_empty() { "no IR loaded".into() } else { status };
                    ui.label(egui::RichText::new(status).color(col::DIM).size(11.0));
                });
            }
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

/// Draws the instrument and returns what a click asks for: on a string, play it at that fret;
/// on the fret numbers (or elsewhere along the neck), hold the hand there; on the nut or with the
/// right button, automatic fingering.
pub fn draw_fretboard(
    ui: &mut egui::Ui,
    inst: &InstrumentDef,
    p: &WingfretParams,
    snap: &Snapshot,
    left_handed: bool,
) -> Option<FretboardAction> {
    let n = inst.strings.len().min(MAX_STRINGS);
    let last = n.saturating_sub(1);
    let frets = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
    let fretless = inst.fret_count == 0 || p.fretless.value();
    let body = art::body(&inst.body);
    let head = inst.headstock.as_deref().and_then(art::headstock);
    let width = ui.available_width();
    let length_mm = Geo::length_for(inst);
    // Extent of the drawing around the nut-to-bridge span, millimetres.
    let head_mm = head.map_or(HEADLESS_BLOCK_MM, |h| -h.min.x) + 8.0;
    let tail_mm = body.map_or(BODY_TAIL_MM, |b| b.max.x);
    let board_mm = 0.5 * BRIDGE_SPREAD_MM + BOARD_MARGIN_MM + 8.0;
    let up_mm = [body.map(|b| -b.min.y), head.map(|h| -h.min.y)]
        .into_iter()
        .flatten()
        .fold(board_mm, f32::max);
    let down_mm = [body.map(|b| b.max.y), head.map(|h| h.max.y)]
        .into_iter()
        .flatten()
        .fold(board_mm, f32::max);
    let px_per_mm = ((width - 2.0 * PAD_PX) / (head_mm + length_mm + tail_mm))
        .min(MAX_DRAWING_H_PX / (up_mm + down_mm));
    let height = (up_mm + down_mm) * px_per_mm + 2.0 * PAD_PX;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
    // Centred horizontally when the height limits the scale.
    let spare = width - 2.0 * PAD_PX - (head_mm + length_mm + tail_mm) * px_per_mm;
    let g = Geo::new(
        inst,
        px_per_mm,
        rect.left() + PAD_PX + 0.5 * spare + head_mm * px_per_mm,
        rect.top() + PAD_PX + up_mm * px_per_mm,
    );
    let painter = ui.painter_at(rect);
    let mut sh: Vec<Shape> = Vec::with_capacity(256);
    sh.push(Shape::rect_filled(rect, 6.0, col::PANEL));
    let m = BOARD_MARGIN_MM * px_per_mm;
    let end = frets + BOARD_OVERHANG_FRETS;

    // Body at the bridge (the middle of a slanted bridge), headstock at the nut.
    let bridge = pos2(0.5 * (g.bridge_x(0) + g.bridge_x(last)), g.mid_y);
    let nut = pos2(0.5 * (g.fret_x(0, 0.0) + g.fret_x(last, 0.0)), g.mid_y);
    match body {
        Some(b) => outline_shapes(&mut sh, b, bridge, px_per_mm),
        None => {
            let board_end_x = g.fret_x(0, end).min(g.fret_x(last, end));
            let r = Rect::from_min_max(
                pos2(board_end_x, g.mid_y - 2.0 * g.spread(bridge.x)),
                pos2(bridge.x + BODY_TAIL_MM * px_per_mm, g.mid_y + 2.0 * g.spread(bridge.x)),
            );
            sh.push(Shape::rect_filled(r, 18.0, col::BODY));
        }
    }
    match head {
        Some(h) => outline_shapes(&mut sh, h, nut, px_per_mm),
        None => {
            // Headless: the block that holds the string ends.
            let [a, b] = g.across(Some(0.0), m + 2.0 * px_per_mm);
            let back = vec2(-HEADLESS_BLOCK_MM * px_per_mm, 0.0);
            sh.push(Shape::convex_polygon(
                vec![a + back, a, b, b + back],
                col::BODY,
                Stroke::new(1.0, col::BODY_EDGE),
            ));
        }
    }

    // Fretboard: from the (slanted) nut to the (slanted) end of the board.
    let [nut_a, nut_b] = g.across(Some(0.0), m);
    let [end_a, end_b] = g.across(Some(end), m);
    sh.push(egui::Shape::convex_polygon(
        vec![nut_a, end_a, end_b, nut_b],
        col::BOARD,
        Stroke::NONE,
    ));

    // Inlays (side dots on a fretless neck) and fret numbers.
    for &f in INLAYS.iter().filter(|&&f| f as f32 <= frets) {
        let x = 0.5 * (g.wire_x(f as f32 - 1.0) + g.wire_x(f as f32));
        let r = 2.2 * px_per_mm;
        if fretless {
            sh.push(Shape::circle_filled(
                pos2(x, g.mid_y - g.spread(x) - 0.6 * m),
                0.5 * r,
                col::INLAY,
            ));
        } else if f % 12 == 0 {
            let dy = 0.45 * g.spread(x);
            sh.push(Shape::circle_filled(pos2(x, g.mid_y - dy), r, col::INLAY));
            sh.push(Shape::circle_filled(pos2(x, g.mid_y + dy), r, col::INLAY));
        } else {
            sh.push(Shape::circle_filled(pos2(x, g.mid_y), r, col::INLAY));
        }
        let y = g.mid_y + g.spread(x) + m + 8.0;
        sh.push(text(&painter, pos2(x, y), Align2::CENTER_CENTER, f.to_string(), 11.0, col::DIM));
    }

    // Hand position band (follows the fan, offset by the capo).
    let capo = p.capo.value().clamp(0, 12) as f32;
    let hand = snap.hand.max(1.0) + capo;
    let top = (hand - 1.0).min(frets);
    let bot = (hand + 3.0).min(frets);
    let [ta, tb] = g.across(Some(top), m);
    let [ba, bb] = g.across(Some(bot), m);
    sh.push(egui::Shape::convex_polygon(
        vec![ta, ba, bb, tb],
        col::ACCENT.gamma_multiply(0.10),
        if snap.hand_locked { Stroke::new(1.5, col::ACCENT) } else { Stroke::NONE },
    ));

    // Fret wires (or fret lines on a fretless board), nut and capo.
    for f in 1..=frets as u32 {
        let line = g.across(Some(f as f32), m);
        let stroke = if fretless {
            Stroke::new(0.8, col::INLAY.gamma_multiply(0.6))
        } else {
            Stroke::new(1.6, col::FRET)
        };
        sh.push(Shape::line_segment(line, stroke));
    }
    sh.push(Shape::line_segment([nut_a, nut_b], Stroke::new(3.0 * px_per_mm.max(1.0), col::NUT)));
    if capo > 0.0 && capo <= frets {
        let [ca, cb] = g.across(Some(capo), m + 2.5 * px_per_mm);
        sh.push(Shape::line_segment([ca, cb], Stroke::new(4.0 * px_per_mm.max(1.0), col::ACCENT)));
    }

    // Pickups (angled: treble and bass ends at their own distances from the bridge, plus user shifts).
    let mag_count = inst.pickups.iter().filter(|pu| pu.kind != PickupKind::Piezo).count();
    let pu_shifts = [
        p.pu_bridge_shift.value() * 1e-3,
        p.pu_middle_shift.value() * 1e-3,
        p.pu_neck_shift.value() * 1e-3,
    ];
    let mut mag_rank = 0usize;
    for pu in &inst.pickups {
        let shift = if pu.kind == PickupKind::Piezo {
            0.0
        } else {
            let role = match (mag_count, mag_rank) {
                (2, 1) => 2,
                (_, r) => r.min(2),
            };
            mag_rank += 1;
            pu_shifts[role]
        };
        let x_t = g.bridge_dist_x(0, (pu.treble_m + shift).max(0.01));
        let x_b = g.bridge_dist_x(last, (pu.bass_m + shift).max(0.01));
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
            sh.push(egui::Shape::convex_polygon(quad, col::PICKUP, Stroke::new(1.0, col::DIM)));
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
        sh.push(egui::Shape::convex_polygon(
            shade,
            col::ACCENT.gamma_multiply(0.15 + 0.35 * snap.palm),
            Stroke::NONE,
        ));
    }
    let pick_x = g.bridge_dist_x(0, p.pick_position.value() * 1e-3);
    let ty = g.string_y(0, pick_x) - m - 2.0;
    sh.push(egui::Shape::convex_polygon(
        vec![pos2(pick_x - 5.0, ty - 8.0), pos2(pick_x + 5.0, ty - 8.0), pos2(pick_x, ty)],
        col::ACCENT,
        Stroke::NONE,
    ));

    // Bridge (slanted on a multiscale instrument).
    sh.push(Shape::line_segment(g.across(None, 2.0 * px_per_mm), Stroke::new(4.0, col::FRET)));

    // Strings, names and live fingering. Labels and dots are sized from the local string spacing.
    let gap_at = |x: f32| 2.0 * g.spread(x) / (n.max(2) - 1) as f32;
    let label_px = (gap_at(g.x0) * 0.95).clamp(7.0, 12.0);
    for (s, def) in inst.strings.iter().take(n).enumerate() {
        let nut_x = g.fret_x(s, 0.0);
        let a = pos2(nut_x, g.string_y(s, nut_x));
        let b = pos2(g.bridge_x(s), g.string_y(s, g.bridge_x(s)));
        let w = (def.gauge_in * 25.4 * px_per_mm).clamp(0.8, 3.0);
        let c = if def.wound { col::WOUND } else { col::STRING };
        sh.push(Shape::line_segment([a, b], Stroke::new(w, c)));
        sh.push(text(
            &painter,
            pos2(nut_x - gap_at(nut_x) - 6.0, a.y),
            Align2::RIGHT_CENTER,
            note_name(def.note),
            label_px,
            col::TEXT,
        ));
        if let Some(f) = snap.frets[s] {
            let held = snap.held[s];
            let abs_f = (f + capo).min(frets);
            let x = if abs_f <= 0.0 {
                nut_x - 0.5 * gap_at(nut_x) - 3.0
            } else if f <= 0.0 {
                // Open string against a capo: ring right on the capo bar.
                g.fret_x(s, capo)
            } else if fretless {
                // On a fretless neck the fingertip sits on the line.
                g.fret_x(s, abs_f)
            } else {
                // Fingers sit just behind the fret wire.
                g.fret_x(s, abs_f) - 0.35 * (g.fret_x(s, abs_f) - g.fret_x(s, abs_f - 1.0))
            };
            let r = (0.42 * gap_at(x)).clamp(2.5, 8.0);
            let pos = pos2(x, g.string_y(s, x));
            if f <= 0.0 || !held {
                sh.push(Shape::circle_stroke(pos, r - 0.75, Stroke::new(1.5, col::ACCENT)));
            } else {
                sh.push(Shape::circle_filled(pos, r, col::ACCENT));
            }
            if snap.articulation == Articulation::PalmMute || snap.palm > 0.0 {
                sh.push(Shape::circle_stroke(pos, r + 1.5, Stroke::new(1.0, col::DIM)));
            }
        }
    }

    let axis2 = rect.left() + rect.right();
    if left_handed {
        sh.iter_mut().for_each(|s| mirror(s, axis2));
    }
    painter.extend(sh);

    // Right-click returns to automatic fingering.
    if resp.secondary_clicked() {
        return Some(FretboardAction::Hand(0));
    }
    let pressed = resp.hovered() && ui.input(|i| i.pointer.primary_pressed());
    if pressed && let Some(mut pos) = resp.interact_pointer_pos().or(resp.hover_pos()) {
        if left_handed {
            pos.x = axis2 - pos.x;
        }
        let capo_i = capo as i32;
        if let Some((string, fret)) = string_at(&g, pos, frets) {
            return Some(FretboardAction::Play { string, fret: (fret - capo_i).max(0) });
        }
        if pos.x <= g.wire_x(frets) {
            let f = fret_at(&g, pos, frets);
            let rel = if f <= capo_i { 0 } else { f - capo_i };
            return Some(FretboardAction::Hand(rel));
        }
    }
    None
}

/// String and fret under a click on the strings (between the nut and the last fret), if any.
fn string_at(g: &Geo, pos: Pos2, frets: f32) -> Option<(usize, i32)> {
    if g.n == 0 {
        return None;
    }
    let s = (0..g.n).min_by(|&a, &b| {
        (pos.y - g.string_y(a, pos.x)).abs().total_cmp(&(pos.y - g.string_y(b, pos.x)).abs())
    })?;
    let gap = if g.n > 1 { 2.0 * g.spread(pos.x) / (g.n - 1) as f32 } else { 8.0 };
    if (pos.y - g.string_y(s, pos.x)).abs() > 0.5 * gap.max(6.0) {
        return None;
    }
    if pos.x < g.fret_x(s, 0.0) - 0.5 * gap || pos.x > g.fret_x(s, frets) {
        return None;
    }
    let fret = (1..=frets as i32).find(|&f| pos.x <= g.fret_x(s, f as f32)).unwrap_or(0);
    Some((s, if pos.x <= g.fret_x(s, 0.0) + 2.0 { 0 } else { fret }))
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

/// A laid-out text shape (so the drawing can be mirrored before it is painted).
fn text(
    painter: &Painter,
    pos: Pos2,
    align: Align2,
    s: impl ToString,
    size: f32,
    color: Color32,
) -> Shape {
    let galley = painter.layout_no_wrap(s.to_string(), FontId::monospace(size), color);
    let r = align.anchor_size(pos, galley.size());
    Shape::galley(r.min, galley, color)
}

/// A vector outline (millimetres) filled and edged, with its origin at `at`.
fn outline_shapes(sh: &mut Vec<Shape>, o: &Outline, at: Pos2, px_per_mm: f32) {
    let pts: Vec<Pos2> = o.points.iter().map(|p| at + *p * px_per_mm).collect();
    let mesh = Mesh {
        vertices: pts.iter().map(|&pos| Vertex { pos, uv: WHITE_UV, color: col::BODY }).collect(),
        indices: o.triangles.clone(),
        ..Default::default()
    };
    sh.push(Shape::mesh(mesh));
    sh.push(Shape::closed_line(pts, Stroke::new(1.2, col::BODY_EDGE)));
}

/// Mirrors a shape about the vertical line `x = axis2 / 2`.
fn mirror(shape: &mut Shape, axis2: f32) {
    let fx = |p: &mut Pos2| p.x = axis2 - p.x;
    match shape {
        Shape::Vec(v) => v.iter_mut().for_each(|s| mirror(s, axis2)),
        Shape::Circle(c) => fx(&mut c.center),
        Shape::LineSegment { points, .. } => points.iter_mut().for_each(fx),
        Shape::Path(p) => p.points.iter_mut().for_each(fx),
        Shape::Mesh(m) => {
            std::sync::Arc::make_mut(m).vertices.iter_mut().for_each(|v| fx(&mut v.pos))
        }
        Shape::Rect(r) => {
            r.rect = Rect::from_min_max(
                pos2(axis2 - r.rect.max.x, r.rect.min.y),
                pos2(axis2 - r.rect.min.x, r.rect.max.y),
            )
        }
        Shape::Text(t) => t.pos.x = axis2 - t.pos.x - t.galley.size().x,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn noctule_pickups_clear_the_board_and_each_other_at_full_shift() {
        let inst = wingfret_instrument::parse(crate::NOCTULE_TOML).unwrap().def;
        let g = super::Geo::new(&inst, 1.0, 0.0, 0.0);
        let end = inst.fret_count as f32 + super::BOARD_OVERHANG_FRETS;
        let bridge = &inst.pickups[0];
        let neck = &inst.pickups[1];
        let shift_m = 0.020;
        for i in 0..g.n {
            let t = i as f32 / (g.n - 1) as f32;
            let edge = |pu: &wingfret_instrument::PickupDef, sign: f32| {
                let centre_m = pu.treble_m + t * (pu.bass_m - pu.treble_m);
                let half_m = 0.5 * (pu.coil_spacing_m + pu.aperture_m.max(0.008));
                g.bridge_dist_x(i, centre_m + sign * (shift_m + half_m))
            };
            assert!(edge(neck, 1.0) - g.fret_x(i, end) > 6.0);
            assert!(edge(bridge, 1.0) - edge(neck, -1.0) > 7.9);
        }
    }

    #[test]
    fn logo_bitmap_matches_its_size() {
        assert_eq!(super::LOGO_RGBA.len(), super::LOGO_PX[0] * super::LOGO_PX[1] * 4);
        let _ = super::logo_image();
    }
}

#[cfg(test)]
mod instrument_tests {
    use super::*;
    use crate::{NOCTULE_TOML, WREN_TOML, state::SavedState};

    #[test]
    fn idle_selection_uses_the_project_copy_only_for_its_own_instrument() {
        let params = WingfretParams::default();
        let mut saved = SavedState::new(WREN_TOML);
        saved.instrument_toml = WREN_TOML.replace("fret_count = 24", "fret_count = 200");
        *params.state.write().unwrap() = saved.clone();
        let project = selected_instrument(&params, "Wren", WREN_TOML);
        assert!(!project.warnings.is_empty());
        let selected = selected_instrument(&params, "Noctule", NOCTULE_TOML);
        assert_eq!(selected.def.strings.len(), 9);
        assert!(selected.warnings.is_empty());
        assert_eq!(*params.state.read().unwrap(), saved);
    }

    #[test]
    fn the_fretboard_shown_is_the_one_played_under_a_recalled_tuning() {
        // Codex's probe of 16:36Z: a Wren recalled in Drop D with the high E down as well.
        let params = WingfretParams::default();
        let mut saved = SavedState::new(WREN_TOML);
        saved.tuning = "Drop D".into();
        saved.string_offsets = vec![-2, 0, 0, 0, 0, 0];
        *params.state.write().unwrap() = saved.clone();
        let shown = selected_instrument(&params, "Wren", WREN_TOML);
        assert_eq!((shown.def.strings[5].note, shown.def.strings[0].note), (38.0, 62.0));
        // The same instrument the engine is given, and the saved state untouched.
        let (_, played) = crate::state::resolve(saved.clone(), WREN_TOML, "Wren", WREN_TOML);
        assert_eq!(shown.def, played);
        assert_eq!(*params.state.read().unwrap(), saved);
        assert!(shown.warnings.is_empty(), "{:?}", shown.warnings);
        // A version-1 session shows its own tuning, and a stray tuning field is ignored.
        let mut version_1 = saved.clone();
        version_1.version = 1;
        *params.state.write().unwrap() = version_1.clone();
        let shown = selected_instrument(&params, "Wren", WREN_TOML);
        assert_eq!(shown.def.strings[5].note, 40.0);
        assert_eq!(*params.state.read().unwrap(), version_1);
        // Another instrument in the selector is the built-in one, whatever the project saved.
        let shown = selected_instrument(&params, "Noctule", NOCTULE_TOML);
        assert_eq!(shown.def.strings.len(), 9);
    }
}
