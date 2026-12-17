// GB Loop Sampler v2.2.2
// A sampler rebuilt strictly on the decoded GarageBand 2.1.1 (iOS 9 era)
// EasySampler specification:
//  - Edit views: TRIM (region only) / LOOP (loop range, separate screen) /
//    TUNE / SHAPE.
//  - EasySamplerInfo equivalent: region (start/end frames), loop on/off,
//    loop start/end frames, coarse/fine tune (fine is cents, applied
//    as set with no carry into coarse), root key fixed at 60 (C3).
//  - Loop crossfade: raised-cosine, capped at 45% of the loop length,
//    length user-adjustable (0..50 ms, default 5 ms) since v2.0.2 at
//    request. The join straddles the loop START, as decoded
//    from the original (v2.1.7; before that the blend sat before the
//    loop end while the wrap landed on the loop start, clicking once
//    per cycle on short synth loops). v1.4.1 hardening retained
//    (modulo wrap, non-finite reset, pitch clamp).
//  - File drag & drop: on Windows the plugin registers its own OLE
//    IDropTarget (see win_drop.rs), because the egui-baseview layer
//    never forwards the OS drop events baseview produces.
//  - Voices are polyphonic (up to 32) and are gated by note-off: a
//    note-off moves only the matching channel+note voice into the ADSR
//    release stage. Loop wrapping and crossfade continue through the
//    release (v2.1.2 fix), so the tail stays the loop sound fading out
//    and never plays the TRIM range forward. Retriggering
//    the same channel+note cuts only that note's previous voice with a
//    ~5 ms fade; other notes are never cut by a new note-on.
//  - SHAPE: amp + filter ADSR envelopes (normalized 0..1 values, defaults
//    measured from the binary: A 0.0, D 47/127, S 1.0, R 52/127 — except
//    Release, whose default was set to 0 in v2.1.3; see the note at
//    ADSR_DEFAULT_RELEASE).
//    Envelope playback uses the conversion law measured in the decode
//    (v2.0.4): seconds = 10 * x^4 for A/D/R, sustain level = x^2.
//  - Output Volume: -24..+24 dB, default 0 dB (param ID 3 in the original).
//  - Audio loading (v2.1.0): Symphonia decodes wav/mp3/flac/aif/aiff/
//    ogg/m4a; everything downstream of load_sample is unchanged.
// No added features: no portamento/glide control, no pan, no region fade
// graph, no reverse, no formant, no effects of any kind.
// The nih_export_vst3! macro expansion (nih-plug / vst3_com) trips
// this future-incompatibility lint; it is library code, not ours.
#![allow(semicolon_in_expressions_from_non_local_macros)]
use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, egui, EguiState};
use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, RwLock};

mod audio_file;
use audio_file::SampleData;

const MAX_VOICES: usize = 32;
/// Default loop crossfade length in milliseconds (the v1.5.0 fixed
/// value). Since v2.0.2 the length is a user parameter; this is only
/// its default.
const LOOP_XFADE_DEFAULT_MS: f32 = 5.0;
/// Length of the fade used when the same channel+note is retriggered
/// and its previous voice is replaced: about 5 ms — long enough to be
/// click-free, short enough that the previous sound is simply gone.
const CUT_FADE_SECONDS: f64 = 0.005;

#[derive(Params)]
pub struct SamplerParams {
    #[persist = "editor-state"]
    pub editor_state: Arc<EguiState>,

    #[persist = "sample-path"]
    pub sample_path: Arc<Mutex<String>>,

    /// Output Volume (original param ID 3): -24..+24 dB, default 0 dB.
    #[id = "volume"]
    pub volume: FloatParam,

    /// Coarse Tune (semitones) and Fine Tune (cents). Both sliders are
    /// integers in -64..=+63, exactly like the original MAUIPanSlider range.
    #[id = "coarse_tune"]
    pub coarse_tune: IntParam,
    #[id = "fine_tune"]
    pub fine_tune: IntParam,

    #[id = "region_start"]
    pub region_start: FloatParam,
    #[id = "region_end"]
    pub region_end: FloatParam,

    #[id = "loop_enabled"]
    pub loop_enabled: BoolParam,
    #[id = "loop_start"]
    pub loop_start: FloatParam,
    #[id = "loop_end"]
    pub loop_end: FloatParam,

    /// Loop crossfade length in milliseconds (v2.0.2, by
    /// request): 0..50 ms, default 5 ms (the former fixed value). The
    /// engine still caps it at 45% of the loop length; 0 ms is a hard
    /// loop with no crossfade. Edited in the LOOP view.
    #[id = "loop_xfade"]
    pub loop_xfade: FloatParam,

    /// Region Fade In / Fade Out in milliseconds (v2.1.3, added by
    /// explicit request): the 2.1.1 EasySampler has no fade
    /// controls — EasySamplerInfo carries no fade field and no screen
    /// exposes one (the EXS zone underneath has a "fade" field, but
    /// the GarageBand app never sets it from its UI) — so these are a
    /// deliberate, requested addition, not a 2.1.1 behaviour. New param
    /// IDs ("region_fade_in/out") are used so v1.x projects' unrelated
    /// fade-graph values can never be recalled into them. 0 ms = no
    /// fade (the default, so existing sound is unchanged). Edited in
    /// the TRIM view, the screen that owns the region.
    #[id = "region_fade_in"]
    pub fade_in: FloatParam,
    #[id = "region_fade_out"]
    pub fade_out: FloatParam,

    /// Amp envelope (Env2 in the original), normalized 0..1.
    #[id = "amp_attack"]
    pub amp_attack: FloatParam,
    #[id = "amp_decay"]
    pub amp_decay: FloatParam,
    #[id = "amp_sustain"]
    pub amp_sustain: FloatParam,
    #[id = "amp_release"]
    pub amp_release: FloatParam,

    /// Filter envelope (Env1 in the original), normalized 0..1.
    #[id = "filter_attack"]
    pub filter_attack: FloatParam,
    #[id = "filter_decay"]
    pub filter_decay: FloatParam,
    #[id = "filter_sustain"]
    pub filter_sustain: FloatParam,
    #[id = "filter_release"]
    pub filter_release: FloatParam,
}

/// Measured defaults from the 2.1.1 binary (setDefaultAmpVolumeCurve /
/// setDefaultFilterCurve): A = 0, D = 47/127, S = 1.0, R = 52/127.
/// Release exception (v2.1.3, by request): the DEFAULT is now
/// 0, not the measured 52/127 — with the measured default the release
/// tail (281 ms at full sustain) lingered after key release and was
/// heard as an echo/reverb-like smear. Decay keeps the measured value.
/// This changes only the default for new instances; projects a DAW has
/// already saved keep their stored Release value.
pub const ADSR_DEFAULT_DECAY: f32 = 47.0 / 127.0;
pub const ADSR_DEFAULT_RELEASE: f32 = 0.0;

fn env_param(name: &'static str, default: f32) -> FloatParam {
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_smoother(SmoothingStyle::Linear(5.0))
}

impl Default for SamplerParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(1020, 660),
            sample_path: Arc::new(Mutex::new(String::new())),
            volume: FloatParam::new(
                "Output Volume",
                0.0,
                FloatRange::Linear { min: -24.0, max: 24.0 },
            )
            .with_smoother(SmoothingStyle::Linear(5.0))
            .with_unit(" dB")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            coarse_tune: IntParam::new(
                "Coarse Tune",
                0,
                IntRange::Linear { min: -64, max: 63 },
            )
            .with_unit(" st"),
            fine_tune: IntParam::new(
                "Fine Tune",
                0,
                IntRange::Linear { min: -64, max: 63 },
            )
            .with_unit(" cents"),
            region_start: FloatParam::new(
                "Region Start",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            region_end: FloatParam::new(
                "Region End",
                1.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            loop_enabled: BoolParam::new("Loop", false),
            loop_start: FloatParam::new(
                "Loop Start",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            loop_end: FloatParam::new(
                "Loop End",
                1.0,
                FloatRange::Linear { min: 0.0, max: 1.0 },
            ),
            loop_xfade: FloatParam::new(
                "Loop Crossfade",
                LOOP_XFADE_DEFAULT_MS,
                FloatRange::Linear { min: 0.0, max: 50.0 },
            )
            .with_smoother(SmoothingStyle::Linear(5.0))
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(1)),
            fade_in: FloatParam::new(
                "Fade In",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1000.0 },
            )
            .with_smoother(SmoothingStyle::Linear(5.0))
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(0)),
            fade_out: FloatParam::new(
                "Fade Out",
                0.0,
                FloatRange::Linear { min: 0.0, max: 1000.0 },
            )
            .with_smoother(SmoothingStyle::Linear(5.0))
            .with_unit(" ms")
            .with_value_to_string(formatters::v2s_f32_rounded(0)),
            amp_attack: env_param("Amp Attack", 0.0),
            amp_decay: env_param("Amp Decay", ADSR_DEFAULT_DECAY),
            amp_sustain: env_param("Amp Sustain", 1.0),
            amp_release: env_param("Amp Release", ADSR_DEFAULT_RELEASE),
            filter_attack: env_param("Filter Attack", 0.0),
            filter_decay: env_param("Filter Decay", ADSR_DEFAULT_DECAY),
            filter_sustain: env_param("Filter Sustain", 1.0),
            filter_release: env_param("Filter Release", ADSR_DEFAULT_RELEASE),
        }
    }
}

/// Normalized envelope value -> seconds, using the conversion law
/// measured from the 2.1.1 binary (Part 5 of the full decode): the
/// original converts the raw integer value v (0..127) as
/// ms = trunc((v/127)^4 * 10000). With the normalized value x = v/127
/// that is seconds = 10 * x^4, full scale exactly 10 s. x = 0 gives a
/// zero-length (instant) segment, exactly as in the original (the
/// default Attack 0 sounds as 0 ms); EnvState::next completes
/// zero-length stages immediately.
pub fn env_seconds(v: f32) -> f64 {
    let v = v.clamp(0.0, 1.0) as f64;
    10.0 * v * v * v * v
}

/// Effective sustain level for a normalized sustain value, using the
/// law measured in the same decode: the original applies a square law
/// (Env1 level = (v/127)^2 as a float; Env2 percent =
/// trunc((v/127)^2 * 100)) — in normalized form, level = x^2. The
/// stored parameter itself stays the graph value; only the level the
/// envelope runs at is squared.
pub fn env_sustain(v: f32) -> f64 {
    let v = v.clamp(0.0, 1.0) as f64;
    v * v
}

#[derive(Clone, Copy, PartialEq)]
enum EnvStage {
    Attack,
    Decay,
    Sustain,
    Release,
    Done,
}

/// The 67-entry curve table decoded in Part 6 of the 2.1.1 analysis
/// (plus the 0.0 sentinel at index 67): a -1 dB-per-step amplitude
/// table, table[k] = 10^(-k/20), filled by the original's initializer
/// (0x1008d1114) in float32 steps. Values from
/// ~/workspace/ipa_work5/part6_findings.json.
const CURVE_TABLE: [f64; 68] = [
    1.0, 0.8912509083747864, 0.7943282127380371, 0.7079457640647888,
    0.6309573650360107, 0.5623413324356079, 0.5011872053146362, 0.4466835856437683,
    0.3981071710586548, 0.3548133671283722, 0.3162277638912201, 0.2818382978439331,
    0.25118863582611084, 0.2238720953464508, 0.19952623546123505, 0.17782793939113617,
    0.15848931670188904, 0.1412537395954132, 0.1258925348520279, 0.11220184713602066,
    0.10000000149011612, 0.08912508189678192, 0.07943282276391983, 0.07079458236694336,
    0.06309572607278824, 0.05623413249850273, 0.050118714570999146, 0.04466835781931877,
    0.03981072083115578, 0.03548133373260498, 0.03162277489900589, 0.028183825314044952,
    0.025118863210082054, 0.02238721214234829, 0.019952621310949326, 0.017782794311642647,
    0.015848929062485695, 0.01412537507712841, 0.012589254416525364, 0.011220183223485947,
    0.009999999776482582, 0.008912510238587856, 0.007943280041217804, 0.007079456467181444,
    0.006309572607278824, 0.005623413249850273, 0.0050118728540837765, 0.004466834478080273,
    0.003981071058660746, 0.0035481334198266268, 0.003162277629598975, 0.002818383276462555,
    0.002511885715648532, 0.002238720655441284, 0.0019952619913965464, 0.0017782794311642647,
    0.001584893325343728, 0.001412537065334618, 0.0012589251855388284, 0.0011220183223485947,
    0.0010000000474974513, 0.0008912510238587856, 0.0007943279924802482, 0.0007079456117935479,
    0.0006309572490863502, 0.000562341301701963, 0.0005011872854083776, 0.0,
];

/// Curve-table lookup with the evaluator's linear interpolation
/// between adjacent entries; x is a fractional table index.
fn curve_table_at(x: f64) -> f64 {
    if x <= 0.0 {
        return CURVE_TABLE[0];
    }
    if x >= 67.0 {
        return 0.0;
    }
    let i = x.floor() as usize;
    let f = x - i as f64;
    CURVE_TABLE[i] * (1.0 - f) + CURVE_TABLE[i + 1] * f
}

/// First table index i with CURVE_TABLE[i] <= level (the setup's
/// sustain scan). Always terminates: CURVE_TABLE[67] = 0.
fn curve_table_scan(level: f64) -> usize {
    let mut i = 0usize;
    while i < 67 && CURVE_TABLE[i] > level {
        i += 1;
    }
    i
}

/// The rational curve family decoded in Parts 2 and 6, rising form
/// (0 at t=0, exactly 1 at t=len). c is the Attack Curve parameter;
/// c = 0 reduces to linear.
fn rational_rise(t: f64, len: f64, c: f64) -> f64 {
    if c > 0.0 {
        10.0 * t / (len * (c + 10.0) - c * t)
    } else if c < 0.0 {
        (10.0 - c) * t / (10.0 * len - c * t)
    } else {
        t / len
    }
}

/// The same family in falling form (1 at remaining=len, 0 at
/// remaining=0), as the decay evaluator applies it to the remaining
/// length (selector >= 2).
fn rational_fall(remaining: f64, len: f64, c: f64) -> f64 {
    if c > 0.0 {
        10.0 * remaining / (len * (c + 10.0) - c * remaining)
    } else if c < 0.0 {
        (10.0 - c) * remaining / (10.0 * len - c * remaining)
    } else {
        remaining / len
    }
}

/// One ADSR envelope's runtime state (used for both amp and filter),
/// following the evaluator wiring decoded in Part 6 of the 2.1.1
/// analysis (evaluator 0x1008d1370, setup 0x1008d11d0):
///
/// - Attack always uses the rational family, driven by the Attack
///   Curve parameter c. The app never exposes that parameter and
///   its default is 0, so c is 0 here and attacks are linear,
///   exactly as in the app; the formula itself is in place.
/// - The decay/release curve kind is chosen by `selector`: the
///   filter envelope receives 0 (linear) in every original setup
///   call; the amp envelope receives the note's MIDI channel --
///   0 = linear, 1 = curve table, >= 2 = rational decay and table
///   release. (That the value is the channel is the one inferred
///   link in Part 6; its path into the setup is measured.)
/// - Setup transforms, as measured: selector 0 stretches decay and
///   release lengths by 1.1x; selector 1 snaps the sustain level
///   to the curve table and rescales the decay so its table index
///   lands exactly on the sustain's index, and scales the release
///   length by 66/20; outside table mode a sustain level >= 1.0
///   collapses the decay to zero length.
/// - Release entry latches the current level; table releases
///   reverse-map that level through the table, so the release
///   starts exactly at the entry level and follows the table down.
///
/// Segment lengths follow the current parameter values, as this
/// plugin has always behaved; the original fixes them at note-on.
/// The release length and entry point are latched at release
/// entry, as in the original.
#[derive(Clone, Copy)]
struct EnvState {
    stage: EnvStage,
    level: f64,
    selector: u8,
    /// Seconds elapsed within the current segment.
    pos: f64,
    /// Release state latched at release entry (the original's
    /// +0x50 length and +0x48 reverse-mapped position).
    rel_latched: bool,
    rel_len: f64,
    rel_from: f64,
    rel_pos0: f64,
}

impl EnvState {
    fn new(selector: u8) -> Self {
        Self {
            stage: EnvStage::Attack,
            level: 0.0,
            selector,
            pos: 0.0,
            rel_latched: false,
            rel_len: 0.0,
            rel_from: 0.0,
            rel_pos0: 0.0,
        }
    }

    fn release(&mut self) {
        if self.stage != EnvStage::Done && self.stage != EnvStage::Release {
            self.stage = EnvStage::Release;
            self.rel_latched = false;
        }
    }

    /// Decay segment length and effective curve length E, per the
    /// setup transforms. `i` is the sustain level's table index.
    fn decay_lengths(&self, d: f64, s: f64, i: usize) -> (f64, f64) {
        match self.selector {
            1 => {
                if d <= 0.0 || i == 0 {
                    (0.0, 1.0)
                } else if i < 20 {
                    (d, 66.0 * d / i as f64)
                } else {
                    (i as f64 * d / 20.0, 66.0 * d / 20.0)
                }
            }
            0 => {
                if s >= 1.0 {
                    (0.0, 1.0)
                } else {
                    (1.1 * d, 1.1 * d)
                }
            }
            _ => {
                if s >= 1.0 {
                    (0.0, 1.0)
                } else {
                    (d, d)
                }
            }
        }
    }

    /// The level the sustain segment holds: snapped to the table
    /// in table mode, the plain (squared-law) level otherwise.
    fn sustain_level(&self, s: f64, i: usize) -> f64 {
        if self.selector == 1 {
            CURVE_TABLE[i]
        } else {
            s
        }
    }

    /// Advance one sample. a/d/r are stage lengths in seconds, s
    /// the sustain level, sr the host sample rate.
    fn next(&mut self, a: f64, d: f64, s: f64, r: f64, sr: f64) -> f64 {
        let dt = 1.0 / sr;
        match self.stage {
            EnvStage::Attack => {
                if a <= 0.0 {
                    self.level = 1.0;
                    self.stage = EnvStage::Decay;
                    self.pos = 0.0;
                } else {
                    self.pos += dt;
                    if self.pos >= a {
                        self.level = 1.0;
                        self.stage = EnvStage::Decay;
                        self.pos = 0.0;
                    } else {
                        self.level = rational_rise(self.pos, a, 0.0);
                    }
                }
            }
            EnvStage::Decay => {
                let i = curve_table_scan(s);
                let (seg_len, e) = self.decay_lengths(d, s, i);
                if seg_len <= 0.0 {
                    self.level = self.sustain_level(s, i);
                    self.stage = EnvStage::Sustain;
                    self.pos = 0.0;
                } else {
                    self.pos += dt;
                    if self.pos >= seg_len {
                        self.level = self.sustain_level(s, i);
                        self.stage = EnvStage::Sustain;
                        self.pos = 0.0;
                    } else {
                        self.level = match self.selector {
                            1 => curve_table_at(66.0 * self.pos / e),
                            0 => s + (1.0 - s) * (e - self.pos) / e,
                            _ => s + (1.0 - s) * rational_fall(e - self.pos, e, 0.0),
                        };
                    }
                }
            }
            EnvStage::Sustain => {
                let i = curve_table_scan(s);
                self.level = self.sustain_level(s, i);
            }
            EnvStage::Release => {
                if !self.rel_latched {
                    self.rel_latched = true;
                    self.rel_from = self.level;
                    self.rel_len = if self.selector == 1 {
                        r * 66.0 / 20.0
                    } else {
                        r * 1.1
                    };
                    self.rel_pos0 = if self.selector >= 1 {
                        let entry = self.level;
                        if entry >= 1.0 {
                            0.0
                        } else if entry <= 0.0 {
                            self.rel_len = 0.0;
                            0.0
                        } else {
                            let i = curve_table_scan(entry);
                            let frac = (CURVE_TABLE[i - 1] - entry)
                                / (CURVE_TABLE[i - 1] - CURVE_TABLE[i]);
                            self.rel_len * ((i - 1) as f64 + frac) / 66.0
                        }
                    } else {
                        0.0
                    };
                    self.pos = 0.0;
                }
                if self.rel_len <= 0.0 {
                    self.level = 0.0;
                    self.stage = EnvStage::Done;
                } else {
                    self.pos += dt;
                    if self.pos >= self.rel_len {
                        self.level = 0.0;
                        self.stage = EnvStage::Done;
                    } else if self.selector == 0 {
                        self.level = self.rel_from * (1.0 - self.pos / self.rel_len);
                    } else {
                        let idx = 66.0 * (self.rel_pos0 + self.pos) / self.rel_len;
                        self.level = curve_table_at(idx);
                    }
                }
            }
            EnvStage::Done => {
                self.level = 0.0;
            }
        }
        self.level
    }
}

struct Voice {
    channel: u8,
    note: u8,
    // No velocity field: decoding (2026-12-12) showed the original's
    // EasySampler default has no sampler group, so the velocity gain
    // range is 0 dB and velocity does not affect volume at all.
    pos: f64,
    note_factor: f64,
    held: bool,
    amp_env: EnvState,
    filter_env: EnvState,
    preview: bool,
    /// Seconds of same-note retrigger fade remaining; 0.0 = not being
    /// cut. Set only when the same channel+note is retriggered; the
    /// voice's gain is multiplied by cut_left / CUT_FADE_SECONDS and
    /// the voice ends at zero.
    cut_left: f64,
    /// Seconds since this voice started (host time). Drives the region
    /// Fade In (v2.1.3): a time-based ramp, so loop wraps returning to
    /// the region start never re-trigger the fade.
    age: f64,
    /// Envelope segment lengths (seconds) and sustain level, latched
    /// at note-on: [attack, decay, sustain, release]. The original
    /// fixes these when the note starts (its setup converts the
    /// parameter values once); up to v2.1.6 this plugin followed the
    /// live parameters instead, so dragging ADSR mid-note reshaped
    /// sounding notes -- and in table-curve mode (channel 2) dragging
    /// Sustain could move the snap target mid-decay and click.
    amp_adsr: [f64; 4],
    filter_adsr: [f64; 4],
    /// The note was released while the sustain pedal (CC64) was down
    /// on this channel, so the voice keeps sounding until the pedal
    /// lifts.
    pedal_held: bool,
    /// The loop position has wrapped at least once. The original
    /// applies the loop crossfade blend only after the first wrap
    /// (voice+0x174, cleared at note-on, set at the wrap, blend
    /// gated on it); on the first pass the plain material plays, so
    /// the onset is the region start itself, not the post-loop-end
    /// material the blend would start from.
    wrapped: bool,
    /// Vibrato LFO phase (cycles). The original routes CC1 (mod
    /// wheel) to LFO1 pitch vibrato depth: amount_eff =
    /// trunc(CC1 * 43 / 127) cents peak, triangle LFO at 4.8 Hz
    /// with 10 s quadratic depth decay (decoded 2026-12-12/13).
    lfo_phase: f64,
}

impl Voice {
    fn new(
        channel: u8,
        note: u8,
        start_pos: f64,
        preview: bool,
        amp_adsr: [f64; 4],
        filter_adsr: [f64; 4],
    ) -> Self {
        Self {
            channel,
            note,
            pos: start_pos,
            note_factor: 2f64.powf((note as f64 - 60.0) / 12.0),
            held: true,
            // Part 6 wiring: the amp envelope's curve selector is the
            // note's channel (verified 2026-12-10: Process masks the
            // event status byte with 0xf0 for the message type, so
            // the low nibble it passes on is the MIDI channel); the
            // filter envelope always gets 0.
            amp_env: EnvState::new(channel & 0x0F),
            filter_env: EnvState::new(0),
            preview,
            cut_left: 0.0,
            age: 0.0,
            amp_adsr,
            filter_adsr,
            pedal_held: false,
            lfo_phase: 0.0,
            wrapped: false,
        }
    }

    /// Begin the ~5 ms cutoff fade (this same note was retriggered).
    /// The key is no longer shown as held for this old voice. A voice
    /// already being cut keeps its remaining fade instead of restarting
    /// it.
    fn start_cut(&mut self) {
        if self.cut_left <= 0.0 {
            self.cut_left = CUT_FADE_SECONDS;
        }
        self.held = false;
    }
}

pub struct GbLoopSampler {
    params: Arc<SamplerParams>,
    sample: Arc<RwLock<Option<Arc<SampleData>>>>,
    voices: Vec<Voice>,
    preview_queue: Arc<Mutex<Vec<(u8, f32, bool)>>>,
    /// Notes currently held (DAW or on-screen keyboard), shared with the
    /// editor so pressed keys light up identically for every input method.
    active_notes: Arc<Vec<AtomicBool>>,
    /// Playback position of the newest sounding voice, as a file ratio
    /// (0..1) in f32 bits; -1.0 = nothing sounding. Written once per
    /// process block and read by the editor to draw the playhead line
    /// on the TRIM / LOOP waveforms (added by request).
    playhead: Arc<AtomicU32>,
    browser_state: Arc<Mutex<crate::editor_ui::BrowserState>>,
    view_state: Arc<Mutex<u8>>,
    octave_state: Arc<Mutex<i32>>,
    /// OLE drag & drop state shared with the editor (Windows; a no-op
    /// shell of the same shape on other platforms).
    drop_state: Arc<crate::win_drop::WinDropState>,
    sample_rate: f32,
    /// Pitch bend per MIDI channel, in semitones: the target set by
    /// the latest bend event and the smoothed value actually applied
    /// (a few ms of smoothing so coarse bend steps do not zipper).
    /// The original's Process handles 0xe0 bend events (verified
    /// 2026-12-10); its exact default range runs through modulation
    /// routing that was not traced, so the standard +-2 semitones is
    /// used.
    bend_target: [f64; 16],
    bend_current: [f64; 16],
    /// Sustain pedal (CC64) state: one global state, as in the
    /// original (decoded 2026-12-12: down when CC64 >= 1, up only
    /// at 0; not per channel).
    pedal_down: bool,
    /// Mod wheel (CC1) value per MIDI channel, 0..127: vibrato depth.
    mod_wheel: [f64; 16],
    /// Editor open state at the previous process block. NIH-plug's
    /// egui editor has no close hook, so process() watches
    /// EguiState::is_open() and releases preview voices when the
    /// editor closes while a key is held.
    editor_was_open: bool,
}

/// Record any panic (with location) to a log file in the user's home
/// folder, so a crash inside the DAW leaves evidence we can diagnose from.
fn install_panic_log() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        std::panic::set_hook(Box::new(|info| {
            let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
            let path = std::path::Path::new(&home).join("GB_Loop_Sampler_panic.log");
            let when = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "?".into());
            let msg = if let Some(s) = info.payload().downcast_ref::<&str>() {
                s.to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic".into()
            };
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                let _ = writeln!(f, "[{}] panic at {}: {}", when, loc, msg);
            }
        }));
    });
}

impl Default for GbLoopSampler {
    fn default() -> Self {
        install_panic_log();
        Self {
            params: Arc::new(SamplerParams::default()),
            sample: Arc::new(RwLock::new(None)),
            voices: Vec::new(),
            preview_queue: Arc::new(Mutex::new(Vec::new())),
            active_notes: Arc::new((0..128).map(|_| AtomicBool::new(false)).collect()),
            playhead: Arc::new(AtomicU32::new((-1.0f32).to_bits())),
            browser_state: Arc::new(Mutex::new(crate::editor_ui::BrowserState::default())),
            view_state: Arc::new(Mutex::new(0)),
            octave_state: Arc::new(Mutex::new(0)),
            drop_state: crate::win_drop::WinDropState::new(),
            sample_rate: 44100.0,
            bend_target: [0.0; 16],
            bend_current: [0.0; 16],
            pedal_down: false,
            mod_wheel: [0.0; 16],
            editor_was_open: false,
        }
    }
}

fn interp(frames: &[[f32; 2]], pos: f64) -> [f32; 2] {
    if frames.is_empty() {
        return [0.0, 0.0];
    }
    let len = frames.len() as f64;
    let mut p = if pos.is_finite() { pos } else { 0.0 };
    if p < 0.0 {
        p = 0.0;
    }
    if p > len - 1.001 {
        p = len - 1.001;
    }
    let i = p.floor() as usize;
    let f = (p - i as f64) as f32;
    // Interpolation: the formula decoded from GarageBand 2.1.1
    // (analysis Part 2) — 3-point quadratic Lagrange on nodes
    // {-1, 0, +1} around the floor sample:
    //   out = a0*(u^2-u)/2 + a1*(1-u^2) + a2*(u^2+u)/2
    // This replaced the Catmull-Rom cubic used up to v2.1.4, at
    // the project direction, so playback matches the original. The
    // original holds positions in 16.16 fixed point; that granularity
    // (1/65536 of a sample) is inaudible, so positions stay f64 here
    // and only the curve is the original's.
    let a0 = frames[i.saturating_sub(1)];
    let a1 = frames[i];
    let a2 = frames[(i + 1).min(frames.len() - 1)];
    let u = f;
    let w0 = (u * u - u) * 0.5;
    let w1 = 1.0 - u * u;
    let w2 = (u * u + u) * 0.5;
    let mut out = [0.0f32; 2];
    for ch in 0..2 {
        out[ch] = a0[ch] * w0 + a1[ch] * w1 + a2[ch] * w2;
    }
    out
}

fn raised_cosine(t: f64) -> f64 {
    if t <= 0.0 {
        0.0
    } else if t >= 1.0 {
        1.0
    } else {
        0.5 - 0.5 * (PI * t).cos()
    }
}

impl GbLoopSampler {
    /// Region/loop in frames, with the original engine's clamping:
    /// endFrame and loopEndFrame are clamped to the file length,
    /// startFrame <= endFrame, loopStartFrame <= loopEndFrame.
    fn region_frames(&self, s: &SampleData) -> (f64, f64, f64, f64) {
        let len = s.frames.len() as f64;
        // A non-finite parameter value (host automation glitch) must
        // not poison positions with NaN; fall back to the defaults.
        let frac = |v: f32, default: f64| -> f64 {
            if v.is_finite() {
                (v as f64 * len).clamp(0.0, len)
            } else {
                default * len
            }
        };
        let mut rs = frac(self.params.region_start.value(), 0.0);
        let re = frac(self.params.region_end.value(), 1.0);
        if rs > re {
            rs = re;
        }
        let mut ls = frac(self.params.loop_start.value(), 0.0);
        let le = frac(self.params.loop_end.value(), 1.0);
        if ls > le {
            ls = le;
        }
        (rs, re, ls, le)
    }

    fn note_on(&mut self, channel: u8, note: u8, velocity: f32, preview: bool) {
        let sample = match self.sample.read().unwrap_or_else(|e| e.into_inner()).clone() {
            Some(s) => s,
            None => return,
        };
        let (rs, _, _, _) = self.region_frames(&sample);
        // Polyphony: a new note must not cut other notes. Only a
        // retrigger of the exact same channel+note replaces that note's
        // previous voice, using the short cut fade to avoid a click.
        for v in self.voices.iter_mut() {
            if v.channel == channel && v.note == note && v.preview == preview {
                v.start_cut();
            }
        }
        if self.voices.len() >= MAX_VOICES {
            // Prefer retiring an already-released/cut voice; otherwise
            // retire the oldest voice. Held chord voices are not cut by
            // an unrelated note-on below this hard polyphony limit.
            let idx = self
                .voices
                .iter()
                .position(|v| !v.held || v.cut_left > 0.0)
                .unwrap_or(0);
            self.voices.remove(idx);
        }
        // Latch the envelope settings for this voice, as the original
        // does at note-on (see Voice::amp_adsr). Conversion law
        // measured from the 2.1.1 binary: seconds = 10 * x^4 for
        // A/D/R, sustain level = x^2.
        // Att. via Vel (decoded 2026-12-12): AttVel stays 0 in the
        // original, so attack time scales by (vel + 1) / 128 --
        // weaker notes attack faster. Velocity still does not
        // affect volume.
        let vel127 = if velocity.is_finite() {
            (velocity.clamp(0.0, 1.0) as f64 * 127.0).round()
        } else {
            127.0
        };
        let attack_scale = (vel127 + 1.0) / 128.0;
        let amp_adsr = [
            env_seconds(self.params.amp_attack.value()) * attack_scale,
            env_seconds(self.params.amp_decay.value()),
            env_sustain(self.params.amp_sustain.value()),
            env_seconds(self.params.amp_release.value()),
        ];
        let filter_adsr = [
            env_seconds(self.params.filter_attack.value()) * attack_scale,
            env_seconds(self.params.filter_decay.value()),
            env_sustain(self.params.filter_sustain.value()),
            env_seconds(self.params.filter_release.value()),
        ];
        self.voices.push(Voice::new(
            channel,
            note,
            rs,
            preview,
            amp_adsr,
            filter_adsr,
        ));
    }

    fn note_off(&mut self, channel: u8, note: u8, preview: bool) {
        let pedal = self.pedal_down;
        for v in self.voices.iter_mut() {
            // Preview and DAW voices are separate sources: a preview
            // note-off (channel 0) must not release a DAW voice that
            // happens to share channel+note, and vice versa.
            if v.channel == channel && v.note == note && v.held && v.preview == preview {
                if pedal && !v.preview {
                    // Sustain pedal is down: keep sounding until it
                    // lifts (see pedal_lift). Editor preview notes
                    // always release immediately.
                    v.pedal_held = true;
                } else {
                    v.held = false;
                    v.pedal_held = false;
                    v.amp_env.release();
                    v.filter_env.release();
                }
            }
        }
    }

    /// The sustain pedal lifted on a channel: every voice that was
    /// released under the pedal now enters its release stage.
    fn pedal_lift(&mut self) {
        for v in self.voices.iter_mut() {
            if v.pedal_held {
                v.pedal_held = false;
                v.held = false;
                v.amp_env.release();
                v.filter_env.release();
            }
        }
    }
}

impl Plugin for GbLoopSampler {
    const NAME: &'static str = "GB Loop Sampler";
    const VENDOR: &'static str = "";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");
    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: NonZeroU32::new(0),
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];
    // MidiCCs (not Basic) so pitch bend and CC64 reach process();
    // the VST3 wrapper exposes hidden binding parameters for them.
    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = true;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        let egui_state = params.editor_state.clone();
        let sample = self.sample.clone();
        let sample_path = self.params.sample_path.clone();
        let preview_queue = self.preview_queue.clone();
        let active_notes = self.active_notes.clone();
        let browser_state = self.browser_state.clone();
        let view_state = self.view_state.clone();
        let octave_state = self.octave_state.clone();
        let drop_state = self.drop_state.clone();
        let playhead = self.playhead.clone();
        create_egui_editor(
            egui_state,
            (sample, sample_path, preview_queue, view_state, octave_state, browser_state, active_notes, drop_state, playhead),
            |ctx, _state| {
                // Embed a Japanese font (egui's default font has no CJK glyphs)
                let mut fonts = egui::FontDefinitions::default();
                fonts.font_data.insert(
                    "jp".to_owned(),
                    egui::FontData::from_static(include_bytes!("../assets/MPLUS1p-Regular.ttf")).into(),
                );
                if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                    family.insert(0, "jp".to_owned());
                }
                if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                    family.push("jp".to_owned());
                }
                ctx.set_fonts(fonts);
            },
            move |egui_ctx, setter, state| {
                crate::editor_ui::draw(egui_ctx, setter, params.clone(), &state.0, &state.1, &state.2, &state.3, &state.4, &state.5, &state.6, &state.7, &state.8);
            },
        )
    }

    fn initialize(
        &mut self,
        _audio_io_layout: &AudioIOLayout,
        buffer_config: &BufferConfig,
        context: &mut impl InitContext<Self>,
    ) -> bool {
        // The sampler has no lookahead or internal buffering; make the
        // zero-latency report explicit instead of relying on the
        // wrapper's identical default.
        context.set_latency_samples(0);
        self.sample_rate = buffer_config.sample_rate;
        // Avoid allocation in the audio thread when voices are added.
        self.voices.reserve(MAX_VOICES);
        // Reload the sample from its saved path when the DAW restores the plugin
        let path = self
            .params
            .sample_path
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !path.is_empty() {
            if let Ok(data) = audio_file::load_sample(std::path::Path::new(&path)) {
                *self.sample.write().unwrap_or_else(|e| e.into_inner()) =
                    Some(Arc::new(data));
            }
        }
        true
    }

    fn reset(&mut self) {
        self.voices.clear();
        for flag in self.active_notes.iter() {
            flag.store(false, Ordering::Relaxed);
        }
        self.playhead.store((-1.0f32).to_bits(), Ordering::Relaxed);
        self.bend_target = [0.0; 16];
        self.bend_current = [0.0; 16];
        self.pedal_down = false;
        self.mod_wheel = [0.0; 16];
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        _aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        // Editor-close hook substitute: if the editor closed since
        // the last block, release any preview voices still held and
        // drop queued preview events, so closing the window while
        // holding a key cannot leave a note sounding.
        let editor_open = self.params.editor_state.is_open();
        if self.editor_was_open && !editor_open {
            for v in self.voices.iter_mut() {
                if v.preview && v.held {
                    v.held = false;
                    v.pedal_held = false;
                    v.amp_env.release();
                    v.filter_env.release();
                }
            }
            self.preview_queue
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear();
        }
        self.editor_was_open = editor_open;

        let sample_snapshot = self.sample.read().unwrap_or_else(|e| e.into_inner()).clone();
        let host_sr = if self.sample_rate.is_finite() && self.sample_rate > 0.0 {
            self.sample_rate as f64
        } else {
            44100.0
        };

        // Keyboard preview events from the editor: drain into a fixed stack
        // buffer so process() never allocates; tolerate a poisoned mutex.
        {
            // Drain in batches until empty: dropping events past a
            // fixed buffer could lose a note-off and leave a preview
            // note sounding forever (e.g. after the DAW was stopped
            // while the editor queued many clicks).
            loop {
                let mut buf = [(0u8, 0.0f32, false); 64];
                let n = {
                    let mut q = self.preview_queue.lock().unwrap_or_else(|e| e.into_inner());
                    let mut n = 0usize;
                    while n < buf.len() {
                        match q.first() {
                            Some(ev) => {
                                buf[n] = *ev;
                                n += 1;
                                q.remove(0);
                            }
                            None => break,
                        }
                    }
                    n
                };
                if n == 0 {
                    break;
                }
                for (note, vel, on) in buf[..n].iter().copied() {
                    if on && vel > 0.0 {
                        // Editor preview notes use channel 0 and are
                        // matched separately from DAW voices.
                        self.note_on(0, note, vel, true);
                    } else {
                        self.note_off(0, note, true);
                    }
                }
            }
        }

        let mut next_event = context.next_event();
        for (sample_id, channel_samples) in buffer.iter_samples().enumerate() {
            // Loop crossfade length (user parameter since v2.0.2),
            // smoothed so changing it mid-playback does not click.
            let xfade_ms = self.params.loop_xfade.smoothed.next() as f64;
            // Region fade lengths (v2.1.3), likewise smoothed.
            let fade_in_ms = self.params.fade_in.smoothed.next() as f64;
            let fade_out_ms = self.params.fade_out.smoothed.next() as f64;
            while let Some(event) = next_event {
                if event.timing() > sample_id as u32 {
                    break;
                }
                match event {
                    NoteEvent::NoteOn { channel, note, velocity, .. } => {
                        // Some hosts encode a note-off as a note-on with
                        // velocity 0. Treat that form as a note-off so it
                        // can never start a silent voice or cut a chord.
                        if velocity <= 0.0 {
                            self.note_off(channel, note, false);
                        } else {
                            self.note_on(channel, note, velocity, false);
                        }
                    }
                    NoteEvent::NoteOff { channel, note, .. } => {
                        self.note_off(channel, note, false)
                    }
                    NoteEvent::Choke { channel, note, .. } => {
                        self.voices
                            .retain(|v| !(v.channel == channel && v.note == note));
                    }
                    NoteEvent::MidiPitchBend { channel, value, .. } => {
                        // value is [0, 1] with 0.5 at centre; the
                        // range is the standard +-2 semitones (the
                        // original receives bend in its Process, but
                        // its exact default range was not traced).
                        if value.is_finite() {
                            self.bend_target[(channel & 0x0F) as usize] =
                                (value as f64 - 0.5) * 4.0;
                        }
                    }
                    NoteEvent::MidiCC {
                        channel, cc, value, ..
                    } => {
                        if cc == 64 {
                            // Original threshold (decoded 2026-12-12):
                            // down at CC64 >= 1, up only at 0, one
                            // global state.
                            let down = value > 0.0;
                            if self.pedal_down && !down {
                                self.pedal_lift();
                            }
                            self.pedal_down = down;
                        } else if cc == 1 {
                            // Mod wheel = vibrato depth (decoded
                            // 2026-12-12), per channel.
                            if value.is_finite() {
                                self.mod_wheel[(channel & 0x0F) as usize] =
                                    (value as f64 * 127.0).clamp(0.0, 127.0);
                            }
                        }
                        // Other CCs are ignored.
                    }
                    _ => {}
                }
                next_event = context.next_event();
            }

            let mut out_l = 0.0f32;
            let mut out_r = 0.0f32;

            if let Some(s) = &sample_snapshot {
                let (rs, re, raw_ls, raw_le) = self.region_frames(s);
                let loop_on = self.params.loop_enabled.value();
                // Effective loop range, clamped INSIDE the region for
                // playback (v2.1.2): the stored loop points are only
                // clamped to the file, so after the region is shrunk in
                // TRIM a stored loop can stick out of the region. Playing
                // such a loop would sound audio the user cut away in
                // TRIM. Clamp here so loop playback never leaves the
                // region; a loop that collapses under the clamp falls
                // back to looping the whole region.
                let (mut ls, mut le) = (raw_ls.clamp(rs, re), raw_le.clamp(rs, re));
                if loop_on && le - ls < 1.0 {
                    ls = rs;
                    le = re;
                }
                let loop_len = (le - ls).max(1.0);
                // Loop crossfade length: the user-set length (default
                // 5 ms) in source frames, capped at 45% of the loop
                // length. 0 ms disables the blend below (xfade <= 1
                // frame), giving a hard loop. The blend's placement
                // (straddling the loop start) follows the decoded
                // original; see the blend site below.
                let xfade = (xfade_ms / 1000.0 * s.sample_rate as f64).min(loop_len * 0.45);
                // Tune: coarse semitones + fine cents, applied as set
                // (no carry from fine into coarse).
                let coarse = self.params.coarse_tune.value();
                let fine = self.params.fine_tune.value();
                let tune_factor = 2f64.powf((coarse as f64 + fine as f64 / 100.0) / 12.0);
                let rate_ratio = s.sample_rate as f64 / host_sr;
                // Envelope settings are latched per voice at note-on
                // (v2.1.7, matching the original), so nothing is read
                // from the parameters here.
                // Pitch bend: smooth each channel's bend toward its
                // target (~3 ms one-pole) and precompute the pitch
                // factor per channel.
                let bend_coeff = 1.0 - (-1.0 / (0.003 * host_sr)).exp();
                let mut bend_factor = [1.0f64; 16];
                for ch in 0..16 {
                    if !self.bend_current[ch].is_finite() {
                        self.bend_current[ch] = 0.0;
                    }
                    self.bend_current[ch] +=
                        (self.bend_target[ch] - self.bend_current[ch]) * bend_coeff;
                    if self.bend_current[ch] != 0.0 {
                        bend_factor[ch] = 2f64.powf(self.bend_current[ch] / 12.0);
                    }
                }

                let mut vi = 0usize;
                while vi < self.voices.len() {
                    let v = &mut self.voices[vi];
                    let mut dead = false;
                    if !v.pos.is_finite() {
                        v.pos = if loop_on { ls } else { rs };
                    }
                    let amp = v.amp_env.next(
                        v.amp_adsr[0],
                        v.amp_adsr[1],
                        v.amp_adsr[2],
                        v.amp_adsr[3],
                        host_sr,
                    );
                    // The filter envelope still advances (the
                    // original evaluates Env1 the same way), but it
                    // drives nothing: decoding showed the original's
                    // default state has no Env1 -> cutoff routing and
                    // the filter itself disabled (Filter param = 0 in
                    // the factory preset), so the SHAPE filter ADSR
                    // does not affect the sound. Up to v2.1.8 this
                    // plugin swept a one-pole lowpass with it
                    // (200 Hz + env * 15 kHz), which the original
                    // never does. The parameters and the SHAPE screen
                    // stay, matching the original's UI and keeping
                    // old projects' values intact.
                    let _fenv = v.filter_env.next(
                        v.filter_adsr[0],
                        v.filter_adsr[1],
                        v.filter_adsr[2],
                        v.filter_adsr[3],
                        host_sr,
                    );
                    if v.amp_env.stage == EnvStage::Done {
                        dead = true;
                    }
                    // Same-note retrigger fade: while this voice is
                    // being replaced by the same channel+note, its level
                    // ramps to zero over ~5 ms and the voice ends. The
                    // ramp multiplies the envelope, so even a voice in
                    // its first samples (envelope near zero) is cut
                    // without clicks. Other notes are never cut.
                    let mut cut_gain = 1.0f64;
                    if v.cut_left > 0.0 {
                        v.cut_left -= 1.0 / host_sr;
                        cut_gain = (v.cut_left / CUT_FADE_SECONDS).clamp(0.0, 1.0);
                        if v.cut_left <= 0.0 {
                            dead = true;
                        }
                    }
                    // Region fades (v2.1.3). Fade In is a raised-cosine
                    // ramp over the voice's age (host time since the
                    // note started), so it happens exactly once per note
                    // and loop wraps never re-trigger it. Fade Out is a
                    // raised-cosine ramp down over the last fade_out
                    // worth of source frames before the region end, and
                    // applies only to one-shot playback: with the loop
                    // on, the position never approaches the region end
                    // (it wraps at the loop end, where the loop
                    // crossfade already smooths the join), so a fade
                    // there would only pulse once per loop cycle.
                    // 0 ms for either fade leaves the gain at 1.0.
                    let mut fade_gain = 1.0f64;
                    let fi_s = fade_in_ms / 1000.0;
                    if fi_s > 0.000_5 {
                        fade_gain *= raised_cosine((v.age / fi_s).clamp(0.0, 1.0));
                    }
                    if !loop_on {
                        let fo_frames = fade_out_ms / 1000.0 * s.sample_rate as f64;
                        if fo_frames > 1.0 && v.pos > re - fo_frames {
                            fade_gain *=
                                raised_cosine(((re - v.pos) / fo_frames).clamp(0.0, 1.0));
                        }
                    }
                    // Source sample with the loop crossfade. The blend
                    // runs whether or not the note is still held: during
                    // the ADSR release the voice keeps looping (see the
                    // advance step below), so its tail is the loop sound
                    // fading out, never the raw TRIM audio after the
                    // loop end. (v2.1.1 gated this on `held`, which made
                    // a released voice play the TRIM range forward at
                    // the sample's own pitch, on top of the next note's
                    // loop — the bug reported in v2.1.2.)
                    let mut val = interp(&s.frames, v.pos);
                    if loop_on
                        && v.wrapped
                        && xfade > 1.0
                        && v.pos >= ls
                        && v.pos < ls + xfade
                    {
                        // The join follows the decoded original (Part 2):
                        // the crossfade straddles the loop START. Just
                        // after the wrap, the output is the material
                        // that follows the loop end (pos + loop_len) --
                        // continuous with the pre-wrap value at the loop
                        // end -- and it blends back to the loop's own
                        // head over the first xfade frames. The loop
                        // period (and therefore the pitch) is unchanged.
                        // Up to v2.1.6 the blend instead ran BEFORE the
                        // loop end, morphing into the head segment
                        // [ls, ls+xfade], while the wrap still landed on
                        // ls: the value jumped from src(ls+xfade) back
                        // to src(ls) every cycle, which was heard as a
                        // click train (プツプツ) on short synth loops.
                        // The blend is also gated on `wrapped` (v2.1.8):
                        // the original does not blend on the first pass
                        // (voice+0x174), so the onset is the plain
                        // region start. Blending from the first sample
                        // made the onset start from the post-loop-end
                        // material, clicking at note start when the
                        // region and loop starts coincide.
                        let t = (v.pos - ls) / xfade;
                        let alt = interp(&s.frames, v.pos + loop_len);
                        let g = raised_cosine(t) as f32;
                        val = [
                            val[0] * g + alt[0] * (1.0 - g),
                            val[1] * g + alt[1] * (1.0 - g),
                        ];
                    }
                    // No filter in the signal path (v2.1.9, see the
                    // filter-envelope note above): the sample passes
                    // through with only the amp envelope, retrigger
                    // cut and region fades applied. Velocity does not
                    // affect volume (v2.1.10, decoded: the original's
                    // default velocity gain range is 0 dB).
                    let g = (amp * cut_gain * fade_gain) as f32;
                    let smp = [val[0] as f32 * g, val[1] as f32 * g];
                    out_l += smp[0];
                    out_r += smp[1];

                    // Advance. With the loop on, the position wraps at
                    // the loop end REGARDLESS of held state (v2.1.2 fix):
                    // note-off only moves the envelope into Release; the
                    // playback position stays inside the loop until the
                    // envelope reaches Done, so the release tail is the
                    // loop sound itself fading out. It must never leave
                    // the loop and play the TRIM range forward — that
                    // raw continuation has the sample's own pitch content
                    // and was heard, on top of the next note's loop, as
                    // a simultaneous TRIM sound with a wrong pitch.
                    // With the loop off, reaching the region end ends
                    // the voice (one-shot zone behaviour), as before.
                    // CC1 vibrato (decoded 2026-12-12/13): peak depth
                    // trunc(CC1*43/127) cents, triangle LFO at exactly
                    // 4.8 Hz starting at centre rising, depth full at
                    // note-on and decaying as (1 - t/10)^2 to zero
                    // over 10 seconds.
                    let cc1 = self.mod_wheel[(v.channel & 0x0F) as usize];
                    // The LFO runs from note-on whether or not the
                    // wheel is up yet; only the depth is gated by CC1.
                    v.lfo_phase = (v.lfo_phase + 4.8 / host_sr) % 1.0;
                    let vib_factor = if cc1 > 0.0 && v.age < 10.0 {
                        let tri = if v.lfo_phase < 0.25 {
                            v.lfo_phase * 4.0
                        } else if v.lfo_phase < 0.75 {
                            2.0 - v.lfo_phase * 4.0
                        } else {
                            v.lfo_phase * 4.0 - 4.0
                        };
                        let decay = (1.0 - v.age / 10.0).powi(2);
                        let depth_cents = (cc1 * 43.0 / 127.0).trunc();
                        let cents = tri * depth_cents * decay;
                        2f64.powf(cents / 1200.0)
                    } else {
                        1.0
                    };
                    let pitch_factor = (v.note_factor
                        * tune_factor
                        * bend_factor[(v.channel & 0x0F) as usize]
                        * vib_factor
                        * rate_ratio)
                        .clamp(0.001, 256.0);
                    v.pos += pitch_factor;
                    v.age += 1.0 / host_sr;
                    if loop_on {
                        if v.pos >= le {
                            v.pos = ls + (v.pos - ls) % loop_len;
                            v.wrapped = true;
                        }
                    } else if v.pos >= re {
                        dead = true;
                    }
                    if dead {
                        self.voices.remove(vi);
                    } else {
                        vi += 1;
                    }
                }
            } else {
                self.voices.clear();
            }

            let vol_db = self.params.volume.smoothed.next();
            let vol = util::db_to_gain(vol_db);
            let mut iter = channel_samples.into_iter();
            if let Some(l) = iter.next() {
                *l = out_l * vol;
            }
            if let Some(r) = iter.next() {
                *r = out_r * vol;
            }
        }
        // Publish held notes so the editor lights keys identically for DAW
        // input and mouse clicks on the on-screen keyboard.
        for (n, flag) in self.active_notes.iter().enumerate() {
            let held = self.voices.iter().any(|v| v.held && v.note as usize == n);
            flag.store(held, Ordering::Relaxed);
        }
        // Publish the playhead: the newest sounding voice's position as
        // a file ratio (-1 = silent). Once per block is plenty for a
        // 60 fps GUI, and a single atomic store costs the audio thread
        // nothing measurable.
        let ph = match (&sample_snapshot, self.voices.last()) {
            (Some(s), Some(v)) if !s.frames.is_empty() => {
                (v.pos / s.frames.len() as f64) as f32
            }
            _ => -1.0,
        };
        self.playhead.store(ph.to_bits(), Ordering::Relaxed);
        ProcessStatus::Normal
    }
}

impl Vst3Plugin for GbLoopSampler {
    const VST3_CLASS_ID: [u8; 16] = *b"GbLoopSamplerRai";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] =
        &[Vst3SubCategory::Instrument, Vst3SubCategory::Sampler, Vst3SubCategory::Synth];
}

/// Offline render of the loop synth for WAV export: one held note at
/// the root key (60) with the current region/loop/tune/ADSR/fade/
/// volume settings, `seconds` long in total at the source sample
/// rate. The note-off is placed so the ADSR release tail fits inside
/// the requested length; a 3 ms raised-cosine fade at the very end
/// prevents a click when the release is shorter than that.
///
/// With `one_loop` and the loop on, the render is exactly one loop
/// cycle instead: it starts at the loop start (not the region start,
/// so a loop narrower than the region exports the loop itself), the
/// crossfade blend at the loop start is applied as it is after a
/// wrap, and there is no release tail, region fade-in, or end fade,
/// so the file itself loops seamlessly. The envelope is held at the
/// sustain level for the cycle (as it is on every wrap after the
/// first in normal playback); running attack/decay from zero would
/// make the file's own loop point jump. With the loop off, one_loop
/// is the whole region once, rendered like a normal held note.
/// Plain-value snapshot of the settings WAV export needs, so the
/// export (including the modal save dialog) can run on its own
/// thread: opening a native modal dialog from inside the editor's
/// frame handler re-enters the window procedure while baseview
/// holds a RefCell borrow, which crashes the host.
#[derive(Clone, Copy)]
pub struct ExportSettings {
    pub region_start: f32,
    pub region_end: f32,
    pub loop_start: f32,
    pub loop_end: f32,
    pub loop_enabled: bool,
    pub loop_xfade_ms: f32,
    pub coarse_tune: f32,
    pub fine_tune: f32,
    pub amp_attack: f32,
    pub amp_decay: f32,
    pub amp_sustain: f32,
    pub amp_release: f32,
    pub volume_db: f32,
    pub fade_in_ms: f32,
    pub fade_out_ms: f32,
}

impl ExportSettings {
    pub fn from_params(params: &SamplerParams) -> Self {
        Self {
            region_start: params.region_start.value(),
            region_end: params.region_end.value(),
            loop_start: params.loop_start.value(),
            loop_end: params.loop_end.value(),
            loop_enabled: params.loop_enabled.value(),
            loop_xfade_ms: params.loop_xfade.value(),
            coarse_tune: params.coarse_tune.value() as f32,
            fine_tune: params.fine_tune.value() as f32,
            amp_attack: params.amp_attack.value(),
            amp_decay: params.amp_decay.value(),
            amp_sustain: params.amp_sustain.value(),
            amp_release: params.amp_release.value(),
            volume_db: params.volume.value(),
            fade_in_ms: params.fade_in.value(),
            fade_out_ms: params.fade_out.value(),
        }
    }
}

pub fn render_export(
    params: &ExportSettings,
    s: &SampleData,
    seconds: f64,
    one_loop: bool,
) -> Vec<[f32; 2]> {
    let sr = s.sample_rate as f64;
    let total = ((seconds.clamp(0.001, 600.0)) * sr).round() as usize;
    let len = s.frames.len() as f64;
    let frac = |v: f32, default: f64| -> f64 {
        if v.is_finite() { (v as f64 * len).clamp(0.0, len) } else { default * len }
    };
    let mut rs = frac(params.region_start, 0.0);
    let re = frac(params.region_end, 1.0);
    if rs > re { rs = re; }
    let loop_on = params.loop_enabled;
    let (mut ls, mut le) = (
        frac(params.loop_start, 0.0).clamp(rs, re),
        frac(params.loop_end, 1.0).clamp(rs, re),
    );
    if loop_on && le - ls < 1.0 { ls = rs; le = re; }
    let loop_len = (le - ls).max(1.0);
    let xfade = (params.loop_xfade_ms as f64 / 1000.0 * sr).min(loop_len * 0.45);
    let tune_factor = 2f64.powf(
        (params.coarse_tune as f64 + params.fine_tune as f64 / 100.0) / 12.0,
    );
    let adsr = [
        env_seconds(params.amp_attack),
        env_seconds(params.amp_decay),
        env_sustain(params.amp_sustain),
        env_seconds(params.amp_release),
    ];
    // One seamless loop cycle (see the doc comment above).
    let cycle = one_loop && loop_on;
    let release_at = if cycle {
        f64::INFINITY
    } else {
        (seconds - adsr[3] * 1.1).max(0.0)
    };
    let vol = util::db_to_gain(params.volume_db) as f64;
    let fi_s = if cycle {
        0.0
    } else {
        params.fade_in_ms as f64 / 1000.0
    };
    let fo_frames = params.fade_out_ms as f64 / 1000.0 * sr;
    let mut env = EnvState::new(0);
    let mut pos = if cycle { ls } else { rs };
    let mut wrapped = cycle;
    let mut released = false;
    let end_fade = (0.003 * sr).max(1.0);
    let mut out = Vec::with_capacity(total);
    for i in 0..total {
        let t = i as f64 / sr;
        if !released && t >= release_at {
            env.release();
            released = true;
        }
        let amp = if cycle {
            adsr[2]
        } else {
            env.next(adsr[0], adsr[1], adsr[2], adsr[3], sr)
        };
        let mut fade_gain = 1.0f64;
        if fi_s > 0.000_5 {
            fade_gain *= raised_cosine((t / fi_s).clamp(0.0, 1.0));
        }
        if !loop_on && fo_frames > 1.0 && pos > re - fo_frames {
            fade_gain *= raised_cosine(((re - pos) / fo_frames).clamp(0.0, 1.0));
        }
        let remain = (total - i) as f64;
        if !cycle && remain < end_fade {
            fade_gain *= raised_cosine((remain / end_fade).clamp(0.0, 1.0));
        }
        let mut val = interp(&s.frames, pos);
        if loop_on && wrapped && xfade > 1.0 && pos >= ls && pos < ls + xfade {
            let tt = (pos - ls) / xfade;
            let alt = interp(&s.frames, pos + loop_len);
            let g = raised_cosine(tt) as f32;
            val = [val[0] * g + alt[0] * (1.0 - g), val[1] * g + alt[1] * (1.0 - g)];
        }
        let g = (amp * fade_gain * vol) as f32;
        out.push([val[0] * g, val[1] * g]);
        pos += tune_factor.clamp(0.001, 256.0);
        if loop_on {
            if pos >= le {
                pos = ls + (pos - ls) % loop_len;
                wrapped = true;
            }
        } else if pos >= re {
            // One-shot: silence for the rest of the file.
            out.resize(total, [0.0, 0.0]);
            break;
        }
    }
    out
}

/// Write stereo 16-bit PCM WAV. Refuses to overwrite: the file is
/// created with create_new, so an existing path is an error.
pub fn write_wav_new(
    path: &std::path::Path,
    frames: &[[f32; 2]],
    sample_rate: f32,
) -> std::io::Result<()> {
    use std::io::Write;
    let sr = sample_rate.round() as u32;
    let data_len = (frames.len() * 4) as u32;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut hdr = Vec::with_capacity(44);
    hdr.extend_from_slice(b"RIFF");
    hdr.extend_from_slice(&(36 + data_len).to_le_bytes());
    hdr.extend_from_slice(b"WAVEfmt ");
    hdr.extend_from_slice(&16u32.to_le_bytes());
    hdr.extend_from_slice(&1u16.to_le_bytes()); // PCM
    hdr.extend_from_slice(&2u16.to_le_bytes()); // stereo
    hdr.extend_from_slice(&sr.to_le_bytes());
    hdr.extend_from_slice(&(sr * 4).to_le_bytes());
    hdr.extend_from_slice(&4u16.to_le_bytes());
    hdr.extend_from_slice(&16u16.to_le_bytes());
    hdr.extend_from_slice(b"data");
    hdr.extend_from_slice(&data_len.to_le_bytes());
    f.write_all(&hdr)?;
    let mut buf = Vec::with_capacity(frames.len() * 4);
    for fr in frames {
        for ch in fr {
            let v = (ch.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    f.write_all(&buf)
}

pub mod editor_ui;
pub mod win_drop;

#[cfg(feature = "standalone")]
pub fn standalone_main() {
    nih_plug::wrapper::standalone::nih_export_standalone::<GbLoopSampler>();
}
#[cfg(not(feature = "standalone"))]
pub fn standalone_main() {}

nih_export_vst3!(GbLoopSampler);
