//! Plugin window: a code-drawn horizontal fretboard with live fingering, plus the main
//! performance controls.
//!
//! The neck, frets, strings, pickups and bridge are drawn from the instrument file in real-world
//! units: one pixels-per-millimetre scale for the whole instrument (architecture section 15).
//! The body and headstock are vector assets in millimetres (see [`crate::art`]) placed at the bridge
//! and the nut. The left-handed view mirrors the whole drawing.

use crate::params::effective_position;
use crate::params::{CabParam, InputModeParam, SelectorParam, StrumModeParam, WingfretParams};
use crate::presets::Preset;
use crate::shared::{Shared, Snapshot};
use crate::state::{Cause, Refused, STANDARD, SavedState};
use crate::{art, finish};
use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, pos2, vec2};
use nice_plug::context::gui::{GuiContext, ParamSetter};
use nice_plug::prelude::Param;
use nice_plug_egui::{NiceEguiApp, widgets};
use std::sync::Arc;
use wingfret_instrument::tuning::{self, TuningError};
use wingfret_instrument::{InstrumentDef, MAX_STRINGS, PickupKind};
use wingfret_perform::Articulation;
use wingfret_perform::performer::MAX_KEYSWITCH_BASE;

/// Window sizes: the bass entry is wider for the longer neck.
pub const WINDOW_W: f32 = 1100.0;
pub const WINDOW_H: f32 = 680.0;
pub const BASS_WINDOW_W: f32 = 1300.0;
/// Tallest the instrument drawing may be; a wider body makes the whole drawing smaller.
const MAX_DRAWING_H_PX: f32 = 370.0;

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
    family: &'static str,
    params: Arc<WingfretParams>,
    shared: Arc<Shared>,
    inst: InstrumentDef,
    instrument_files: &'static [&'static str],
    // The selector and host state can change while audio processing is suspended.
    selection: (usize, u32),
    warnings: Vec<String>,
    /// What the tuning controls show, read again with `inst` whenever the selection does.
    tuning: TuningView,
    /// Why the last change of tuning was refused, shown until the next change is made.
    refusal: Option<String>,
    /// What the semitone controls remember from one frame to the next: a drag, a cancelled edit.
    semitones: SemitoneMemory,
    gui: Option<GuiContext>,
    /// User IR path being typed, and the watched-state counter when it was last synced.
    ir_text: String,
    ir_sets: u32,
    presets: Vec<Preset>,
    instruments: &'static [&'static str],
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

// Keep the host enum stable. For two pickups all three interior values sound both.
fn pickup_positions(count: usize) -> &'static [(SelectorParam, &'static str)] {
    use SelectorParam::*;
    match count {
        0 | 1 => &[],
        2 => &[(Bridge, "Bridge"), (Middle, "Both"), (Neck, "Neck")],
        _ => &[
            (Bridge, "Bridge"),
            (BridgeMiddle, "Bridge + Middle"),
            (Middle, "Middle"),
            (MiddleNeck, "Middle + Neck"),
            (Neck, "Neck"),
        ],
    }
}

fn pickups(
    ui: &mut egui::Ui,
    setter: &ParamSetter,
    n: &mut usize,
    p: &WingfretParams,
    inst: &InstrumentDef,
) {
    let mut magnetic = inst.pickups.iter().filter(|pu| pu.kind != PickupKind::Piezo);
    let Some(first) = magnetic.next() else { return };
    let count = 1 + magnetic.count();
    ui.label("Pickup");
    if count == 1 {
        ui.label(&first.name);
    } else {
        let now = effective_position(count, p.pickup.value());
        let positions = pickup_positions(count);
        let label = positions.iter().find(|(v, _)| *v == now).unwrap().1;
        egui::ComboBox::from_id_salt(("pickup", count))
            .selected_text(label)
            .width(CHOICE_W)
            .show_ui(ui, |ui| {
                for &(v, name) in positions {
                    if ui.selectable_label(now == v, name).clicked() {
                        setter.begin_set_parameter(&p.pickup);
                        setter.set_parameter(&p.pickup, v);
                        setter.end_set_parameter(&p.pickup);
                    }
                }
            });
    }
    next_cell(ui, n);
    slider(
        ui,
        setter,
        n,
        if count == 1 { "Pickup level" } else { "Bridge level" },
        &p.pu_bridge_level,
    );
    if count >= 3 {
        slider(ui, setter, n, "Middle level", &p.pu_middle_level);
    }
    if count >= 2 {
        slider(ui, setter, n, "Neck level", &p.pu_neck_level);
    }
    while !(*n).is_multiple_of(PER_ROW) {
        skip(ui, n);
    }
    if inst.pickups.iter().any(|pu| pu.kind == PickupKind::Humbucker) {
        choice(ui, setter, n, "Coil split", &p.coil_split);
    } else {
        skip(ui, n);
    }
    slider(
        ui,
        setter,
        n,
        if count == 1 { "Pickup shift" } else { "Bridge shift" },
        &p.pu_bridge_shift,
    );
    if count >= 3 {
        slider(ui, setter, n, "Middle shift", &p.pu_middle_shift);
    }
    if count >= 2 {
        slider(ui, setter, n, "Neck shift", &p.pu_neck_shift);
    }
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

/// What the tuning controls show for the instrument in the selector.
struct TuningView {
    /// The preset's name as the project saves it.
    preset: String,
    /// What the selector shows: the preset's name, with "+ per string" after it once a per-string
    /// semitone differs from zero.
    shown: String,
    /// Whether a per-string semitone differs from zero, so there is something to return from.
    per_string: bool,
    /// The presets the selector lists: those for the instrument's string count, Standard alone
    /// when it has none.
    presets: Vec<&'static str>,
    /// The per-string semitones, one a string, in the file's string order.
    offsets: Vec<i8>,
}

/// The only row a selector has for a string count without presets.
const STANDARD_ALONE: &[tuning::Tuning] = &[tuning::Tuning { name: STANDARD, offsets: &[] }];

/// The tuning controls' view of the project's state for instrument `name` (`file` is its
/// built-in file): the project's copy, brought up to date; a new state when the selector has
/// just left another instrument. Read-only.
fn tuning_view(params: &WingfretParams, name: &str, file: &str) -> TuningView {
    let saved = params.state.read().map(|s| s.clone()).unwrap_or_default();
    let state = crate::state::resolve(saved, file, name, file).0;
    let offsets = state.offsets_shown(file);
    let presets: Vec<&'static str> =
        tuning::presets(offsets.len()).unwrap_or(STANDARD_ALONE).iter().map(|t| t.name).collect();
    TuningView {
        preset: state.tuning.clone(),
        shown: state.tuning_shown(),
        per_string: offsets.iter().any(|&semitone| semitone != 0),
        presets,
        offsets,
    }
}

/// Change the tuning of instrument `name` (`file` is its built-in file). `edit` gives the state
/// wanted, from the project's state for that instrument, or [`Cause`] says why there is none.
/// A wanted state is written as a host writes a loaded project, counted: the builder thread
/// builds the engine again from it, and the fretboard is read again from it. It is written only
/// while the state is still the one it was made from: a project the host has loaded in the
/// meantime stands, and the change is refused. A refused one changes nothing, the counter
/// included; one equal to the present state is not written. For the editor's thread, never the
/// audio thread's.
fn tuning_edit(
    params: &WingfretParams,
    name: &str,
    file: &str,
    edit: impl FnOnce(&SavedState) -> Result<SavedState, Cause>,
) -> Result<(), Refused> {
    let saved = params.state.read().map(|s| s.clone()).unwrap_or_default();
    let current = crate::state::resolve(saved.clone(), file, name, file).0;
    let next = edit(&current).map_err(Refused::Cannot)?;
    if next == current {
        return Ok(());
    }
    if params.state.set_counted_if_unchanged(&saved, next) {
        Ok(())
    } else {
        Err(Refused::Replaced)
    }
}

/// The line the window shows for a change it would not make, in a player's terms: a string is
/// the one open at the note on its control, `shown` being the instrument as drawn.
fn refusal_line(refused: &Refused, shown: &InstrumentDef) -> String {
    let line = match refused {
        Refused::Replaced => "The project changed while the tuning was being changed.".into(),
        Refused::Cannot(Cause::NotATuning { name, strings }) => {
            format!("\"{name}\" is not a tuning for an instrument with {strings} strings.")
        }
        Refused::Cannot(Cause::NoString { string }) => {
            format!("The instrument has no string {}.", string + 1)
        }
        Refused::Cannot(Cause::Tuning(TuningError::NoStrings)) => {
            "The instrument has no strings.".into()
        }
        Refused::Cannot(Cause::Tuning(TuningError::StringCount { given, strings })) => {
            format!("There are semitones for {given} strings and the instrument has {strings}.")
        }
        Refused::Cannot(Cause::Tuning(TuningError::TooLow { string, .. })) => format!(
            "The {} string would go below the lowest an instrument can be tuned to.",
            string_open_at(shown, *string)
        ),
        Refused::Cannot(Cause::Tuning(TuningError::TooHigh { string, .. })) => format!(
            "The {} string would go above the highest an instrument can be tuned to.",
            string_open_at(shown, *string)
        ),
        Refused::Cannot(Cause::Tuning(TuningError::Tension {
            string, tension, lo, hi, ..
        })) => {
            format!(
                "The {} string would need {tension:.0} N of tension, where a string takes {lo:.0} to {hi:.0} N.",
                string_open_at(shown, *string)
            )
        }
    };
    format!("Not changed: {line}")
}

/// A string as its control names it: open at E2. A string the instrument does not have is its
/// number from the treble, as the file counts it.
fn string_open_at(shown: &InstrumentDef, string: usize) -> String {
    shown
        .strings
        .get(string)
        .map_or_else(|| format!("string {}", string + 1), |d| note_label(d.note))
}

/// Keys the keyswitches take above their base: the articulations, then, when a keyboard is
/// strummed, the performer's four stroke keys.
const KEYS_ABOVE_BASE: i32 = Articulation::KEYSWITCHES.len() as i32;
const STROKE_KEYS: i32 = 4;

/// A line for the window when the keyswitches would take notes this instrument sounds, as when
/// a tuning drops the low string down among them. Nothing is moved: the player is told, and
/// where the base is set. None when the keyswitches are off, do not apply to the input mode, or
/// sit clear of the instrument's notes from its lowest open string to its last fret.
fn keyswitch_overlap(p: &WingfretParams, inst: &InstrumentDef) -> Option<String> {
    let keyboard = p.input_mode.value() == InputModeParam::Keyboard;
    keyswitch_line(
        p.keyswitches.value() && p.input_mode.value() != InputModeParam::Guitar,
        keyboard && p.strum_mode.value() != StrumModeParam::Off,
        p.keyswitch_base.value(),
        p.capo.value(),
        inst,
    )
}

/// [`keyswitch_overlap`] in the values it reads, for a test to give them directly. The keys are
/// the performer's: the articulation keyswitches from the base, and the stroke keys after them
/// only when a keyboard is strummed, as its `stroke_key` has it. A capo raises the open notes
/// and leaves the last fret where it is.
fn keyswitch_line(
    keys_on: bool,
    strumming: bool,
    base: i32,
    capo: i32,
    inst: &InstrumentDef,
) -> Option<String> {
    if !keys_on {
        return None;
    }
    let base = base.clamp(0, MAX_KEYSWITCH_BASE as i32);
    let top = base + KEYS_ABOVE_BASE - 1 + if strumming { STROKE_KEYS } else { 0 };
    let capo = capo.max(0) as f32;
    let frets = if inst.fret_count == 0 { 24.0 } else { inst.fret_count as f32 };
    let lowest = inst.strings.iter().map(|s| s.note + capo).fold(f32::MAX, f32::min).round() as i32;
    let highest =
        inst.strings.iter().map(|s| s.note).fold(f32::MIN, f32::max).round() as i32 + frets as i32;
    let (from, to) = (lowest.max(base), highest.min(top));
    if from > to {
        return None;
    }
    let taken = if from == to {
        format!("its note {from} switches")
    } else {
        format!("its notes {from} to {to} switch")
    };
    let keys = if strumming { "Keyswitches and stroke keys" } else { "Keyswitches" };
    Some(format!(
        "{keys} take MIDI {base} to {top}, and this instrument sounds from {lowest} to \
         {highest}: {taken} instead of sounding. Set Keyswitch Base Key to 0, or switch \
         Keyswitches off, on the MIDI & tuning tab."
    ))
}

/// A note as the tuning controls name a string by it, with its octave: E2.
fn note_label(note: f32) -> String {
    format!("{}{}", note_name(note), note.div_euclid(12.0) as i32 - 1)
}

/// What the semitone controls remember from one frame to the next.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct SemitoneMemory {
    /// The control being dragged and the value it last showed.
    drag: Option<(usize, i8)>,
    /// The control whose text edit had the focus in the last frame it was drawn.
    editing: Option<usize>,
    /// The control whose text edit Escape ended. The toolkit commits that text a frame later
    /// all the same; that commit is expected here, and dropped.
    cancelled: Option<usize>,
}

/// What the toolkit reports of a semitone control in one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ControlFrame {
    drag_started: bool,
    dragged: bool,
    gained_focus: bool,
    has_focus: bool,
    escape: bool,
    changed: bool,
}

impl ControlFrame {
    fn of(response: &egui::Response, ui: &egui::Ui) -> Self {
        Self {
            drag_started: response.drag_started(),
            dragged: response.dragged(),
            gained_focus: response.gained_focus(),
            has_focus: response.has_focus(),
            escape: ui.input(|i| i.key_pressed(egui::Key::Escape)),
            changed: response.changed(),
        }
    }
}

/// What a semitone control asks of the project's state in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SemitoneChange {
    /// Nothing.
    Nothing,
    /// A drag on the control is going on.
    Dragging,
    /// The control let go of a value equal to the one stored, or of a cancelled edit: nothing
    /// is to be written, and nothing is remembered any more.
    Released,
    /// Write this many semitones for this string.
    Write(usize, i8),
}

/// The rule of the semitone controls, in two steps a frame: the value each control is drawn
/// with, and what it asks for once drawn. A drag is one change, written when it ends: every
/// write builds the engine again, and a drag would do that at each step it passed through.
/// Text is committed by the toolkit when its edit ends, by Enter or by losing focus.
impl SemitoneMemory {
    /// The value to hand the control of `string`: where a drag on it has got to, else what is
    /// stored. On a frame where the pointer is still the toolkit writes nothing into the value
    /// it is given, so a control drawn from the stored value would fall back to it on every
    /// still frame, and the frame of the release is always still.
    fn seed(&self, string: usize, stored: i8) -> i8 {
        match self.drag {
            Some((at, value)) if at == string => value,
            _ => stored,
        }
    }

    /// The control of `string` has been drawn with [`seed`](Self::seed) and reports `frame`;
    /// `shown` is what it left in the value it was given.
    fn after(
        &mut self,
        string: usize,
        stored: i8,
        shown: i8,
        frame: ControlFrame,
    ) -> SemitoneChange {
        if frame.drag_started || frame.dragged {
            self.drag = Some((string, shown));
            return SemitoneChange::Dragging;
        }
        if let Some((at, last)) = self.drag
            && at == string
        {
            // The drag has ended, here or wherever the pointer was let go, whether or not the
            // value moved.
            self.drag = None;
            return if last == stored {
                SemitoneChange::Released
            } else {
                SemitoneChange::Write(string, last)
            };
        }
        // Text. The toolkit commits it when the edit ends, by Enter or by losing focus. Escape
        // ends the edit too, and has taken the focus by the time the control is drawn in that
        // frame: the edit it ended is the one that had the focus last frame. The toolkit
        // commits that text a frame later all the same, and that commit is dropped. One memory
        // serves every control of the row, each of which passes here once a frame.
        // Every control sees the escape in that frame; the edit it ended is the one that had
        // the focus, and only that control's pass here may arm the drop.
        if frame.escape && self.editing == Some(string) {
            self.cancelled = self.editing;
        }
        if frame.has_focus {
            self.editing = Some(string);
        } else if self.editing == Some(string) {
            self.editing = None;
        }
        if frame.gained_focus {
            self.cancelled = None;
        }
        if frame.changed && !frame.has_focus {
            if self.cancelled == Some(string) {
                self.cancelled = None;
                return SemitoneChange::Released;
            }
            if shown != stored {
                return SemitoneChange::Write(string, shown);
            }
        }
        SemitoneChange::Nothing
    }
}

impl Editor {
    pub fn new(
        family: &'static str,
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
        let tuning = tuning_view(&params, instruments[index], instrument_files[index]);
        Self {
            family,
            params,
            shared,
            inst: loaded.def,
            instrument_files,
            selection,
            warnings: loaded.warnings,
            tuning,
            refusal: None,
            semitones: SemitoneMemory::default(),
            gui: None,
            ir_text,
            ir_sets,
            presets,
            instruments,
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
        self.semitones = SemitoneMemory::default();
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
            self.tuning = tuning_view(p, self.instruments[index], self.instrument_files[index]);
            self.refusal = None;
            self.selection = selection;
            self.semitones = SemitoneMemory::default();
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
                ui.label(egui::RichText::new(self.family).size(17.));
                ui.add_space(12.);
                let count = self.instruments.len();
                let step = |ui: &mut egui::Ui, glyph: &str, next: usize| {
                    if ui.button(glyph).clicked() {
                        setter.begin_set_parameter(&p.instrument);
                        setter.set_parameter(&p.instrument, next as i32);
                        setter.end_set_parameter(&p.instrument);
                    }
                };
                step(ui, "<", (index + count - 1) % count);
                choice_box(ui, &setter, "Instrument", &p.instrument, 155.0);
                step(ui, ">", (index + 1) % count);
                ui.add_space(14.);
                // The tuning: kept in the project's state, not a parameter, so no preset carries
                // it. A change is a counted write of the state, as a loaded project is.
                ui.label("Tuning");
                let mut chosen_tuning: Option<&'static str> = None;
                egui::ComboBox::from_id_salt("tuning")
                    .selected_text(&self.tuning.shown)
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for name in &self.tuning.presets {
                            if ui.selectable_label(self.tuning.preset == *name, *name).clicked() {
                                chosen_tuning = Some(*name);
                            }
                        }
                    });
                if let Some(name) = chosen_tuning {
                    let file = self.instrument_files[index];
                    self.refusal = tuning_edit(p, self.instruments[index], file, move |state| {
                        state.with_preset(file, name)
                    })
                    .err()
                    .map(|why| refusal_line(&why, &self.inst));
                }
                let available = || {
                    self.presets
                        .iter()
                        .filter(|pr| pr.instrument.eq_ignore_ascii_case(self.instruments[index]))
                };
                let active =
                    available().find(|pr| pr.matches_sound(p, self.instruments, &self.inst));
                ui.add_space(14.);
                ui.label("Preset");
                egui::ComboBox::from_id_salt(("preset", index))
                    .selected_text(active.map_or("Preset · Custom", |pr| pr.name.as_str()))
                    .width(185.)
                    .show_ui(ui, |ui| {
                        for pr in available() {
                            if ui
                                .selectable_label(
                                    active.is_some_and(|a| a.name == pr.name),
                                    &pr.name,
                                )
                                .clicked()
                            {
                                pr.apply(p, &setter, self.instruments);
                            }
                        }
                    });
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
            // Whole semitones on top of the preset, one control a string, in the order the
            // fretboard draws the strings, the first of the file highest.
            ui.add_space(6.0);
            let n = self.inst.strings.len().min(MAX_STRINGS);
            let notes: Vec<f32> = self.inst.strings.iter().take(n).map(|d| d.note).collect();
            let offsets = self.tuning.offsets.clone();
            let mut edits: Vec<(usize, i8)> = Vec::new();
            let mut back_to_preset = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new("String offsets  ·  semitones").color(col::DIM));
                for (string, &note) in notes.iter().enumerate() {
                    let stored = offsets.get(string).copied().unwrap_or(0);
                    let mut semitones = self.semitones.seed(string, stored);
                    let control = egui::DragValue::new(&mut semitones)
                        .range(-24..=24)
                        .speed(0.25)
                        .prefix(format!("{} ", note_label(note)))
                        .update_while_editing(false);
                    let response = ui.add_sized([60.0, 20.0], control).on_hover_text(format!(
                        "Open at {}. Whole semitones on top of the tuning preset: drag, or click \
                         to type.",
                        note_label(note)
                    ));
                    // The rule is `SemitoneMemory`: a drag is one change, written when it ends,
                    // and so is a typed value.
                    if let SemitoneChange::Write(at, semitones) = self.semitones.after(
                        string,
                        stored,
                        semitones,
                        ControlFrame::of(&response, ui),
                    ) {
                        edits.push((at, semitones));
                    }
                }
                if ui
                    .add_enabled(self.tuning.per_string, egui::Button::new("Return to preset"))
                    .on_hover_text(format!(
                        "Clear the per-string semitones and keep the {} preset.",
                        self.tuning.preset
                    ))
                    .clicked()
                {
                    back_to_preset = true;
                }
                // The opening is the line's own, from `refusal_line`, and is written nowhere else.
                if let Some(line) = &self.refusal {
                    ui.label(egui::RichText::new(line).color(col::ACCENT));
                }
            });
            let file = self.instrument_files[index];
            for (string, semitones) in edits {
                self.refusal = tuning_edit(p, self.instruments[index], file, move |state| {
                    state.with_string_offset(file, string, semitones)
                })
                .err()
                .map(|why| refusal_line(&why, &self.inst));
            }
            if back_to_preset {
                self.refusal = tuning_edit(p, self.instruments[index], file, |state| {
                    state.with_preset_alone(file)
                })
                .err()
                .map(|why| refusal_line(&why, &self.inst));
            }
            if let Some(line) = keyswitch_overlap(p, &self.inst) {
                ui.label(egui::RichText::new(line).color(col::ACCENT));
            }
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
                    "Hold a string to play. Click a fret number to lock the hand. Click the nut or right-click for automatic fingering.",
                )
                .color(col::DIM)
                .size(11.0),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().button_padding = vec2(12., 5.);
                for (tab, name) in Tab::ALL {
                    ui.selectable_value(&mut self.tab, tab, name);
                }
            });
            ui.add_space(4.0);
            let mut controls = egui::Frame::new()
                .fill(col::PANEL)
                .corner_radius(8.)
                .inner_margin(10.)
                .begin(ui);
            controls.content_ui.set_min_width(controls.content_ui.available_width());
            let n = &mut 0;
            egui::Grid::new(("controls", self.tab as u8))
                .num_columns(2 * PER_ROW)
                .spacing([8.0, 6.0])
                .show(&mut controls.content_ui, |ui| match self.tab {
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
                        slider(ui, &setter, n, "Piezo mix", &p.piezo_mix);
                        choice(ui, &setter, n, "Fretless", &p.fretless);
                        choice(ui, &setter, n, "Strings", &p.string_set);
                        skip(ui, n);
                        pickups(ui, &setter, n, p, &self.inst);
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
            controls.end(ui);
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
    sh.push(Shape::rect_filled(rect, 8.0, col::BORDER));
    let m = BOARD_MARGIN_MM * px_per_mm;
    let end = frets + BOARD_OVERHANG_FRETS;

    // Body at the bridge (the middle of a slanted bridge), headstock at the nut.
    let bridge = pos2(0.5 * (g.bridge_x(0) + g.bridge_x(last)), g.mid_y);
    let nut = pos2(0.5 * (g.fret_x(0, 0.0) + g.fret_x(last, 0.0)), g.mid_y);
    match body {
        Some(b) => finish::paint(ui.ctx(), &mut sh, b, bridge, px_per_mm, &inst.body),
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
        Some(h) => finish::paint(ui.ctx(), &mut sh, h, nut, px_per_mm, &inst.body),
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

    if let Some(h) = head {
        // Pair the tuners on the two sides of the headstock. Find the
        // widest interior span at each post to avoid the feather cutouts.
        let treble = n.div_ceil(2);
        for s in 0..n {
            let upper = s < treble;
            let rank = if upper { s } else { last - s };
            let x = h.min.x * (0.24 + 0.38 * rank as f32 / treble.saturating_sub(1).max(1) as f32);
            let Some((lo, hi)) = finish::span(h, x) else { continue };
            let sign = if upper { -1. } else { 1. };
            let y = if upper { lo } else { hi };
            let edge = nut + vec2(x, y) * px_per_mm;
            let peg = edge - vec2(0., sign * 9.) * px_per_mm;
            let button = edge + vec2(0., sign * 6.) * px_per_mm;
            let start = pos2(g.fret_x(s, 0.), g.string_y(s, g.fret_x(s, 0.)));
            sh.push(Shape::line_segment([start, peg], Stroke::new(1., col::STRING)));
            sh.push(Shape::line_segment([edge, button], Stroke::new(3., col::FRET)));
            sh.push(Shape::rect_filled(
                Rect::from_center_size(button, vec2(12., 6.) * px_per_mm),
                3.,
                col::FRET,
            ));
            finish::post(&mut sh, peg, 5. * px_per_mm);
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

    for (a, b) in [(nut_a, end_a), (nut_b, end_b)] {
        sh.push(Shape::line_segment([a, b], Stroke::new(1.7, col::WOUND)));
    }
    for i in 1..24 {
        let t = i as f32 / 24.;
        sh.push(Shape::line_segment(
            [nut_a.lerp(nut_b, t), end_a.lerp(end_b, t)],
            Stroke::new(0.65, Color32::from_black_alpha(28 + (i * 19 % 45) as u8)),
        ));
    }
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
        let at = pos2(x, y + 1.);
        sh.push(Shape::rect_filled(Rect::from_center_size(at, vec2(17., 14.)), 3., col::BORDER));
        sh.push(text(&painter, at, Align2::CENTER_CENTER, f.to_string(), 11.0, col::TEXT));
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
            sh.push(egui::Shape::convex_polygon(quad, col::PICKUP, Stroke::new(1.4, col::FRET)));
            if pu.kind != PickupKind::Piezo {
                for s in 0..n {
                    let x = top.x + (bot.x - top.x) * s as f32 / last.max(1) as f32;
                    finish::post(
                        &mut sh,
                        pos2(x, g.string_y(s, x)),
                        half_w.min(2.5 * px_per_mm) * 0.84,
                    );
                }
            }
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

    for s in 0..n {
        let x = g.bridge_x(s);
        let y = g.string_y(s, x);
        let saddle = Rect::from_center_size(pos2(x + 5. * px_per_mm, y), vec2(17., 6.) * px_per_mm);
        sh.push(Shape::rect_filled(saddle.expand(1.), 1., col::BORDER));
        sh.push(Shape::rect_filled(saddle, 1., col::FRET));
        sh.push(Shape::line_segment(
            [saddle.left_center(), saddle.right_center()],
            Stroke::new(2., col::BODY),
        ));
        finish::post(&mut sh, pos2(x + 10. * px_per_mm, y), 2.1 * px_per_mm);
    }

    // Strings, names and live fingering. Labels and dots are sized from the local string spacing.
    let gap_at = |x: f32| 2.0 * g.spread(x) / (n.max(2) - 1) as f32;
    let label_px = (gap_at(g.x0) * 0.95).clamp(7.0, 12.0);
    for (s, def) in inst.strings.iter().take(n).enumerate() {
        let nut_x = g.fret_x(s, 0.0);
        let a = pos2(nut_x, g.string_y(s, nut_x));
        let b = pos2(g.bridge_x(s), g.string_y(s, g.bridge_x(s)));
        let w = (def.gauge_in * 25.4 * px_per_mm).clamp(0.8, 3.0);
        let c = if def.wound { col::WOUND } else { col::STRING };
        sh.push(Shape::line_segment(
            [a + vec2(0., 1.4), b + vec2(0., 1.4)],
            Stroke::new(w + 0.6, Color32::from_black_alpha(155)),
        ));
        sh.push(Shape::line_segment([a, b], Stroke::new(w, c)));
        let label = pos2(nut_x - gap_at(nut_x) - 6.0, a.y);
        sh.push(Shape::rect_filled(
            Rect::from_center_size(
                label - vec2(0.35 * label_px, 0.),
                vec2(1.7 * label_px, gap_at(nut_x) + 0.4),
            ),
            1.,
            col::BORDER,
        ));
        sh.push(text(
            &painter,
            label,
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
    fn selector_labels_cover_the_distinct_magnetic_positions() {
        use super::{SelectorParam::*, effective_position, pickup_positions};
        assert!(pickup_positions(0).is_empty());
        assert!(pickup_positions(1).is_empty());
        assert_eq!(pickup_positions(2), &[(Bridge, "Bridge"), (Middle, "Both"), (Neck, "Neck")]);
        assert_eq!(pickup_positions(3).len(), 5);
        for value in [Bridge, BridgeMiddle, Middle, MiddleNeck, Neck] {
            assert_eq!(effective_position(3, value), value);
            let dual = effective_position(2, value);
            assert_eq!(
                dual,
                match value {
                    Bridge | Neck => value,
                    _ => Middle,
                }
            );
        }
    }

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

#[cfg(test)]
mod tuning_tests {
    use super::*;
    use crate::{Entry, Guitars, NOCTULE_TOML, WREN_TOML, state::SavedState};

    fn index_of(name: &str) -> usize {
        <Guitars as Entry>::DEFAULTS
            .instruments
            .iter()
            .position(|n| *n == name)
            .expect("a built-in instrument")
    }

    #[test]
    fn a_tuning_edit_on_the_same_instrument_is_counted_and_the_engine_and_fretboard_follow() {
        let params = WingfretParams::default();
        let played = crate::resolve_instrument::<Guitars>(&params, 0);
        assert_eq!(played.strings[5].note, 40.0);
        let sets = params.state.sets();
        tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_preset(WREN_TOML, "Drop D")).unwrap();
        // The counter the audio thread compares has moved by one, so the builder thread is
        // asked for the instrument again.
        assert_eq!(params.state.sets(), sets + 1);
        // What the builder thread reads when it builds, and what the fretboard shows: one
        // instrument, and not the one before.
        let rebuilt = crate::resolve_instrument::<Guitars>(&params, 0);
        assert_eq!(rebuilt, selected_instrument(&params, "Wren", WREN_TOML).def);
        assert_eq!(rebuilt.strings[5].note, 38.0);
        assert_ne!(rebuilt, played);
        // A semitone on the high E, then another preset under it: each counted once, the
        // semitone kept, and the selector saying so.
        tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_string_offset(WREN_TOML, 0, -1))
            .unwrap();
        tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_preset(WREN_TOML, "Double drop D"))
            .unwrap();
        assert_eq!(params.state.sets(), sets + 3);
        let view = tuning_view(&params, "Wren", WREN_TOML);
        assert_eq!(view.shown, "Double drop D + per string");
        assert_eq!(view.preset, "Double drop D");
        assert!(view.per_string);
        assert_eq!(view.offsets, vec![-1, 0, 0, 0, 0, 0]);
        assert_eq!(
            view.presets,
            tuning::presets(6).unwrap().iter().map(|t| t.name).collect::<Vec<_>>()
        );
        let def = crate::resolve_instrument::<Guitars>(&params, 0);
        assert_eq!((def.strings[0].note, def.strings[5].note), (61.0, 38.0));
        assert_eq!(selected_instrument(&params, "Wren", WREN_TOML).def, def);
    }

    #[test]
    fn a_refused_tuning_edit_changes_nothing_not_even_the_counter() {
        let params = WingfretParams::default();
        let saved =
            SavedState { string_offsets: vec![0, 0, 0, 0, 0, -14], ..SavedState::new(WREN_TOML) };
        *params.state.write().unwrap() = saved.clone();
        let sets = params.state.sets();
        // C standard under the kept semitone would take the low string to MIDI 22; and the
        // semitone alone could not go that far in Standard either.
        let why =
            tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_preset(WREN_TOML, "C standard"))
                .unwrap_err();
        assert_eq!(
            why,
            Refused::Cannot(Cause::Tuning(TuningError::TooLow {
                string: 5,
                ordinal: 1,
                note: 22.0,
                floor: 23.0
            }))
        );
        let why =
            tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_string_offset(WREN_TOML, 5, -18))
                .unwrap_err();
        assert_eq!(
            why,
            Refused::Cannot(Cause::Tuning(TuningError::TooLow {
                string: 5,
                ordinal: 1,
                note: 22.0,
                floor: 23.0
            }))
        );
        assert_eq!(*params.state.read().unwrap(), saved, "neither field changes");
        assert_eq!(params.state.sets(), sets, "and the engine is not asked for anything");
        // The preset already chosen is no change, and is not counted.
        tuning_edit(&params, "Wren", WREN_TOML, |s| s.with_preset(WREN_TOML, "Standard")).unwrap();
        assert_eq!(params.state.sets(), sets);
    }

    #[test]
    fn a_chain_of_selector_changes_ends_in_standard_and_a_reloaded_project_in_its_tuning() {
        // Through the plugin's own path, the one the builder thread and activation take.
        let params = WingfretParams::default();
        let project = SavedState { tuning: "Drop D".into(), ..SavedState::new(WREN_TOML) };
        params.state.set_counted(project.clone());
        let wren = index_of("Wren");
        let noctule = index_of("Noctule");
        assert_eq!(crate::resolve_instrument::<Guitars>(&params, noctule).strings.len(), 9);
        // Back to the Wren: the built-in one in Standard, as a player finds who walks the
        // selector and comes back.
        assert_eq!(crate::resolve_instrument::<Guitars>(&params, wren).strings[5].note, 40.0);
        assert_eq!(*params.state.read().unwrap(), SavedState::new(WREN_TOML));
        // The project loaded again: the host sets what it saved, and Drop D is back.
        params.state.set_counted(project);
        assert_eq!(crate::resolve_instrument::<Guitars>(&params, wren).strings[5].note, 38.0);
    }

    #[test]
    fn a_tuning_edit_right_after_the_selector_moves_is_for_the_new_instrument() {
        // The selector is on the Noctule and the state still holds the Wren: the edit is made
        // to the Noctule's own state, which the builder thread then finds ready for it.
        let params = WingfretParams::default();
        *params.state.write().unwrap() = SavedState::new(WREN_TOML);
        let sets = params.state.sets();
        let noctule = index_of("Noctule");
        // Nine strings have no presets: the selector lists Standard alone, a preset of another
        // string count is refused, and the semitones work. The Noctule runs from E4 down to
        // C#1: its lowest string is moved, and the others stay where the file has them.
        assert_eq!(tuning_view(&params, "Noctule", NOCTULE_TOML).presets, vec!["Standard"]);
        assert!(
            tuning_edit(&params, "Noctule", NOCTULE_TOML, |s| {
                s.with_preset(NOCTULE_TOML, "Drop A")
            })
            .is_err()
        );
        assert_eq!(params.state.sets(), sets);
        let stored = wingfret_instrument::parse(NOCTULE_TOML).unwrap().def;
        let last = stored.strings.len() - 1;
        tuning_edit(&params, "Noctule", NOCTULE_TOML, |s| {
            s.with_string_offset(NOCTULE_TOML, last, -2)
        })
        .unwrap();
        assert_eq!(params.state.sets(), sets + 1);
        let def = crate::resolve_instrument::<Guitars>(&params, noctule);
        assert_eq!(def.strings[last].note, stored.strings[last].note - 2.0);
        assert_eq!(def.strings[0], stored.strings[0]);
        assert_eq!(def.strings[1..last], stored.strings[1..last]);
    }

    /// Two real drag widgets in a headless window, drawn as the row draws them and driven a
    /// frame at a time. The rule runs on the first, and what it writes is kept as the window
    /// would keep it.
    struct Driven {
        ctx: egui::Context,
        at: Option<[egui::Pos2; 2]>,
        memory: SemitoneMemory,
        stored: [i8; 2],
        changes: Vec<SemitoneChange>,
        frames: Vec<(ControlFrame, i8)>,
    }

    impl Driven {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.set_fonts(fonts());
            let mut driven = Self {
                ctx,
                at: None,
                memory: SemitoneMemory::default(),
                stored: [0; 2],
                changes: Vec::new(),
                frames: Vec::new(),
            };
            driven.run(Vec::new());
            driven
        }

        fn run(&mut self, events: Vec<egui::Event>) {
            let screen = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(600.0, 200.0));
            let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
            let (memory, stored, changes, frames, at) = (
                &mut self.memory,
                &mut self.stored,
                &mut self.changes,
                &mut self.frames,
                &mut self.at,
            );
            self.ctx
                .run_ui(input, |ui| {
                    ui.horizontal(|ui| {
                        let mut value = memory.seed(0, stored[0]);
                        let first = ui.add(
                            egui::DragValue::new(&mut value)
                                .range(-24..=24)
                                .speed(0.25)
                                .prefix("E4 ")
                                .update_while_editing(false),
                        );
                        let frame = ControlFrame::of(&first, ui);
                        let change = memory.after(0, stored[0], value, frame);
                        if let SemitoneChange::Write(_, semitones) = change {
                            stored[0] = semitones;
                        }
                        changes.push(change);
                        frames.push((frame, value));
                        // The next control goes through the same rule in the same frame, as
                        // every control of the row does: what one remembers, the next must not
                        // unset.
                        let mut other = memory.seed(1, stored[1]);
                        let second = ui.add(
                            egui::DragValue::new(&mut other)
                                .range(-24..=24)
                                .speed(0.25)
                                .prefix("B3 ")
                                .update_while_editing(false),
                        );
                        let change =
                            memory.after(1, stored[1], other, ControlFrame::of(&second, ui));
                        if let SemitoneChange::Write(_, semitones) = change {
                            stored[1] = semitones;
                        }
                        changes.push(change);
                        if at.is_none() {
                            *at = Some([first.rect.center(), second.rect.center()]);
                        }
                    });
                })
                .drop_without_applying_deltas();
        }

        fn at(&self) -> egui::Pos2 {
            self.at.expect("drawn once")[0]
        }

        fn other(&self) -> egui::Pos2 {
            self.at.expect("drawn once")[1]
        }

        fn button(&mut self, pos: egui::Pos2, pressed: bool) {
            self.run(vec![egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        fn click(&mut self, pos: egui::Pos2) {
            self.run(vec![egui::Event::PointerMoved(pos)]);
            self.button(pos, true);
            self.button(pos, false);
        }

        fn typed(&mut self, text: &str) {
            self.run(vec![egui::Event::Text(text.to_owned())]);
        }

        fn key(&mut self, key: egui::Key) {
            self.run(vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }

        fn move_to(&mut self, pos: egui::Pos2) {
            self.run(vec![egui::Event::PointerMoved(pos)]);
        }

        fn writes(&self) -> Vec<(usize, i8)> {
            self.changes
                .iter()
                .filter_map(|change| match change {
                    SemitoneChange::Write(at, value) => Some((*at, *value)),
                    _ => None,
                })
                .collect()
        }
    }

    #[test]
    fn a_drag_is_one_change_wherever_the_pointer_pauses_or_returns() {
        // Pressed, moved twice, still for two frames as a window draws between pointer
        // movements, then released. On a still frame the toolkit reports a drag and writes
        // nothing into the value it was given, so the control is drawn from where the drag has
        // got to.
        let mut d = Driven::new();
        let at = d.at();
        let still = egui::pos2(at.x - 80.0, at.y);
        d.move_to(at);
        d.button(at, true);
        d.move_to(egui::pos2(at.x - 40.0, at.y));
        d.move_to(still);
        d.run(Vec::new());
        let (frame, value) = d.frames[d.frames.len() - 1];
        assert!(frame.dragged && !frame.changed, "still, and still a drag: {frame:?}");
        assert_eq!((value, d.memory.drag), (-20, Some((0, -20))));
        d.run(Vec::new());
        d.button(still, false);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, -20)]);
        assert_eq!(
            d.memory,
            SemitoneMemory::default(),
            "nothing is remembered once the drag has ended"
        );

        // Back where it began: a change that is no change. Nothing is written and nothing is
        // kept, and the control hears the edit after it.
        let mut d = Driven::new();
        d.move_to(at);
        d.button(at, true);
        d.move_to(egui::pos2(at.x - 40.0, at.y));
        d.move_to(at);
        d.button(at, false);
        d.run(Vec::new());
        assert_eq!(d.writes(), Vec::new());
        assert_eq!(d.changes.iter().filter(|c| **c == SemitoneChange::Released).count(), 1);
        assert_eq!(d.memory, SemitoneMemory::default());
        d.click(at);
        d.typed("3");
        d.key(egui::Key::Enter);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 3)]);
    }

    #[test]
    fn typed_digits_are_one_change_when_the_edit_ends_and_escape_is_none() {
        let mut d = Driven::new();
        let (at, other) = (d.at(), d.other());
        // Digits 1 and 9, then Enter: one commit, of 19. Not one at each digit.
        d.click(at);
        d.typed("1");
        d.typed("9");
        d.key(egui::Key::Enter);
        d.run(Vec::new());
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19)]);
        // 12 is one commit as well.
        d.click(at);
        d.typed("1");
        d.typed("2");
        d.key(egui::Key::Enter);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19), (0, 12)]);
        // 7, then Escape. The toolkit ends the edit, and commits the text two frames later all
        // the same; the rule expects that commit and drops it.
        d.click(at);
        d.typed("7");
        d.key(egui::Key::Escape);
        d.run(Vec::new());
        d.run(Vec::new());
        d.run(Vec::new());
        assert!(
            d.frames.iter().any(|(frame, value)| !frame.has_focus && frame.changed && *value == 7),
            "the toolkit commits what Escape ended"
        );
        assert_eq!(d.writes(), vec![(0, 19), (0, 12)]);
        assert_eq!((d.stored, d.memory), ([12, 0], SemitoneMemory::default()));
        // The edit after it is heard.
        d.click(at);
        d.typed("5");
        d.key(egui::Key::Enter);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19), (0, 12), (0, 5)]);
        // Losing the focus to the next control commits too.
        d.click(at);
        d.typed("4");
        d.click(other);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19), (0, 12), (0, 5), (0, 4)]);
        // The other control edited and escaped. Every control sees the escape in that frame;
        // the commit the toolkit makes afterwards is the edited control's, and is dropped,
        // whichever control the row drew before it.
        d.click(other);
        d.typed("5");
        d.key(egui::Key::Escape);
        d.run(Vec::new());
        d.run(Vec::new());
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19), (0, 12), (0, 5), (0, 4)]);
        assert_eq!(d.stored, [4, 0]);
        // What is typed on it and confirmed is written for it.
        d.click(other);
        d.typed("2");
        d.key(egui::Key::Enter);
        d.run(Vec::new());
        assert_eq!(d.writes(), vec![(0, 19), (0, 12), (0, 5), (0, 4), (1, 2)]);
        assert_eq!(d.memory, SemitoneMemory::default());
    }

    #[test]
    fn an_edit_made_from_a_state_the_host_has_replaced_is_not_written() {
        let params = WingfretParams::default();
        *params.state.write().unwrap() = SavedState::new(WREN_TOML);
        let sets = params.state.sets();
        let why = tuning_edit(&params, "Wren", WREN_TOML, |state| {
            // The host loads another project while the change is being made.
            params.state.set_counted(SavedState::new(NOCTULE_TOML));
            state.with_preset(WREN_TOML, "Drop D")
        })
        .unwrap_err();
        assert_eq!(why, Refused::Replaced);
        assert_eq!(*params.state.read().unwrap(), SavedState::new(NOCTULE_TOML));
        assert_eq!(params.state.sets(), sets + 1, "the host's set alone is counted");
        assert_eq!(tuning_view(&params, "Noctule", NOCTULE_TOML).preset, "Standard");
    }

    #[test]
    fn a_refusal_is_worded_for_the_player_and_names_the_string_as_its_control_does() {
        use TuningError::*;
        let wren = SavedState::new(WREN_TOML).resolved(WREN_TOML).def;
        let too_low = Refused::Cannot(Cause::Tuning(TooLow {
            string: 5,
            ordinal: 1,
            note: 22.0,
            floor: 23.0,
        }));
        assert_eq!(
            refusal_line(&too_low, &wren),
            "Not changed: The E2 string would go below the lowest an instrument can be tuned to."
        );
        // On a Wren in Drop D the same string is the one open at D2, as its control reads.
        let drop_d = SavedState::new(WREN_TOML).with_preset(WREN_TOML, "Drop D").unwrap();
        assert_eq!(
            refusal_line(&too_low, &drop_d.resolved(WREN_TOML).def),
            "Not changed: The D2 string would go below the lowest an instrument can be tuned to."
        );
        let tension = Refused::Cannot(Cause::Tuning(Tension {
            string: 0,
            ordinal: 6,
            tension: 731.0,
            lo: 10.0,
            hi: 400.0,
        }));
        assert_eq!(
            refusal_line(&tension, &wren),
            "Not changed: The E4 string would need 731 N of tension, where a string takes 10 to 400 N."
        );
        let not_a_tuning = Refused::Cannot(Cause::NotATuning { name: "Drop A".into(), strings: 6 });
        assert_eq!(
            refusal_line(&not_a_tuning, &wren),
            "Not changed: \"Drop A\" is not a tuning for an instrument with 6 strings."
        );
        assert_eq!(
            refusal_line(&Refused::Replaced, &wren),
            "Not changed: The project changed while the tuning was being changed."
        );
        assert_eq!(
            refusal_line(&Refused::Cannot(Cause::NoString { string: 6 }), &wren),
            "Not changed: The instrument has no string 7."
        );
    }

    #[test]
    fn the_keyswitch_line_names_the_notes_the_keys_take_and_comes_only_for_those() {
        let under = |preset: &str| {
            SavedState::new(WREN_TOML)
                .with_preset(WREN_TOML, preset)
                .unwrap()
                .resolved(WREN_TOML)
                .def
        };
        let standard = under("Standard");
        let c_standard = under("C standard");
        // Base 0, the default: under anything an instrument may be tuned to.
        assert_eq!(keyswitch_line(true, true, 0, 0, &c_standard), None);
        // An older project keeps base 24. Its articulation keys run to MIDI 33, and to 37 when a
        // keyboard is strummed. A Wren in Standard opens at 40: clear of both.
        assert_eq!(keyswitch_line(true, false, 24, 0, &standard), None);
        assert_eq!(keyswitch_line(true, true, 24, 0, &standard), None);
        // C standard opens at 36: clear of the articulations, among the stroke keys if there
        // are any.
        assert_eq!(keyswitch_line(true, false, 24, 0, &c_standard), None);
        let line = keyswitch_line(true, true, 24, 0, &c_standard).unwrap();
        assert!(
            line.starts_with(
                "Keyswitches and stroke keys take MIDI 24 to 37, and this instrument sounds \
                 from 36 to 84: its notes 36 to 37 switch instead of sounding."
            ),
            "{line}"
        );
        // Drop D opens at 38, clear even of the strokes. The low string taken by hand to 33 is
        // in by its open note when only the articulation keys are taken, and by five notes when
        // a keyboard is strummed; at 34 it is clear of the articulation keys.
        assert_eq!(keyswitch_line(true, true, 24, 0, &under("Drop D")), None);
        let low = |semitones: i8| {
            SavedState::new(WREN_TOML)
                .with_string_offset(WREN_TOML, 5, semitones)
                .unwrap()
                .resolved(WREN_TOML)
                .def
        };
        assert_eq!(keyswitch_line(true, false, 24, 0, &low(-6)), None);
        let line = keyswitch_line(true, false, 24, 0, &low(-7)).unwrap();
        assert!(line.contains("from 33 to 88: its note 33 switches"), "{line}");
        let line = keyswitch_line(true, true, 24, 0, &low(-7)).unwrap();
        assert!(line.contains("from 33 to 88: its notes 33 to 37 switch"), "{line}");
        // A capo raises the open notes out of the keys, and does not raise the last fret: capo
        // 2 clears C standard of the strokes, capo 1 leaves one note in, and capo 7 with base
        // 90 is clear of a Wren that still ends at 88.
        assert_eq!(keyswitch_line(true, true, 24, 2, &c_standard), None);
        assert!(keyswitch_line(true, true, 24, 1, &c_standard).is_some());
        assert_eq!(keyswitch_line(true, true, 90, 7, &standard), None);
        // The keys off: nothing to say.
        assert_eq!(keyswitch_line(false, true, 24, 0, &c_standard), None);
    }

    #[test]
    fn the_keys_the_line_names_are_the_performer_s() {
        // The highest key the performer itself takes, by input mode and strummer setting. The
        // line's two counts come from the same rules.
        use wingfret_perform::strum::{StrumMode, StrumSettings};
        use wingfret_perform::{InputMode, Performer, PerformerSettings};
        let inst = SavedState::new(WREN_TOML).resolved(WREN_TOML).def;
        let top = |mode, strum_mode: StrumMode, keyswitches: bool, base: u8| {
            let performer = Performer::new(
                &inst,
                PerformerSettings {
                    mode,
                    keyswitches,
                    keyswitch_base: base,
                    strum: StrumSettings { mode: strum_mode, ..Default::default() },
                    ..Default::default()
                },
            );
            (0..=127u8).rev().find(|key| performer.is_keyswitch(*key))
        };
        for base in [0u8, 24, 114] {
            let strummed = base + KEYS_ABOVE_BASE as u8 - 1 + STROKE_KEYS as u8;
            let plain = base + KEYS_ABOVE_BASE as u8 - 1;
            assert_eq!(top(InputMode::Keyboard, StrumMode::Strum, true, base), Some(strummed));
            assert_eq!(top(InputMode::Keyboard, StrumMode::Pattern, true, base), Some(strummed));
            assert_eq!(top(InputMode::Keyboard, StrumMode::Off, true, base), Some(plain));
            // Stroke keys are a keyboard's: under MPE there are articulation keyswitches only.
            assert_eq!(top(InputMode::Mpe, StrumMode::Strum, true, base), Some(plain));
            // A MIDI guitar has none, and neither has the switch off.
            assert_eq!(top(InputMode::Guitar, StrumMode::Strum, true, base), None);
            assert_eq!(top(InputMode::Keyboard, StrumMode::Strum, false, base), None);
        }
        assert_eq!((KEYS_ABOVE_BASE, STROKE_KEYS), (10, 4));
    }
}
