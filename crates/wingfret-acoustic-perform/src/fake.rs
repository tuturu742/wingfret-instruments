//! Stand-ins for the bank and the transducers that record what they were asked to do.
//!
//! Each mutation is logged with the sample it takes effect on, counted from the frames
//! rendered so far. Two runs that schedule the same performance must produce equal logs,
//! whatever block sizes the host used. The audio is a simple decaying level per member, computed
//! sample by sample, so it is also independent of how the spans were cut.

use wingfret_acoustic_def::{
    AcousticDef, AcousticExcitation, AcousticTermination, AcousticVoiceBank, BodyKnock,
    BridgePortOutput, Glide, MAX_MEMBERS, Main, MicControls, OutputBuses, Transducers,
};

/// Log entries kept. Later calls set `log_overflowed` instead of allocating.
pub const LOG_CAPACITY: usize = 16384;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BankCall {
    ReferenceHz(f32),
    Retake { member: u8, fade_ms: f32 },
    Stop { member: u8, stop_frets: f32, term: AcousticTermination, glide: Glide },
    WaveSpeed { member: u8, ratio: f32, glide: Glide },
    Damping { member: u8, amount: f32 },
    PalmMute { member: u8, amount: f32, position_m: f32 },
    Harmonic { member: u8, node_frac: f32, amount: f32, hold_ms: f32 },
    Excite { member: u8, excitation: AcousticExcitation },
    Knock(BodyKnock),
}

pub struct FakeBank {
    /// `(sample the call takes effect on, call)`.
    pub log: Vec<(u64, BankCall)>,
    pub log_overflowed: bool,
    /// Frames rendered since reset.
    pub frames: u64,
    /// Number of `render_port` calls and the largest span seen.
    pub render_calls: u64,
    pub longest_span: usize,
    max_block: usize,
    scale_m: [f32; MAX_MEMBERS],
    stop_frets: [f32; MAX_MEMBERS],
    level: [f32; MAX_MEMBERS],
    damping: [f32; MAX_MEMBERS],
    members: usize,
}

impl FakeBank {
    fn record(&mut self, call: BankCall) {
        if self.log.len() < LOG_CAPACITY {
            self.log.push((self.frames, call));
        } else {
            self.log_overflowed = true;
        }
    }
}

impl AcousticVoiceBank for FakeBank {
    type Error = &'static str;

    fn prepare(def: &AcousticDef, _rate_hz: f32, max_block: usize) -> Result<Self, Self::Error> {
        if def.members.len() > MAX_MEMBERS {
            return Err("too many members");
        }
        let mut scale_m = [0.0; MAX_MEMBERS];
        for (s, m) in scale_m.iter_mut().zip(&def.members) {
            *s = m.scale_length_m as f32;
        }
        Ok(Self {
            log: Vec::with_capacity(LOG_CAPACITY),
            log_overflowed: false,
            frames: 0,
            render_calls: 0,
            longest_span: 0,
            max_block,
            scale_m,
            stop_frets: [0.0; MAX_MEMBERS],
            level: [0.0; MAX_MEMBERS],
            damping: [0.0; MAX_MEMBERS],
            members: def.members.len(),
        })
    }

    fn set_reference_hz(&mut self, a4_hz: f32) {
        self.record(BankCall::ReferenceHz(a4_hz));
    }

    fn set_stop(&mut self, member: u8, stop_frets: f32, term: AcousticTermination, glide: Glide) {
        self.stop_frets[member as usize] = stop_frets;
        self.record(BankCall::Stop { member, stop_frets, term, glide });
    }

    fn member_level(&self, member: u8) -> f32 {
        self.level[member as usize]
    }

    fn vibrating_length_m(&self, member: u8) -> f32 {
        let m = member as usize;
        self.scale_m[m] * (-self.stop_frets[m] / 12.0).exp2()
    }

    fn set_wave_speed_ratio(&mut self, member: u8, ratio: f32, glide: Glide) {
        self.record(BankCall::WaveSpeed { member, ratio, glide });
    }

    fn excite(&mut self, member: u8, e: &AcousticExcitation) {
        self.level[member as usize] += e.strength;
        self.record(BankCall::Excite { member, excitation: *e });
    }

    fn retake(&mut self, member: u8, fade_ms: f32) {
        self.level[member as usize] = 0.0;
        self.record(BankCall::Retake { member, fade_ms });
    }

    fn set_damping(&mut self, member: u8, amount: f32) {
        self.damping[member as usize] = amount.clamp(0.0, 1.0);
        self.record(BankCall::Damping { member, amount });
    }

    fn set_palm_mute(&mut self, member: u8, amount: f32, position_m: f32) {
        self.record(BankCall::PalmMute { member, amount, position_m });
    }

    fn touch_harmonic(&mut self, member: u8, node_frac: f32, amount: f32, hold_ms: f32) {
        self.record(BankCall::Harmonic { member, node_frac, amount, hold_ms });
    }

    fn body_knock(&mut self, knock: &BodyKnock) {
        self.record(BankCall::Knock(*knock));
    }

    fn render_port(&mut self, out: &mut [BridgePortOutput]) {
        assert!(!out.is_empty() && out.len() <= self.max_block, "span outside 1..=max_block");
        self.render_calls += 1;
        self.longest_span = self.longest_span.max(out.len());
        for frame in out.iter_mut() {
            let mut force = 0.0;
            for m in 0..self.members {
                force += self.level[m];
                self.level[m] *= 0.999 * (1.0 - 0.05 * self.damping[m]);
                if self.level[m] < 1e-6 {
                    self.level[m] = 0.0;
                }
            }
            *frame = BridgePortOutput { saddle_force_n: force, ..Default::default() };
        }
        self.frames += out.len() as u64;
    }

    fn is_silent(&self) -> bool {
        self.level.iter().all(|&l| l == 0.0)
    }

    fn reset(&mut self) {
        self.log.clear();
        self.log_overflowed = false;
        self.frames = 0;
        self.render_calls = 0;
        self.longest_span = 0;
        self.stop_frets = [0.0; MAX_MEMBERS];
        self.level = [0.0; MAX_MEMBERS];
        self.damping = [0.0; MAX_MEMBERS];
    }
}

pub struct FakeTransducers {
    /// `(first sample processed with these controls, controls)`, logged on change only.
    pub control_log: Vec<(u64, MicControls)>,
    pub knock_log: Vec<(u64, BodyKnock)>,
    pub frames: u64,
    last: Option<MicControls>,
}

impl Transducers for FakeTransducers {
    type Error = &'static str;

    fn prepare(_def: &AcousticDef, _rate_hz: f32, _max_block: usize) -> Result<Self, Self::Error> {
        Ok(Self {
            control_log: Vec::with_capacity(LOG_CAPACITY),
            knock_log: Vec::with_capacity(LOG_CAPACITY),
            frames: 0,
            last: None,
        })
    }

    /// Main carries the force scaled by `piezo_mix`, the mic stem half the force and the piezo
    /// stem the force itself: enough to tell the buses apart in a test.
    fn process(&mut self, port: &[BridgePortOutput], controls: &MicControls, out: OutputBuses<'_>) {
        if self.last != Some(*controls) && self.control_log.len() < LOG_CAPACITY {
            self.control_log.push((self.frames, *controls));
        }
        self.last = Some(*controls);
        let OutputBuses { main, mic, piezo } = out;
        match main {
            Main::Mono(m) => {
                for (o, p) in m.iter_mut().zip(port) {
                    *o = p.saddle_force_n * controls.piezo_mix;
                }
            }
            Main::Stereo(l, r) => {
                for ((l, r), p) in l.iter_mut().zip(r.iter_mut()).zip(port) {
                    *l = p.saddle_force_n * controls.piezo_mix;
                    *r = *l;
                }
            }
        }
        if let Some((l, r)) = mic {
            for ((l, r), p) in l.iter_mut().zip(r.iter_mut()).zip(port) {
                *l = p.saddle_force_n * 0.5;
                *r = *l;
            }
        }
        if let Some(z) = piezo {
            for (o, p) in z.iter_mut().zip(port) {
                *o = p.saddle_force_n;
            }
        }
        self.frames += port.len() as u64;
    }

    fn knock_noise(&mut self, knock: &BodyKnock) {
        if self.knock_log.len() < LOG_CAPACITY {
            self.knock_log.push((self.frames, *knock));
        }
    }

    fn is_silent(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        self.control_log.clear();
        self.knock_log.clear();
        self.frames = 0;
        self.last = None;
    }
}
