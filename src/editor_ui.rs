// GB Loop Sampler v2.1.3 editor — GarageBand 2.1.1 EasySampler layout.
// v2.1.3: TRIM gained Fade In / Fade Out sliders (same drawn-slider
// design as TUNE), added by request — 2.1.1 has no fade UI.
// v2.1.2: border colour brightened and tab frames / TRIM region frame
// added so frames no longer assimilate into the black background.
// v2.0.3: visual restyle only (no functional changes) — flat matte
// rendering in the latest GarageBand colour language: pure-black window
// background, flat dark blue-gray panels with thin light borders, text
// tabs with the active tab in amber, light-blue accents. No gloss, no
// gradients, no artwork. Hit areas were audited against the painted
// shapes (see README).
// v2.0.2: file drag & drop fixed (the plugin registers its own OLE drop
// target on Windows, see win_drop.rs; a drop hint is shown while files
// hover), and the LOOP view gained the loop crossfade length control.
// Views: 0 = TRIM (waveform, region handles only), 1 = LOOP (region-range
// waveform in yellow, loop handles only — a separate screen, as in the
// v1.5.0-era design), 2 = TUNE (Coarse/Fine sliders), 3 = SHAPE (ADSR
// graph editor, AMP/FILTER toggle). Switching views never changes the
// loop state; the loop is enabled and edited in the LOOP view.
// Everything is drawn with egui shapes: no embedded artwork, no background
// image. Removed per spec: REVERT, record button, SUSTAIN/GLISSANDO/SCALE
// row, Pitch/Mod wheels, DETECT PITCH, portamento, pan, region fade graph.
// Every control supports right-click numeric input (with an on-screen
// keypad for hosts that do not forward keystrokes). Files load via the
// built-in browser or by drag & drop onto the window.
use crate::audio_file::{is_supported_audio, load_sample, SampleData};
use crate::{render_export, write_wav_new, ExportSettings, SamplerParams};
use nih_plug::prelude::*;
use nih_plug_egui::egui;
use std::sync::{Arc, Mutex, RwLock};

type SharedSample = Arc<RwLock<Option<Arc<SampleData>>>>;
type PreviewQueue = Arc<Mutex<Vec<(u8, f32, bool)>>>;

// ---- Palette: latest-GarageBand colour language, rendered FLAT and
// matte (solid fills + thin borders only; no gloss, no gradients).
// OLED dark (v2.1.9, by request): window background is pure
// black #000 and panels/insets sit just above black, while borders,
// text and waveform colours keep their brightness so frames and
// labels stay readable against the darker fills.
const BG: egui::Color32 = egui::Color32::from_rgb(0, 0, 0);
const PANEL: egui::Color32 = egui::Color32::from_rgb(10, 12, 16);
const INSET: egui::Color32 = egui::Color32::from_rgb(4, 5, 7);
// Border colour brightened in v2.1.2: the old (72,82,96) was so close
// to the black background and the dark panels that panel frames and
// control outlines visually assimilated into the background (reported
// for the TRIM range frame and the TRIM..SHAPE tab frames). This
// lighter slate stays in the same colour family but reads clearly on
// both black and PANEL.
const BORDER: egui::Color32 = egui::Color32::from_rgb(148, 163, 178);
const WAVE_BLUE: egui::Color32 = egui::Color32::from_rgb(124, 196, 255);
const WAVE_YELLOW: egui::Color32 = egui::Color32::from_rgb(255, 214, 10);
const AMBER: egui::Color32 = egui::Color32::from_rgb(255, 159, 10);
const TEXT: egui::Color32 = egui::Color32::from_rgb(233, 237, 242);
const TAB: egui::Color32 = egui::Color32::from_rgb(147, 161, 176);
const PILL: egui::Color32 = egui::Color32::from_rgb(14, 17, 22);
const ENV_COL: egui::Color32 = egui::Color32::from_rgb(124, 196, 255);
const THUMB: egui::Color32 = egui::Color32::from_rgb(219, 226, 233);

/// Common numeric-readout format for every view (TRIM / LOOP / TUNE /
/// SHAPE), by request: the label in TAB and the value in TEXT, both
/// 13 pt proportional, shown as "Label: value" items in one row under
/// the view's main control. The drawn sliders and knobs use the same
/// size and colours for their label/value text.
const READOUT_SIZE: f32 = 13.0;

/// One row of "Label: value" numeric readouts in the common format.
fn readout_row(ui: &mut egui::Ui, items: &[(&str, String)]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        for (i, (label, value)) in items.iter().enumerate() {
            if i > 0 {
                ui.add_space(18.0);
            }
            ui.label(
                egui::RichText::new(format!("{}:", label))
                    .size(READOUT_SIZE)
                    .color(TAB),
            );
            ui.label(
                egui::RichText::new(value.clone())
                    .size(READOUT_SIZE)
                    .color(TEXT),
            );
        }
    });
}

/// Fixed height of the TRIM/LOOP/TUNE/SHAPE content area. Every view is
/// laid out inside this same height and any unused space is left blank,
/// so the Output Volume row and the keyboard below it start at exactly
/// the same y position in every view. The individual view contents are
/// sized to fit inside this height (see draw_loop / draw_shape).
const VIEW_AREA_HEIGHT: f32 = 320.0;

/// Global egui style for the widget-drawn parts (file browser, numeric
/// popup, buttons): the same flat matte slate language as the hand-drawn
/// controls, on the pure-black background.
fn theme_style() -> egui::Style {
    let mut style = egui::Style::default();
    let v = &mut style.visuals;
    v.dark_mode = true;
    v.panel_fill = BG;
    v.window_fill = egui::Color32::from_rgb(8, 10, 13);
    v.window_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.faint_bg_color = PANEL;
    v.extreme_bg_color = egui::Color32::from_rgb(3, 4, 6);
    let r6 = egui::CornerRadius::same(6);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.noninteractive.weak_bg_fill = PANEL;
    v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0_f32, TAB);
    v.widgets.noninteractive.corner_radius = r6;
    v.widgets.inactive.bg_fill = PILL;
    v.widgets.inactive.weak_bg_fill = PILL;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.corner_radius = r6;
    v.widgets.hovered.bg_fill = egui::Color32::from_rgb(26, 31, 38);
    v.widgets.hovered.weak_bg_fill = egui::Color32::from_rgb(26, 31, 38);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(96, 108, 124));
    v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.corner_radius = r6;
    v.widgets.active.bg_fill = egui::Color32::from_rgb(34, 41, 50);
    v.widgets.active.weak_bg_fill = egui::Color32::from_rgb(34, 41, 50);
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0_f32, WAVE_BLUE);
    v.widgets.active.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.active.corner_radius = r6;
    v.widgets.open.bg_fill = PILL;
    v.widgets.open.weak_bg_fill = PILL;
    v.widgets.open.bg_stroke = egui::Stroke::new(1.0_f32, BORDER);
    v.widgets.open.fg_stroke = egui::Stroke::new(1.0_f32, TEXT);
    v.widgets.open.corner_radius = r6;
    v.selection.bg_fill = egui::Color32::from_rgb(18, 38, 58);
    v.selection.stroke = egui::Stroke::new(1.0_f32, WAVE_BLUE);
    style
}

#[derive(Clone, Default)]
struct EditState {
    id: &'static str,
    text: String,
}

fn sample_dur(sample: &SharedSample) -> f32 {
    sample
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|s| s.frames.len() as f32 / s.sample_rate)
        .unwrap_or(0.0)
}

fn get_plain(params: &SamplerParams, id: &str, sample: &SharedSample) -> Option<String> {
    let dur = sample_dur(sample);
    Some(match id {
        "coarse" => format!("{}", params.coarse_tune),
        "fine" => format!("{}", params.fine_tune),
        "region_start" => format!("{:.3}", params.region_start.value() * dur),
        "region_end" => format!("{:.3}", params.region_end.value() * dur),
        "loop_start" => format!("{:.3}", params.loop_start.value() * dur),
        "loop_end" => format!("{:.3}", params.loop_end.value() * dur),
        "loop_xfade" => format!("{:.1}", params.loop_xfade.value()),
        "fade_in" => format!("{:.0}", params.fade_in.value()),
        "fade_out" => format!("{:.0}", params.fade_out.value()),
        "volume" => format!("{:.1}", params.volume.value()),
        "amp_attack" => format!("{:.1}", params.amp_attack.value() * 100.0),
        "amp_decay" => format!("{:.1}", params.amp_decay.value() * 100.0),
        "amp_sustain" => format!("{:.1}", params.amp_sustain.value() * 100.0),
        "amp_release" => format!("{:.1}", params.amp_release.value() * 100.0),
        "filter_attack" => format!("{:.1}", params.filter_attack.value() * 100.0),
        "filter_decay" => format!("{:.1}", params.filter_decay.value() * 100.0),
        "filter_sustain" => format!("{:.1}", params.filter_sustain.value() * 100.0),
        "filter_release" => format!("{:.1}", params.filter_release.value() * 100.0),
        _ => return None,
    })
}

fn unit_of(id: &str) -> &'static str {
    match id {
        "coarse" => "半音 (st, -64..63)",
        "fine" => "セント (-64..63)",
        "region_start" | "region_end" | "loop_start" | "loop_end" => "秒",
        "loop_xfade" => "ms (0..50)",
        "fade_in" | "fade_out" => "ms (0..1000)",
        "volume" => "dB (-24..+24)",
        _ => "% (0..100)",
    }
}

/// The one keypad used by every numeric input (right-click popup
/// and the WAV export dialog), so the layout is identical
/// everywhere. Keys that cannot produce a valid value on the
/// current screen (e.g. "-" / "±" where negatives are impossible)
/// are drawn dark and do not accept input.
fn numeric_keypad(ui: &mut egui::Ui, text: &mut String, allow_negative: bool, max_len: usize) {
    let rows: [[&str; 4]; 3] = [
        ["7", "8", "9", "X"],
        ["4", "5", "6", "C"],
        ["1", "2", "3", "-"],
    ];
    let mut press = |ui: &mut egui::Ui, k: &str, w: f32| {
        let disabled = !allow_negative && (k == "-" || k == "±");
        let col = if disabled {
            egui::Color32::from_rgb(70, 70, 70)
        } else {
            TEXT
        };
        let button = egui::Button::new(egui::RichText::new(k).size(22.0).color(col));
        let resp = ui
            .add_enabled_ui(!disabled, |ui| ui.add_sized([w, 52.0], button))
            .inner;
        if !disabled && resp.clicked() {
            match k {
                "X" => {
                    text.pop();
                }
                "C" => text.clear(),
                "-" | "±" => {
                    if text.starts_with('-') {
                        text.remove(0);
                    } else {
                        text.insert(0, '-');
                    }
                }
                "." => {
                    if !text.contains('.') && text.len() < max_len {
                        text.push('.');
                    }
                }
                _ => {
                    if text.len() < max_len {
                        text.push_str(k);
                    }
                }
            }
        }
    };
    for row in rows {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for k in row {
                press(ui, k, 82.0);
            }
        });
        ui.add_space(8.0);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        press(ui, "0", 172.0);
        press(ui, ".", 82.0);
        press(ui, "±", 82.0);
    });
}

fn apply_edit(params: &SamplerParams, setter: &ParamSetter, id: &str, text: &str, sample: &SharedSample) {
    let v: f64 = match text.trim().parse::<f64>() {
        Ok(v) if v.is_finite() => v,
        _ => return,
    };
    let dur = sample_dur(sample);
    macro_rules! setf {
        ($p:expr, $val:expr) => {{
            setter.begin_set_parameter(&$p);
            setter.set_parameter(&$p, $val);
            setter.end_set_parameter(&$p);
        }};
    }
    macro_rules! setnorm {
        ($p:expr, $val:expr) => {{
            setter.begin_set_parameter(&$p);
            setter.set_parameter_normalized(&$p, ($val as f32).clamp(0.0, 1.0));
            setter.end_set_parameter(&$p);
        }};
    }
    match id {
        "coarse" => setf!(params.coarse_tune, (v as i32).clamp(-64, 63)),
        "fine" => setf!(params.fine_tune, (v as i32).clamp(-64, 63)),
        "region_start" if dur > 0.0 => setnorm!(params.region_start, v / dur as f64),
        "region_end" if dur > 0.0 => setnorm!(params.region_end, v / dur as f64),
        "loop_start" if dur > 0.0 => setnorm!(params.loop_start, v / dur as f64),
        "loop_end" if dur > 0.0 => setnorm!(params.loop_end, v / dur as f64),
        "loop_xfade" => setf!(params.loop_xfade, (v as f32).clamp(0.0, 50.0)),
        "fade_in" => setf!(params.fade_in, (v as f32).clamp(0.0, 1000.0)),
        "fade_out" => setf!(params.fade_out, (v as f32).clamp(0.0, 1000.0)),
        "volume" => setf!(params.volume, (v as f32).clamp(-24.0, 24.0)),
        "amp_attack" => setf!(params.amp_attack, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "amp_decay" => setf!(params.amp_decay, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "amp_sustain" => setf!(params.amp_sustain, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "amp_release" => setf!(params.amp_release, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "filter_attack" => setf!(params.filter_attack, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "filter_decay" => setf!(params.filter_decay, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "filter_sustain" => setf!(params.filter_sustain, (v as f32 / 100.0).clamp(0.0, 1.0)),
        "filter_release" => setf!(params.filter_release, (v as f32 / 100.0).clamp(0.0, 1.0)),
        _ => {}
    }
}

fn peaks_for_range(sample: &SampleData, start: f32, end: f32, width: usize) -> Vec<(f32, f32)> {
    let len = sample.frames.len();
    let mut out = Vec::with_capacity(width);
    if len == 0 || width == 0 {
        return out;
    }
    let a0 = (start.clamp(0.0, 1.0) * len as f32) as usize;
    let b0 = ((end.clamp(0.0, 1.0) * len as f32) as usize).min(len);
    if b0 <= a0 {
        return out;
    }
    let per = (b0 - a0) as f64 / width as f64;
    for i in 0..width {
        let a = a0 + (i as f64 * per) as usize;
        let b = (a0 + ((i + 1) as f64 * per) as usize).min(b0);
        let mut mn = 0.0f32;
        let mut mx = 0.0f32;
        let step = ((b - a) / 64).max(1);
        let mut j = a;
        while j < b {
            let v = (sample.frames[j][0] + sample.frames[j][1]) * 0.5;
            if v < mn { mn = v; }
            if v > mx { mx = v; }
            j += step;
        }
        out.push((mn, mx));
    }
    out
}

fn set_norm(setter: &ParamSetter, p: &FloatParam, n: f32) {
    setter.begin_set_parameter(p);
    setter.set_parameter_normalized(p, n.clamp(0.0, 1.0));
    setter.end_set_parameter(p);
}
fn set_val(setter: &ParamSetter, p: &FloatParam, v: f32) {
    setter.begin_set_parameter(p);
    setter.set_parameter(p, v);
    setter.end_set_parameter(p);
}

/// A drawn horizontal slider (track + round thumb), GarageBand tune-screen
/// style. Returns (new_norm while interacting, right_clicked, drag_stopped).
/// `track_inset` is the horizontal margin between the widget rect and the
/// track ends. The painter is clipped to the widget rect, so at the
/// extremes the thumb (radius 11) is cut off unless the inset is at
/// least 12. All sliders pass 12: the fades first (fix for the clipped
/// fade thumbs reported in v2.1.3), then the rest by request,
/// since the same clipping happened at the TUNE / Volume / Crossfade
/// extremes.
fn drawn_slider(
    ui: &mut egui::Ui,
    label: &str,
    value_text: String,
    norm: f32,
    center_mark: bool,
    track_inset: f32,
) -> (Option<f32>, bool, bool) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width().max(200.0), 54.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.text(
        egui::pos2(rect.left(), rect.top() + 8.0),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(READOUT_SIZE),
        TAB,
    );
    painter.text(
        egui::pos2(rect.right(), rect.top() + 8.0),
        egui::Align2::RIGHT_CENTER,
        value_text,
        egui::FontId::proportional(READOUT_SIZE),
        TEXT,
    );
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left() + track_inset, rect.top() + 31.0),
        egui::pos2(rect.right() - track_inset, rect.top() + 37.0),
    );
    painter.rect_filled(track, 3.0, INSET);
    painter.rect_stroke(track, 3.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
    let n = norm.clamp(0.0, 1.0);
    let hx = track.left() + n * track.width();
    painter.line_segment(
        [egui::pos2(track.left(), track.center().y), egui::pos2(hx, track.center().y)],
        egui::Stroke::new(3.0_f32, WAVE_BLUE),
    );
    if center_mark {
        let cx = track.center().x;
        painter.line_segment(
            [egui::pos2(cx, track.top() - 3.0), egui::pos2(cx, track.bottom() + 3.0)],
            egui::Stroke::new(1.5_f32, TAB),
        );
    }
    // Flat round thumb (solid fill + thin outline, no shading)
    let c = egui::pos2(hx, track.center().y);
    painter.circle_filled(c, 11.0, THUMB);
    painter.circle_stroke(c, 11.0, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(16, 20, 24)));
    painter.circle_filled(c, 3.0, egui::Color32::from_rgb(96, 106, 118));
    let mut new_norm = None;
    if response.dragged() || response.clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            new_norm = Some(((p.x - track.left()) / track.width()).clamp(0.0, 1.0));
        }
    }
    (new_norm, response.secondary_clicked(), response.drag_stopped())
}


/// A drawn rotary knob (flat matte: solid disc + thin border + pointer
/// line + value arc), used by the TUNE view by request instead
/// of sliders. Same return contract as drawn_slider: (new_norm while
/// interacting, right_clicked, drag_stopped). Dragging vertically
/// turns it (full range over ~200 px); the mouse wheel over it steps
/// by 1/127 per notch. The sweep is 270 degrees, centred at the top.
fn drawn_knob(
    ui: &mut egui::Ui,
    label: &str,
    value_text: String,
    norm: f32,
) -> (Option<f32>, bool, bool) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(180.0, 210.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.text(
        egui::pos2(rect.center().x, rect.top() + 10.0),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(READOUT_SIZE),
        TAB,
    );
    let c = egui::pos2(rect.center().x, rect.top() + 102.0);
    let r = 62.0;
    let n = norm.clamp(0.0, 1.0);
    // Angle: -135 deg (min) .. +135 deg (max), 0 = straight up.
    let ang = |t: f32| -> f32 { (-135.0 + 270.0 * t).to_radians() };
    let pt = |t: f32, rad: f32| -> egui::Pos2 {
        let a = ang(t);
        egui::pos2(c.x + rad * a.sin(), c.y - rad * a.cos())
    };
    // Track arc (full sweep) and value arc (min .. current), drawn as
    // short line segments so no gloss/gradient creeps in.
    let seg = 54;
    for i in 0..seg {
        let t0 = i as f32 / seg as f32;
        let t1 = (i + 1) as f32 / seg as f32;
        painter.line_segment(
            [pt(t0, r + 10.0), pt(t1, r + 10.0)],
            // Dim slate, not INSET: on the OLED-black background an
            // inset-coloured track arc would be invisible.
            egui::Stroke::new(4.0_f32, egui::Color32::from_rgb(70, 80, 92)),
        );
        if t1 <= n {
            painter.line_segment(
                [pt(t0, r + 10.0), pt(t1, r + 10.0)],
                egui::Stroke::new(4.0_f32, WAVE_BLUE),
            );
        }
    }
    // Centre tick (value 0 sits at norm 64/127, just past centre).
    painter.line_segment(
        [pt(64.0 / 127.0, r + 16.0), pt(64.0 / 127.0, r + 22.0)],
        egui::Stroke::new(1.5_f32, TAB),
    );
    painter.circle_filled(c, r, PILL);
    painter.circle_stroke(c, r, egui::Stroke::new(1.5_f32, BORDER));
    painter.line_segment(
        [pt(n, r * 0.45), pt(n, r - 8.0)],
        egui::Stroke::new(4.0_f32, THUMB),
    );
    painter.circle_filled(c, 5.0, THUMB);
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 14.0),
        egui::Align2::CENTER_CENTER,
        value_text,
        egui::FontId::proportional(READOUT_SIZE),
        TEXT,
    );
    // Fractional position accumulator: the parameter itself is an
    // integer, so deriving each frame's norm from it would swallow
    // slow drags (a sub-step delta rounds back to the same integer
    // every frame and the knob never moves). While dragging, keep
    // the unrounded norm in egui temp data and accumulate into it;
    // resync from the parameter whenever not dragging.
    let acc_id = egui::Id::new(("knob-acc", label));
    let mut new_norm = None;
    if response.drag_started() {
        ui.data_mut(|d| d.insert_temp(acc_id, n));
    }
    if response.dragged() {
        let dy = response.drag_delta().y;
        if dy != 0.0 {
            let acc = ui.data_mut(|d| {
                let a = d.get_temp::<f32>(acc_id).unwrap_or(n);
                let a = (a - dy / 200.0).clamp(0.0, 1.0);
                d.insert_temp(acc_id, a);
                a
            });
            new_norm = Some(acc);
        }
    }
    if response.hovered() && !response.dragged() {
        // Raw (not smoothed) scroll: the smoothed delta decays over
        // several frames and would step the knob once per frame.
        let scroll = ui.input(|i| i.raw_scroll_delta.y);
        if scroll != 0.0 {
            new_norm = Some((n + scroll.signum() / 127.0).clamp(0.0, 1.0));
        }
    }
    (new_norm, response.secondary_clicked(), response.drag_stopped())
}

pub fn draw(
    ctx: &egui::Context,
    setter: &ParamSetter,
    params: Arc<SamplerParams>,
    sample: &SharedSample,
    sample_path: &Arc<Mutex<String>>,
    preview_queue: &PreviewQueue,
    view_state: &Arc<Mutex<u8>>,
    octave_state: &Arc<Mutex<i32>>,
    browser: &Arc<Mutex<BrowserState>>,
    active_notes: &Arc<Vec<std::sync::atomic::AtomicBool>>,
    drop_state: &Arc<crate::win_drop::WinDropState>,
    playhead: &Arc<std::sync::atomic::AtomicU32>,
) {
    // ---- Drag & drop files onto the window ----
    // Two sources, merged: egui's own dropped_files (only populated on
    // platforms whose backend forwards drops — in this plugin's
    // baseview/egui-baseview stack it never is) and, on Windows, the
    // plugin's own OLE drop target (win_drop.rs), which is the path
    // that actually delivers Explorer drops. Registration is ensured
    // here because draw calls run on the window-owning thread.
    ctx.set_style(theme_style());
    crate::win_drop::ensure_registered(drop_state);
    let mut dropped: Vec<std::path::PathBuf> =
        ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).collect());
    dropped.extend(drop_state.take_dropped());
    if !dropped.is_empty() {
        // Load the first dropped supported audio file through the exact
        // same path as a file-browser selection (updates the persisted
        // sample path and closes the browser on success). If nothing
        // dropped has a supported extension, try the first file anyway.
        let candidate = dropped
            .iter()
            .find(|p| is_supported_audio(p))
            .or_else(|| dropped.first());
        if let Some(p) = candidate {
            load_path(p, sample, sample_path, browser);
        }
    }
    // While files hover over the window, the panel draws a drop hint
    // overlay (below). Sources: egui hovered_files and the OLE target.
    let mut hover_names: Vec<String> = ctx.input(|i| {
        i.raw
            .hovered_files
            .iter()
            .filter_map(|f| f.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()))
            .collect()
    });
    if drop_state.is_hovering() {
        hover_names.extend(drop_state.hover_file_names());
    }
    let files_hovering = !hover_names.is_empty() || drop_state.is_hovering();

    let edit_id = egui::Id::new("numeric-edit");
    let mut open_edit: Option<&'static str> = None;

    let frame = egui::Frame::new().fill(BG).inner_margin(egui::Margin::same(12));
    egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
        let browser_open = browser.lock().unwrap_or_else(|e| e.into_inner()).open;
        if browser_open {
            // The keyboard is not drawn while the browser is open, so
            // key/mouse releases would be missed and preview notes
            // could stick. Release anything still held first.
            let held_id = egui::Id::new("pc-held-notes");
            let held: [i16; 17] = ui
                .data_mut(|d| d.get_temp::<[i16; 17]>(held_id))
                .unwrap_or([-1; 17]);
            if held.iter().any(|&n| n >= 0) {
                let mut q = preview_queue.lock().unwrap_or_else(|e| e.into_inner());
                for &n in held.iter() {
                    if n >= 0 {
                        q.push((n as u8, 0.0, false));
                    }
                }
                ui.data_mut(|d| d.insert_temp(held_id, [-1i16; 17]));
            }
            if let Some(n) = ui.data_mut(|d| d.remove_temp::<u8>(egui::Id::new("kb-note"))) {
                preview_queue
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((n, 0.0, false));
            }
            ui.data_mut(|d| d.insert_temp(egui::Id::new("kb-down"), false));
            draw_browser(ui, browser, sample, sample_path);
            return;
        }
        // Make the vertical layout deterministic: all spacing between
        // the fixed sections below is explicit (add_space), with no
        // additional theme item spacing pushing the keyboard down.
        ui.spacing_mut().item_spacing.y = 0.0;
        let snapshot = sample.read().unwrap_or_else(|e| e.into_inner()).clone();
        let view = *view_state.lock().unwrap_or_else(|e| e.into_inner());

        // ---- File name bar (click = built-in browser) ----
        let fname = snapshot
            .as_ref()
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "音源を選択してください".to_string());
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            if ui
                .add(
                    egui::Button::new(egui::RichText::new("📂").color(TEXT))
                        .fill(PANEL)
                        .corner_radius(6.0),
                )
                .on_hover_text("音源を読み込む")
                .clicked()
            {
                open_browser(browser, sample);
            }
            let pill_w = (ui.available_width() - 12.0).max(120.0);
            let (rect, resp) =
                ui.allocate_exact_size(egui::vec2(pill_w, 30.0), egui::Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 6.0, PILL);
            painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                &fname,
                egui::FontId::proportional(15.0),
                TEXT,
            );
            if resp.clicked() {
                open_browser(browser, sample);
            }
            resp.on_hover_text("クリックでファイルを選択 / ウィンドウへのドラッグ&ドロップでも読み込めます");
        });
        ui.add_space(8.0);

        // ---- Tabs: TRIM / LOOP / TUNE / SHAPE ----
        // Text labels in the latest-GarageBand style, but each tab now
        // has a visible button body and frame (v2.1.2): the text-only
        // tabs of v2.0.3/v2.1.1 had no outline at all, so the tab area
        // assimilated into the black background. Inactive = flat PILL
        // fill + bright BORDER frame + muted text; active = lighter
        // fill + amber frame + amber text. The hit cell stays the full
        // 130x28 rect, exactly matching the drawn body.
        ui.horizontal(|ui| {
            let total = 4.0 * 130.0 + 3.0 * 10.0;
            ui.add_space(((ui.available_width() - total) * 0.5).max(0.0));
            for (idx, label) in [(0u8, "TRIM"), (1, "LOOP"), (2, "TUNE"), (3, "SHAPE")] {
                let active = view == idx;
                let (rect, resp) =
                    ui.allocate_exact_size(egui::vec2(130.0, 28.0), egui::Sense::click());
                let painter = ui.painter_at(rect);
                // Pressed state, matched to the original UIButton
                // highlighted behaviour (UIモーション解読_再生位置と
                // ボタン_2026-12-19): immediate darkening, no
                // animation, and the title drops 1pt while held
                // (switchViewDownAction:). Reaction stays on release.
                let pressed = resp.is_pointer_button_down_on();
                let fill = if pressed {
                    egui::Color32::from_rgb(8, 10, 13)
                } else if active {
                    egui::Color32::from_rgb(36, 30, 18)
                } else if resp.hovered() {
                    egui::Color32::from_rgb(26, 31, 38)
                } else {
                    PILL
                };
                painter.rect_filled(rect, 6.0, fill);
                painter.rect_stroke(
                    rect,
                    6.0,
                    egui::Stroke::new(1.5_f32, if active { AMBER } else { BORDER }),
                    egui::StrokeKind::Inside,
                );
                let col = if active {
                    AMBER
                } else if resp.hovered() {
                    egui::Color32::from_rgb(198, 208, 219)
                } else {
                    TAB
                };
                painter.text(
                    rect.center() + egui::vec2(0.0, if pressed { 1.0 } else { 0.0 }),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(15.0),
                    col,
                );
                if resp.clicked() && !active {
                    *view_state.lock().unwrap_or_else(|e| e.into_inner()) = idx;
                }
                ui.add_space(10.0);
            }
        });
        ui.add_space(6.0);

        // Fixed-height view area: whichever view is shown, the sections
        // below (volume + keyboard) begin at the same fixed position.
        let view_top = ui.cursor().top();
        match view {
            1 => draw_loop(ui, &params, setter, sample, sample_path, &mut open_edit, playhead),
            2 => draw_tune(ui, &params, setter, &mut open_edit),
            3 => draw_shape(ui, &params, setter, &mut open_edit),
            _ => draw_trim(ui, &params, setter, sample, &mut open_edit, playhead),
        }
        let view_used = ui.cursor().top() - view_top;
        if view_used < VIEW_AREA_HEIGHT {
            ui.add_space(VIEW_AREA_HEIGHT - view_used);
        }

        ui.add_space(8.0);
        // ---- Output Volume (persistent row) ----
        ui.horizontal(|ui| {
            ui.set_width(520.0);
            let (nv, r, _) = drawn_slider(
                ui,
                "Output Volume",
                format!("{:+.1} dB", params.volume.value()),
                (params.volume.value() + 24.0) / 48.0,
                true,
                12.0,
            );
            if let Some(n) = nv {
                set_val(setter, &params.volume, (n * 48.0 - 24.0).clamp(-24.0, 24.0));
            }
            if r {
                open_edit = Some("volume");
            }
        });

        ui.add_space(4.0);
        // ---- Octave + keyboard ----
        draw_keyboard(ui, preview_queue, octave_state, active_notes);

        // ---- Drop hint overlay (while files hover over the window) ----
        if files_hovering {
            let rect = ui.max_rect();
            let painter = ui.painter();
            painter.rect_filled(
                rect,
                0.0,
                egui::Color32::from_rgba_unmultiplied(0, 0, 0, 170),
            );
            painter.rect_stroke(
                rect.shrink(3.0),
                12.0,
                egui::Stroke::new(2.5_f32, AMBER),
                egui::StrokeKind::Inside,
            );
            let msg = if hover_names.is_empty() {
                "音源ファイルをドロップして読み込む".to_string()
            } else {
                format!("ドロップして読み込む: {}", hover_names.join(", "))
            };
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                msg,
                egui::FontId::proportional(20.0),
                TEXT,
            );
        }
    });

    // ---- Numeric input popup (right-click on any control) ----
    if let Some(id) = open_edit {
        if let Some(cur) = get_plain(&params, id, sample) {
            ctx.data_mut(|d| {
                d.insert_temp(edit_id, EditState { id, text: cur });
            });
        }
    }
    let mut edit_open = ctx.data_mut(|d| d.get_temp::<EditState>(edit_id).is_some());
    if edit_open {
        let mut close = false;
        let mut apply = false;
        egui::Window::new("数値を入力")
            .collapsible(false)
            .resizable(false)
            .default_size(egui::vec2(392.0, 452.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                let mut st = ctx.data_mut(|d| d.remove_temp::<EditState>(edit_id)).unwrap_or_default();
                ui.label(
                    egui::RichText::new(format!("{} [{}]", st.id, unit_of(st.id)))
                        .size(17.0)
                        .color(TEXT),
                );
                ui.add_space(8.0);
                // Keyboard typing and the on-screen keypad both edit
                // the same text (hosts may not forward keystrokes, so
                // the keypad stays). Enter applies, like OK.
                let resp = ui.add_sized(
                    egui::vec2(ui.available_width(), 52.0),
                    egui::TextEdit::singleline(&mut st.text)
                        .font(egui::FontId::proportional(26.0))
                        .horizontal_align(egui::Align::RIGHT),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    apply = true;
                } else if !resp.has_focus() {
                    // Keep keyboard typing live alongside the keypad:
                    // focus the field on open and after keypad taps.
                    resp.request_focus();
                }
                ui.add_space(10.0);
                let allow_negative = matches!(st.id, "coarse" | "fine" | "volume");
                numeric_keypad(ui, &mut st.text, allow_negative, 16);
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let ok = egui::Button::new(egui::RichText::new("OK").size(19.0).color(TEXT));
                    if ui.add_sized([172.0, 48.0], ok).clicked() {
                        apply = true;
                    }
                    let cancel =
                        egui::Button::new(egui::RichText::new("Cancel").size(19.0).color(TEXT));
                    if ui.add_sized([172.0, 48.0], cancel).clicked() {
                        close = true;
                    }
                });
                if apply {
                    apply_edit(&params, setter, st.id, &st.text, sample);
                    close = true;
                }
                if !close {
                    ctx.data_mut(|d| d.insert_temp(edit_id, st));
                }
            });
        if close {
            edit_open = false;
        }
        let _ = edit_open;
    }
}

#[derive(Clone)]
pub struct BrowserState {
    pub open: bool,
    pub dir: std::path::PathBuf,
    pub path_text: String,
    pub selected: Option<std::path::PathBuf>,
    pub msg: String,
    cached_dir: std::path::PathBuf,
    entries: Vec<(String, bool, std::path::PathBuf)>,
}

impl Default for BrowserState {
    fn default() -> Self {
        let home = std::env::var("USERPROFILE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::path::PathBuf::from("C:\\"));
        Self {
            open: false,
            dir: home.clone(),
            path_text: String::new(),
            selected: None,
            msg: String::new(),
            cached_dir: std::path::PathBuf::new(),
            entries: Vec::new(),
        }
    }
}

fn open_browser(browser: &Arc<Mutex<BrowserState>>, sample: &SharedSample) {
    // Read the sample path first, then take the browser lock briefly, so the
    // two locks are never held in opposite orders by different code paths.
    let start_dir = sample
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|s| std::path::Path::new(&s.path).parent().map(|p| p.to_path_buf()))
        .filter(|p| p.is_dir());
    let mut b = browser.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = start_dir {
        b.dir = parent;
    }
    b.path_text = b.dir.to_string_lossy().into_owned();
    b.msg.clear();
    b.open = true;
}

fn load_path(
    path: &std::path::Path,
    sample: &SharedSample,
    sample_path: &Arc<Mutex<String>>,
    browser: &Arc<Mutex<BrowserState>>,
) {
    match load_sample(path) {
        Ok(data) => {
            *sample_path.lock().unwrap_or_else(|e| e.into_inner()) = data.path.clone();
            *sample.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(data));
            browser.lock().unwrap_or_else(|e| e.into_inner()).open = false;
        }
        Err(e) => {
            browser.lock().unwrap_or_else(|e| e.into_inner()).msg =
                format!("読み込めませんでした: {}", e);
        }
    }
}

fn draw_browser(
    ui: &mut egui::Ui,
    browser: &Arc<Mutex<BrowserState>>,
    sample: &SharedSample,
    sample_path: &Arc<Mutex<String>>,
) {
    // Snapshot the browser state under a brief lock, then draw the whole
    // browser and list the directory WITHOUT holding the lock. Holding a
    // std Mutex across an entire egui frame (including filesystem I/O) froze
    // the DAW when the lock was re-entered or a listing was slow; the state
    // is written back once at the end.
    let mut b = browser
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    // Refresh listing if needed (filesystem I/O, outside any lock)
    if b.cached_dir != b.dir {
        b.entries.clear();
        if let Ok(rd) = std::fs::read_dir(&b.dir) {
            for e in rd.flatten() {
                let path = e.path();
                let name = e.file_name().to_string_lossy().into_owned();
                if path.is_dir() {
                    b.entries.push((name, true, path));
                } else if is_supported_audio(&path) {
                    b.entries.push((name, false, path));
                }
            }
        }
        b.entries
            .sort_by(|a, c| c.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&c.0.to_lowercase())));
        b.cached_dir = b.dir.clone();
    }

    // Actions recorded during drawing, applied after the UI code runs
    let mut act_open: Option<std::path::PathBuf> = None; // file to load
    let mut act_nav: Option<std::path::PathBuf> = None; // dir to navigate
    let mut act_close = false;
    ui.horizontal(|ui| {
        if ui.button("← 戻る").clicked() {
            act_close = true;
        }
        ui.heading(egui::RichText::new("音源ファイルを選択").color(TEXT));
    });
    ui.add_space(4.0);
    // Shortcuts
    ui.horizontal_wrapped(|ui| {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into());
        let shortcuts: Vec<(String, std::path::PathBuf)> = [
            ("デスクトップ", "Desktop"),
            ("ドキュメント", "Documents"),
            ("ダウンロード", "Downloads"),
            ("ミュージック", "Music"),
            ("ユーザー", ""),
        ]
        .iter()
        .map(|(label, sub)| {
            (
                label.to_string(),
                if sub.is_empty() {
                    std::path::PathBuf::from(&home)
                } else {
                    std::path::PathBuf::from(&home).join(sub)
                },
            )
        })
        .collect();
        for (label, dir) in shortcuts {
            if dir.is_dir() && ui.button(label).clicked() {
                act_nav = Some(dir);
            }
        }
        for letter in b'C'..=b'Z' {
            let root = format!("{}:\\", letter as char);
            let p = std::path::PathBuf::from(&root);
            if p.is_dir() && ui.button(root).clicked() {
                act_nav = Some(p);
            }
        }
    });
    ui.add_space(4.0);
    // Path bar: type or paste a full path (file = load, folder = navigate)
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("パス:").color(TEXT));
        let resp = ui.add(
            egui::TextEdit::singleline(&mut b.path_text)
                .desired_width(ui.available_width() - 90.0),
        );
        let go = ui.button("開く").clicked()
            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        if go {
            let p = std::path::PathBuf::from(b.path_text.trim().trim_matches('"'));
            if p.is_file() {
                act_open = Some(p);
            } else if p.is_dir() {
                act_nav = Some(p);
            } else {
                b.msg = "そのパスが見つかりません".to_string();
            }
        }
    });
    if !b.msg.is_empty() {
        ui.label(egui::RichText::new(b.msg.clone()).color(egui::Color32::from_rgb(255, 120, 120)));
    }
    ui.separator();
    ui.label(
        egui::RichText::new(format!("現在のフォルダ: {}", b.dir.to_string_lossy())).color(TAB),
    );
    if let Some(parent) = b.dir.parent().map(|p| p.to_path_buf()) {
        if ui.button("⬆ 上のフォルダへ").clicked() {
            act_nav = Some(parent);
        }
    }
    let entries = b.entries.clone();
    let selected = b.selected.clone();
    egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
        for (name, is_dir, path) in &entries {
            let is_sel = selected.as_ref() == Some(path);
            let label = if *is_dir {
                format!("📁 {}/", name)
            } else {
                format!("♪ {}", name)
            };
            let resp = ui.selectable_label(is_sel, egui::RichText::new(label).color(TEXT));
            if resp.clicked() {
                b.selected = Some(path.clone());
            }
            if resp.double_clicked() {
                if *is_dir {
                    act_nav = Some(path.clone());
                } else {
                    act_open = Some(path.clone());
                }
            }
        }
        if entries.is_empty() {
            ui.label(egui::RichText::new("（対応する音源ファイルがありません）").color(TAB));
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        let can_open = b.selected.as_ref().map(|p| p.is_file()).unwrap_or(false);
        if ui
            .add_enabled(can_open, egui::Button::new("選択したファイルを開く"))
            .clicked()
        {
            act_open = b.selected.clone();
        }
        if ui.button("Cancel").clicked() {
            act_close = true;
        }
        ui.label(
            egui::RichText::new("ファイルをダブルクリックでも開けます").color(TAB),
        );
    });

    // Apply recorded actions to the local copy, then write it back once.
    if act_close {
        b.open = false;
    }
    if let Some(dir) = act_nav {
        b.dir = dir;
        b.path_text = b.dir.to_string_lossy().into_owned();
        b.selected = None;
        b.msg.clear();
    }
    {
        let mut shared = browser.lock().unwrap_or_else(|e| e.into_inner());
        *shared = b;
    }
    if let Some(file) = act_open {
        load_path(&file, sample, sample_path, browser);
    }
}

// ---------------------------------------------------------------------------
// TRIM / LOOP range dragging, matched to the decoded GarageBand 2.1.1
// MAUIResizeHandleView behaviour (UIモーション解読_TRIM_LOOP端_2026-12-19):
// relative 1:1 drag (the edge moves by the pointer's travel from the
// grab point, never jumps to the pointer), band hit-testing inside the
// range frame with right-edge priority, body drag moves the whole
// range, minimum lengths 2.5% of the file (region) / 5.4% of the region
// (loop) with only the grabbed edge stopping, and a 0.5 s long-press
// that zooms the waveform x3 around the grabbed edge over a 0.75 s
// animation (sensitivity 1/3 while zoomed), animating back on release.
// The band width / too-small threshold live in an asset dictionary in
// the original and could not be read; 28 px / 16 px are chosen here
// (the band is drawn as a strip so look and hit area match).
// ---------------------------------------------------------------------------
const MIN_REGION_LEN: f32 = 0.025;
const MIN_LOOP_FRAC: f32 = 0.054;
const LONG_PRESS_SECS: f64 = 0.5;
const LONG_PRESS_STILL_PX: f32 = 8.0;
const ZOOM_MAG: f32 = 3.0;
const ZOOM_ANIM_SECS: f64 = 0.75;
const HANDLE_BAND_PX: f32 = 20.0;
const HANDLE_MIN_PX: f32 = 16.0;

/// State of an in-progress TRIM/LOOP range press. Handle ids follow the
/// original: 0 = left edge, 1 = right edge, 4 = body (whole range).
#[derive(Clone, Copy, Default)]
struct RangeDragState {
    handle: u8,
    press_time: f64,
    press_pos: egui::Pos2,
    /// Pointer moved beyond the stillness tolerance before the
    /// long-press fired: this press stays a normal drag.
    moved: bool,
    /// Long-press fired: x3 zoom is animating in / active.
    zoom: bool,
    zoom_time: f64,
    /// Range values the current drag segment is relative to (rebased
    /// when the zoom fires, so the edge does not jump).
    start_a: f32,
    start_b: f32,
    /// Loop range at press time (TRIM only: the original re-clamps the
    /// loop against the region from the drag-start loop values).
    old_loop: (f32, f32),
    /// Ratio kept fixed on screen during the zoom, and its screen
    /// fraction across the waveform.
    anchor_ratio: f32,
    anchor_frac: f32,
    /// Released while zoomed: the view is animating back.
    releasing: bool,
    release_time: f64,
    release_view: (f32, f32),
}

/// Band hit-test inside the range frame [xa, xb], original priority:
/// right edge, then left edge, then body. A range narrower than
/// HANDLE_MIN_PX is body-only. Outside the frame: no grab.
fn pick_range_handle(p: egui::Pos2, inner: egui::Rect, xa: f32, xb: f32) -> Option<u8> {
    if !inner.contains(p) || p.x < xa || p.x > xb {
        return None;
    }
    if xb - xa < HANDLE_MIN_PX {
        return Some(4);
    }
    if p.x >= xb - HANDLE_BAND_PX {
        Some(1)
    } else if p.x < xa + HANDLE_BAND_PX {
        Some(0)
    } else {
        Some(4)
    }
}


/// Draw the range frame handles the original way: no circle glyphs,
/// the left/right edges of the frame themselves are the handles.
/// The grabbable bands (HANDLE_BAND_PX inside each edge, matching
/// pick_range_handle) are shown as translucent strips with a solid
/// edge line and grip ticks; the grabbed band switches to the
/// active (amber, brighter) look, like the original's active
/// handle image swap.
fn draw_range_handles(
    painter: &egui::Painter,
    inner: egui::Rect,
    xa: f32,
    xb: f32,
    col: egui::Color32,
    active: Option<u8>,
) {
    let xa = xa.clamp(inner.left(), inner.right());
    let xb = xb.clamp(inner.left(), inner.right());
    if xb <= xa {
        return;
    }
    // Frame outline.
    painter.rect_stroke(
        egui::Rect::from_min_max(egui::pos2(xa, inner.top()), egui::pos2(xb, inner.bottom())),
        0.0,
        egui::Stroke::new(1.5_f32, col),
        egui::StrokeKind::Inside,
    );
    let band = HANDLE_BAND_PX.min((xb - xa) / 2.0);
    for (id, bx0, bx1, edge_x) in [
        (0u8, xa, xa + band, xa),
        (1u8, xb - band, xb, xb),
    ] {
        let is_active = active == Some(id);
        let fill = if is_active {
            egui::Color32::from_rgba_unmultiplied(255, 159, 10, 110)
        } else {
            egui::Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 55)
        };
        painter.rect_filled(
            egui::Rect::from_min_max(egui::pos2(bx0, inner.top()), egui::pos2(bx1, inner.bottom())),
            0.0,
            fill,
        );
        // Solid edge line.
        painter.line_segment(
            [egui::pos2(edge_x, inner.top()), egui::pos2(edge_x, inner.bottom())],
            egui::Stroke::new(if is_active { 3.5_f32 } else { 2.5_f32 }, if is_active { AMBER } else { col }),
        );
        // Grip ticks in the middle of the band.
        let cx = (bx0 + bx1) / 2.0;
        let cy = inner.center().y;
        let tick_col = if is_active { AMBER } else { col };
        for dx in [-4.0_f32, 0.0, 4.0] {
            painter.line_segment(
                [egui::pos2(cx + dx, cy - 14.0), egui::pos2(cx + dx, cy + 14.0)],
                egui::Stroke::new(2.0_f32, tick_col),
            );
        }
    }
}

fn ease_in_out(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The displayed ratio window for this frame: the base window, zoomed
/// x3 around the anchor while a long-press zoom is active, easing over
/// ZOOM_ANIM_SECS in both directions (UIView's default curve).
fn range_view(
    st: Option<&RangeDragState>,
    base: (f32, f32),
    now: f64,
) -> (f32, f32) {
    let Some(st) = st else { return base };
    if st.releasing {
        let t = ease_in_out(((now - st.release_time) / ZOOM_ANIM_SECS) as f32);
        return (
            st.release_view.0 + (base.0 - st.release_view.0) * t,
            st.release_view.1 + (base.1 - st.release_view.1) * t,
        );
    }
    if !st.zoom {
        return base;
    }
    let width = (base.1 - base.0) / ZOOM_MAG;
    let target = (
        st.anchor_ratio - st.anchor_frac * width,
        st.anchor_ratio + (1.0 - st.anchor_frac) * width,
    );
    let t = ease_in_out(((now - st.zoom_time) / ZOOM_ANIM_SECS) as f32);
    (
        base.0 + (target.0 - base.0) * t,
        base.1 + (target.1 - base.1) * t,
    )
}

/// One drag step: relative 1:1 from the grab point (integer-pixel
/// travel, as the original truncates frame coordinates), clamped to
/// [lo, hi] with the minimum length; only the grabbed edge stops, the
/// body keeps its length. `view_span` is the currently displayed ratio
/// span, so sensitivity falls to 1/3 as the zoom completes.
fn range_drag_values(
    st: &RangeDragState,
    p: egui::Pos2,
    inner_width: f32,
    view_span: f32,
    lo: f32,
    hi: f32,
    min_len: f32,
) -> (f32, f32) {
    let delta = (p.x - st.press_pos.x).trunc() / inner_width * view_span;
    // A range loaded from an older project (or set numerically) can be
    // shorter than the original minimum; capping the minimum at the
    // current length stops the grabbed edge jumping outward to reach
    // the minimum on the first drag frame. It can still only grow.
    let min_len = min_len.min((st.start_b - st.start_a).max(0.0));
    match st.handle {
        0 => (
            (st.start_a + delta).clamp(lo, (st.start_b - min_len).max(lo)),
            st.start_b,
        ),
        1 => (
            st.start_a,
            (st.start_b + delta).clamp((st.start_a + min_len).min(hi), hi),
        ),
        _ => {
            let len = st.start_b - st.start_a;
            if len >= hi - lo {
                (lo, hi)
            } else {
                let a = (st.start_a + delta).clamp(lo, hi - len);
                (a, a + len)
            }
        }
    }
}

/// Shared press/drag/release handling for the TRIM and LOOP waveforms.
/// Returns the new (a, b) while dragging. `base` is the unzoomed
/// displayed window, `view` the current one, `bounds`/`min_len` the
/// clamp rules, `old_loop` is only used by TRIM's loop re-clamp.
#[allow(clippy::too_many_arguments)]
fn range_drag_step(
    ui: &egui::Ui,
    response: &egui::Response,
    state_id: egui::Id,
    down_id: egui::Id,
    inner: egui::Rect,
    base: (f32, f32),
    view: (f32, f32),
    a: f32,
    b: f32,
    bounds: (f32, f32),
    min_len: f32,
    old_loop: (f32, f32),
) -> Option<(f32, f32)> {
    let now = ui.ctx().input(|i| i.time);
    let was_down: bool = ui.data_mut(|d| d.get_temp(down_id)).unwrap_or(false);
    let down = response.is_pointer_button_down_on()
        && ui.ctx().input(|i| i.pointer.primary_down());
    let x_of = |ratio: f32| {
        inner.left() + (ratio - view.0) / (view.1 - view.0) * inner.width()
    };
    let mut result = None;
    if down && !was_down {
        if let Some(p) = response.interact_pointer_pos() {
            if let Some(h) = pick_range_handle(p, inner, x_of(a), x_of(b)) {
                let anchor_ratio = match h {
                    0 => a,
                    1 => b,
                    _ => view.0 + (p.x - inner.left()) / inner.width() * (view.1 - view.0),
                };
                ui.data_mut(|d| {
                    d.insert_temp(
                        state_id,
                        RangeDragState {
                            handle: h,
                            press_time: now,
                            press_pos: p,
                            moved: false,
                            zoom: false,
                            zoom_time: 0.0,
                            start_a: a,
                            start_b: b,
                            old_loop,
                            anchor_ratio,
                            anchor_frac: (anchor_ratio - base.0) / (base.1 - base.0),
                            releasing: false,
                            release_time: 0.0,
                            release_view: base,
                        },
                    )
                });
            } else {
                // Press outside the frame cancels any zoom-out.
                ui.data_mut(|d| d.remove_temp::<RangeDragState>(state_id));
            }
        }
    } else if down {
        if let (Some(p), Some(mut st)) = (
            response.interact_pointer_pos(),
            ui.data_mut(|d| d.get_temp::<RangeDragState>(state_id)),
        ) {
            if !st.releasing {
                if !st.zoom {
                    if p.distance(st.press_pos) > LONG_PRESS_STILL_PX {
                        st.moved = true;
                    }
                    if !st.moved && now - st.press_time >= LONG_PRESS_SECS {
                        // Long-press fired: zoom x3 around the grabbed
                        // edge, rebasing the drag so nothing jumps.
                        st.zoom = true;
                        st.zoom_time = now;
                        st.press_pos = p;
                        st.start_a = a;
                        st.start_b = b;
                        st.anchor_ratio = match st.handle {
                            0 => a,
                            1 => b,
                            _ => st.anchor_ratio,
                        };
                        st.anchor_frac =
                            (st.anchor_ratio - base.0) / (base.1 - base.0);
                    }
                }
                result = Some(range_drag_values(
                    &st,
                    p,
                    inner.width(),
                    view.1 - view.0,
                    bounds.0,
                    bounds.1,
                    min_len,
                ));
                ui.data_mut(|d| d.insert_temp(state_id, st));
            }
        }
    }
    if !down && was_down {
        if let Some(mut st) = ui.data_mut(|d| d.get_temp::<RangeDragState>(state_id)) {
            if st.zoom && !st.releasing {
                // Animate the zoom back out over ZOOM_ANIM_SECS.
                st.releasing = true;
                st.release_time = now;
                st.release_view = view;
                ui.data_mut(|d| d.insert_temp(state_id, st));
            } else if !st.releasing {
                ui.data_mut(|d| d.remove_temp::<RangeDragState>(state_id));
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(down_id, down));
    // Time-based motion (long-press, zoom animation) needs frames
    // even while the pointer is still.
    if ui
        .data_mut(|d| d.get_temp::<RangeDragState>(state_id))
        .is_some()
    {
        ui.ctx().request_repaint();
    }
    result
}

// ---------------------------------------------------------------------------
// TRIM view: waveform + region handles only. The loop lives on its own
// LOOP screen (draw_loop below), exactly as in the v1.5.0-era design.
// ---------------------------------------------------------------------------
fn draw_trim(
    ui: &mut egui::Ui,
    params: &SamplerParams,
    setter: &ParamSetter,
    sample: &SharedSample,
    open_edit: &mut Option<&'static str>,
    playhead: &Arc<std::sync::atomic::AtomicU32>,
) {
    let snapshot = sample.read().unwrap_or_else(|e| e.into_inner()).clone();
    let rs = params.region_start.value();
    let re = params.region_end.value();
    // Playback position (file ratio, -1 = silent), published per audio
    // block by the newest sounding voice.
    let ph = f32::from_bits(playhead.load(std::sync::atomic::Ordering::Relaxed));

    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("リージョン（使う範囲）は青ハンドルで調整。ループは LOOP 画面で設定します").color(TAB),
        );
    });
    ui.add_space(4.0);

    // Waveform height reduced 250 -> 196 in v2.1.3 to make room for
    // the Fade In / Fade Out slider row below it, keeping the whole
    // TRIM view inside the fixed VIEW_AREA_HEIGHT (keyboard position
    // unchanged in every view).
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 196.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, PANEL);
    // Frame brightened + thickened in v2.1.2 (see BORDER): the TRIM
    // panel's outline was assimilating into the black background.
    painter.rect_stroke(rect, 10.0, egui::Stroke::new(2.0_f32, BORDER), egui::StrokeKind::Inside);
    // Darker flat inset where the waveform itself is drawn.
    painter.rect_filled(rect.shrink(8.0), 8.0, INSET);

    let inner = rect.shrink(14.0);
    // The display window is the whole file, zoomed x3 around the
    // grabbed edge while a long-press zoom is active (decoded 2.1.1
    // behaviour; see RangeDragState).
    let td_id = egui::Id::new("trim-drag-state");
    let now = ui.ctx().input(|i| i.time);
    let mut td: Option<RangeDragState> = ui.data_mut(|d| d.get_temp(td_id));
    if td.map(|st| st.releasing && now - st.release_time >= ZOOM_ANIM_SECS).unwrap_or(false) {
        ui.data_mut(|d| d.remove_temp::<RangeDragState>(td_id));
        td = None;
    }
    let base = (0.0f32, 1.0f32);
    let view = range_view(td.as_ref(), base, now);
    let span = view.1 - view.0;
    let x_of = |ratio: f32| inner.left() + (ratio - view.0) / span * inner.width();

    if let Some(s) = &snapshot {
        // Shade outside the region
        for (a, b) in [
            (inner.left(), x_of(rs).clamp(inner.left(), inner.right())),
            (x_of(re).clamp(inner.left(), inner.right()), inner.right()),
        ] {
            if b > a {
                painter.rect_filled(
                    egui::Rect::from_min_max(egui::pos2(a, inner.top()), egui::pos2(b, inner.bottom())),
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                );
            }
        }
        // Region frame (v2.1.2): the selected TRIM range itself gets an
        // explicit bright-blue outline — vertical lines at the region
        // start/end plus top/bottom edges between them, and a faint
        // blue tint inside — so the range reads as a distinct area
        // instead of blending into the panel/background. Drawn under
        // the waveform peaks so the waveform stays on top.
        {
            let rx0 = x_of(rs).clamp(inner.left(), inner.right());
            let rx1 = x_of(re).clamp(inner.left(), inner.right());
            if rx1 > rx0 {
                let region_rect = egui::Rect::from_min_max(
                    egui::pos2(rx0, inner.top()),
                    egui::pos2(rx1, inner.bottom()),
                );
                painter.rect_filled(
                    region_rect,
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(124, 196, 255, 22),
                );
                painter.rect_stroke(
                    region_rect,
                    0.0,
                    egui::Stroke::new(1.5_f32, WAVE_BLUE),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let pv0 = view.0.max(0.0);
        let pv1 = view.1.min(1.0);
        let pw = (((pv1 - pv0) / span * inner.width()).round() as usize).max(1);
        let peaks = peaks_for_range(s, pv0, pv1, pw);
        let mid = inner.center().y;
        let amp = inner.height() * 0.46;
        for (i, (mn, mx)) in peaks.iter().enumerate() {
            let x = x_of(pv0) + i as f32 + 0.5;
            if x < inner.left() || x > inner.right() {
                continue;
            }
            painter.line_segment(
                [egui::pos2(x, mid - mx * amp), egui::pos2(x, mid - mn * amp)],
                egui::Stroke::new(1.0_f32, WAVE_BLUE),
            );
        }
        painter.line_segment(
            [egui::pos2(inner.left(), mid), egui::pos2(inner.right(), mid)],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)),
        );

        // Playhead: a white vertical line (with a small triangle at the
        // top) at the newest voice's current playback position, so a
        // looping note shows where in the waveform it is cycling.
        if ph >= view.0 && ph <= view.1 {
            let px = x_of(ph).clamp(inner.left(), inner.right());
            let col = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 200);
            painter.line_segment(
                [egui::pos2(px, inner.top()), egui::pos2(px, inner.bottom())],
                egui::Stroke::new(2.0_f32, col),
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(px - 5.0, inner.top()),
                    egui::pos2(px + 5.0, inner.top()),
                    egui::pos2(px, inner.top() + 8.0),
                ],
                col,
                egui::Stroke::NONE,
            ));
        }

        // Handles: original style — the frame edges are the handles,
        // grabbable bands shown as strips (no circle glyphs).
        let active_handle: Option<u8> =
            td.filter(|st| !st.releasing).map(|st| st.handle);
        draw_range_handles(&painter, inner, x_of(rs), x_of(re), WAVE_BLUE, active_handle);
        painter.text(
            egui::pos2(inner.left() + 4.0, inner.top() + 10.0),
            egui::Align2::LEFT_CENTER,
            "TRIM",
            egui::FontId::proportional(12.0),
            WAVE_BLUE,
        );

        // Press / drag: decoded 2.1.1 range handling (relative 1:1,
        // band hit-test with right priority, body moves the whole
        // region, minimum length 2.5% of the file, long-press x3
        // zoom). 0=region start, 1=end, 4=body.
        let candidates: [(u8, f32); 2] = [(0, x_of(rs)), (1, x_of(re))];
        if let Some((na, nb)) = range_drag_step(
            ui,
            &response,
            td_id,
            egui::Id::new("trim-down"),
            inner,
            base,
            view,
            rs,
            re,
            (0.0, 1.0),
            MIN_REGION_LEN,
            (
                params.loop_start.value(),
                params.loop_end.value(),
            ),
        ) {
            if na != rs {
                set_norm(setter, &params.region_start, na);
            }
            if nb != re {
                set_norm(setter, &params.region_end, nb);
            }
            if na != rs || nb != re {
                // The original re-clamps the loop against the new
                // region from the drag-start loop values; if what
                // remains is under the minimum loop length (5.4% of
                // the region), the loop resets to the whole region.
                if let Some(st) =
                    ui.data_mut(|d| d.get_temp::<RangeDragState>(td_id))
                {
                    let (mut nls, mut nle) =
                        (st.old_loop.0.max(na), st.old_loop.1.min(nb));
                    if nle - nls < MIN_LOOP_FRAC * (nb - na) {
                        nls = na;
                        nle = nb;
                    }
                    if nls != params.loop_start.value() {
                        set_norm(setter, &params.loop_start, nls);
                    }
                    if nle != params.loop_end.value() {
                        set_norm(setter, &params.loop_end, nle);
                    }
                }
            }
        }
        if response.secondary_clicked() {
            if let Some(p) = response.interact_pointer_pos() {
                let mut best: Option<(u8, f32)> = None;
                for (h, hx) in candidates {
                    let d = (p.x - hx).abs();
                    if d < 30.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                        best = Some((h, d));
                    }
                }
                *open_edit = Some(match best.map(|(h, _)| h) {
                    Some(0) => "region_start",
                    Some(1) => "region_end",
                    _ => {
                        if p.x < rect.center().x {
                            "region_start"
                        } else {
                            "region_end"
                        }
                    }
                });
            }
        }
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "音源をドロップ / ファイル名をクリックして選択",
            egui::FontId::proportional(15.0),
            TAB,
        );
    }

    // ---- Region fades (v2.1.3, by request) ----
    // Same drawn-slider design as the TUNE bars, two side by side.
    // TRIM is the screen that owns the region, so the fades that act
    // on the region's start/end live here. Right-click opens the
    // numeric popup, like every other control.
    ui.add_space(6.0);
    ui.columns(2, |cols| {
        let (nv, r, _) = drawn_slider(
            &mut cols[0],
            "Fade In",
            format!("{:.0} ms", params.fade_in.value()),
            params.fade_in.value() / 1000.0,
            false,
            12.0,
        );
        if let Some(n) = nv {
            set_val(setter, &params.fade_in, (n * 1000.0).clamp(0.0, 1000.0));
        }
        if r {
            *open_edit = Some("fade_in");
        }
        let (nv, r, _) = drawn_slider(
            &mut cols[1],
            "Fade Out",
            format!("{:.0} ms", params.fade_out.value()),
            params.fade_out.value() / 1000.0,
            false,
            12.0,
        );
        if let Some(n) = nv {
            set_val(setter, &params.fade_out, (n * 1000.0).clamp(0.0, 1000.0));
        }
        if r {
            *open_edit = Some("fade_out");
        }
    });

    // Under-wave info row (common readout format, all views)
    ui.add_space(6.0);
    if let Some(s) = &snapshot {
        let dur = s.frames.len() as f32 / s.sample_rate;
        readout_row(
            ui,
            &[
                (
                    "リージョン",
                    format!(
                        "{:.3} 秒 〜 {:.3} 秒（長さ {:.3} 秒）",
                        rs * dur,
                        re * dur,
                        (re - rs).abs() * dur
                    ),
                ),
                ("全体", format!("{:.2} 秒 / {:.0} Hz", dur, s.sample_rate)),
            ],
        );
    }
}


// ---------------------------------------------------------------------------
// LOOP view: a separate screen for the loop, as in the v1.5.0-era design.
// Shows ONLY the region's range (the main screen's chosen range) with a
// yellow waveform; the loop start/end handles shrink inside the region.
// The loop ON/OFF toggle lives here; switching to other views never
// changes the loop state.
// ---------------------------------------------------------------------------
/// Render the loop synth and write it as WAV next to the loaded
/// sample file (or the home folder). The filename is always
/// `<name>_NNN.wav` with the first free number, and the file is
/// created with create_new, so an existing file is never
/// overwritten. Returns a status line for the UI.
static EXPORT_PENDING: std::sync::Mutex<
    Option<std::sync::mpsc::Receiver<String>>,
> = std::sync::Mutex::new(None);

fn export_pending() -> Option<std::sync::mpsc::Receiver<String>> {
    // Take-and-put-back is avoided by peeking through try_recv in the
    // caller via a clone of the channel end is not possible, so the
    // receiver is moved out and restored by the caller when pending.
    EXPORT_PENDING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn set_export_pending(rx: std::sync::mpsc::Receiver<String>) {
    *EXPORT_PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(rx);
}

fn export_is_pending() -> bool {
    EXPORT_PENDING.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

fn clear_export_pending() {
    *EXPORT_PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn export_wav(
    params: &ExportSettings,
    snapshot: &Option<Arc<SampleData>>,
    sample_path: &Arc<Mutex<String>>,
    name: &str,
    secs: f64,
    one_loop: bool,
) -> String {
    let s = match snapshot {
        Some(s) => s,
        None => return "音源が読み込まれていません".to_string(),
    };
    // Strip path separators and characters Windows forbids in names.
    let base: String = name
        .trim()
        .chars()
        .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
        .collect();
    let base = if base.trim().is_empty() { "synth".to_string() } else { base };
    let dir = {
        let p = sample_path.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let d = std::path::Path::new(&p)
            .parent()
            .filter(|d| d.is_dir())
            .map(|d| d.to_path_buf());
        d.unwrap_or_else(|| {
            std::path::PathBuf::from(
                std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into()),
            )
        })
    };
    // First free sequential name as the dialog's initial filename.
    let mut initial = format!("{}_001.wav", base);
    for n in 1..=9999u32 {
        let cand = format!("{}_{:03}.wav", base, n);
        if !dir.join(&cand).exists() {
            initial = cand;
            break;
        }
    }
    let chosen = rfd::FileDialog::new()
        .set_title("WAV出力")
        .set_directory(&dir)
        .set_file_name(&initial)
        .add_filter("WAV", &["wav"])
        .save_file();
    let mut path = match chosen {
        Some(p) => p,
        None => return "キャンセルしました".to_string(),
    };
    if path.extension().map(|e| e.to_ascii_lowercase()) != Some(std::ffi::OsString::from("wav")) {
        path.set_extension("wav");
    }
    let eff_secs = if one_loop {
        // One loop cycle at the current tune (region length when the
        // loop is off).
        let len = s.frames.len() as f64;
        let frac = |v: f32| (v as f64 * len).clamp(0.0, len);
        let (rs, re) = (frac(params.region_start), frac(params.region_end));
        let (ls, le) = if params.loop_enabled {
            (
                frac(params.loop_start).clamp(rs, re),
                frac(params.loop_end).clamp(rs, re),
            )
        } else {
            (rs, re)
        };
        let frames_len = if le - ls < 1.0 { (re - rs).max(1.0) } else { le - ls };
        let tune = 2f64.powf(
            (params.coarse_tune as f64 + params.fine_tune as f64 / 100.0)
                / 12.0,
        );
        (frames_len / tune.max(0.001)) / s.sample_rate as f64
    } else {
        secs
    };
    let frames = render_export(params, s, eff_secs, one_loop);
    // Never overwrite: if the chosen name exists, bump the number.
    if path.exists() {
        let stem = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let parent = path.parent().map(|d| d.to_path_buf()).unwrap_or(dir.clone());
        let mut found = None;
        for n in 1..=9999u32 {
            let cand = parent.join(format!("{}_{:03}.wav", stem, n));
            if !cand.exists() {
                found = Some(cand);
                break;
            }
        }
        match found {
            Some(c) => path = c,
            None => return "連番が上限に達しました".to_string(),
        }
    }
    match write_wav_new(&path, &frames, s.sample_rate) {
        Ok(()) => format!(
            "出力しました: {}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ),
        Err(e) => format!("出力できませんでした: {}", e),
    }
}

fn draw_loop(
    ui: &mut egui::Ui,
    params: &SamplerParams,
    setter: &ParamSetter,
    sample: &SharedSample,
    sample_path: &Arc<Mutex<String>>,
    open_edit: &mut Option<&'static str>,
    playhead: &Arc<std::sync::atomic::AtomicU32>,
) {
    let snapshot = sample.read().unwrap_or_else(|e| e.into_inner()).clone();
    let rs = params.region_start.value();
    let re = params.region_end.value();
    let ls = params.loop_start.value();
    let le = params.loop_end.value();
    let loop_on = params.loop_enabled.value();
    let ph = f32::from_bits(playhead.load(std::sync::atomic::Ordering::Relaxed));

    // ---- Loop ON/OFF toggle ----
    ui.horizontal(|ui| {
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(120.0, 26.0), egui::Sense::click());
        let painter = ui.painter_at(rect);
        // Pressed state: immediate darkening like the original
        // UIButton highlighted state (no animation); the toggle
        // itself still fires on release, every click.
        let fill = if resp.is_pointer_button_down_on() {
            egui::Color32::from_rgb(8, 10, 13)
        } else {
            PILL
        };
        painter.rect_filled(rect, 6.0, fill);
        painter.rect_stroke(
            rect,
            6.0,
            egui::Stroke::new(1.5_f32, if loop_on { AMBER } else { BORDER }),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            if loop_on { "LOOP ON" } else { "LOOP OFF" },
            egui::FontId::proportional(14.0),
            if loop_on { AMBER } else { TAB },
        );
        if resp.clicked() {
            let on = !loop_on;
            setter.begin_set_parameter(&params.loop_enabled);
            setter.set_parameter(&params.loop_enabled, on);
            setter.end_set_parameter(&params.loop_enabled);
            if on {
                // Keep the loop inside the region (the engine clamps loop
                // points against the zone): if it sticks out, reset it to
                // the region.
                let (mut nls, mut nle) = (ls.max(rs), le.min(re));
                if nle - nls < MIN_LOOP_FRAC * (re - rs) {
                    nls = rs;
                    nle = re;
                }
                if nls != ls {
                    set_norm(setter, &params.loop_start, nls);
                }
                if nle != le {
                    set_norm(setter, &params.loop_end, nle);
                }
            }
        }
        ui.label(
            egui::RichText::new("表示はメイン画面で選んだリージョンの範囲だけ。ループは黄ハンドルで縮めます（ハンドルを長押しすると拡大して細かく調整できます）").color(TAB),
        );
    });
    ui.add_space(4.0);

    // ---- Loop crossfade length (v2.0.2: user-adjustable, 0..50 ms) ----
    ui.horizontal(|ui| {
        ui.set_width(520.0);
        let (nv, r, _) = drawn_slider(
            ui,
            "クロスフェード",
            format!("{:.1} ms", params.loop_xfade.value()),
            params.loop_xfade.value() / 50.0,
            false,
            12.0,
        );
        if let Some(n) = nv {
            set_val(setter, &params.loop_xfade, (n * 50.0).clamp(0.0, 50.0));
        }
        if r {
            *open_edit = Some("loop_xfade");
        }
        ui.label(egui::RichText::new("0 ms でクロスフェードなし（ハードループ）").color(TAB));
    });
    ui.add_space(4.0);

    // Poll a running export (it runs on its own thread; see
    // ExportSettings for why the save dialog must not open here).
    if let Some(rx) = export_pending() {
        match rx.try_recv() {
            Ok(status) => {
                clear_export_pending();
                ui.data_mut(|d| d.insert_temp(egui::Id::new("export-status"), status));
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                set_export_pending(rx);
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(100));
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                clear_export_pending();
            }
        }
    }

    // ---- WAV export: button opens a dialog (keeps LOOP view tidy) ----
    ui.horizontal(|ui| {
        let can = snapshot.is_some() && !export_is_pending();
        // Right-aligned: use the empty right margin of the LOOP view.
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.add_enabled(can, egui::Button::new("WAV出力")).clicked() {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("export-open"), true));
        }
        if let Some(st) = ui.data_mut(|d| d.get_temp::<String>(egui::Id::new("export-status"))) {
            ui.label(egui::RichText::new(st).color(TAB));
        }
        });
    });
    ui.add_space(4.0);
    if ui.data_mut(|d| d.get_temp::<bool>(egui::Id::new("export-open"))).unwrap_or(false) {
        let mut open = true;
        egui::Window::new("WAV出力")
            .collapsible(false)
            .resizable(false)
            .default_size(egui::vec2(392.0, 452.0))
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ui.ctx(), |ui| {
                let name_id = egui::Id::new("export-name");
                let secs_id = egui::Id::new("export-secs");
                let one_id = egui::Id::new("export-one-loop");
                let mut name: String = ui
                    .data_mut(|d| d.get_temp::<String>(name_id))
                    .unwrap_or_else(|| "synth".to_string());
                let mut secs: f64 =
                    ui.data_mut(|d| d.get_temp::<f64>(secs_id)).unwrap_or(5.0);
                let mut one_loop: bool =
                    ui.data_mut(|d| d.get_temp::<bool>(one_id)).unwrap_or(false);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("名前").color(TEXT));
                    ui.add(egui::TextEdit::singleline(&mut name).desired_width(220.0));
                });
                ui.add_space(6.0);
                // Seconds: typed on the keyboard or tapped on the
                // on-screen keypad below (hosts may not forward keys).
                let secs_text_id = egui::Id::new("export-secs-text");
                let mut secs_text: String = ui
                    .data_mut(|d| d.get_temp::<String>(secs_text_id))
                    .unwrap_or_else(|| format!("{}", secs));
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("長さ").color(TEXT));
                    ui.add_enabled(
                        !one_loop,
                        egui::TextEdit::singleline(&mut secs_text).desired_width(80.0),
                    );
                    ui.label(egui::RichText::new("秒").color(TEXT));
                    ui.checkbox(&mut one_loop, "ループ1回分");
                });
                if !one_loop {
                    ui.add_space(4.0);
                    numeric_keypad(ui, &mut secs_text, false, 8);
                }
                if let Ok(v) = secs_text.parse::<f64>() {
                    if v.is_finite() {
                        secs = v.clamp(0.1, 600.0);
                    }
                }
                ui.data_mut(|d| d.insert_temp(secs_text_id, secs_text));
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(
                        "保存ダイアログが開きます。既存ファイルは上書きせず連番で保存します。",
                    )
                    .color(TAB),
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("出力").clicked() {
                        let settings = ExportSettings::from_params(params);
                        let snapshot2 = snapshot.clone();
                        let path2 = sample_path.clone();
                        let name2 = name.clone();
                        let (tx, rx) = std::sync::mpsc::channel::<String>();
                        set_export_pending(rx);
                        std::thread::spawn(move || {
                            let status = export_wav(
                                &settings, &snapshot2, &path2, &name2, secs, one_loop,
                            );
                            let _ = tx.send(status);
                        });
                        ui.data_mut(|d| {
                            d.insert_temp(
                                egui::Id::new("export-status"),
                                "保存先を選択中…".to_string(),
                            )
                        });
                        open = false;
                    }
                    if ui.button("Cancel").clicked() {
                        open = false;
                    }
                });
                ui.data_mut(|d| d.insert_temp(name_id, name));
                ui.data_mut(|d| d.insert_temp(secs_id, secs));
                ui.data_mut(|d| d.insert_temp(one_id, one_loop));
            });
        if !open {
            ui.data_mut(|d| d.insert_temp(egui::Id::new("export-open"), false));
        }
    }

    // Height reduced from 250 to 204 in v2.1.1 so the whole LOOP view
    // (toggle + crossfade slider + waveform + info row) fits inside the
    // fixed VIEW_AREA_HEIGHT and cannot push the keyboard off-screen.
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 184.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, PANEL);
    painter.rect_stroke(rect, 10.0, egui::Stroke::new(2.0_f32, BORDER), egui::StrokeKind::Inside);
    // Darker flat inset where the waveform itself is drawn.
    painter.rect_filled(rect.shrink(8.0), 8.0, INSET);
    let inner = rect.shrink(14.0);

    if let Some(s) = &snapshot {
        // The display window is exactly the region: [rs, re] of the
        // file, zoomed x3 around the grabbed loop edge while a
        // long-press zoom is active (decoded 2.1.1 behaviour).
        let ld_id = egui::Id::new("loop-drag-state");
        let now = ui.ctx().input(|i| i.time);
        let mut ld: Option<RangeDragState> =
            if loop_on { ui.data_mut(|d| d.get_temp(ld_id)) } else { None };
        if ld.map(|st| st.releasing && now - st.release_time >= ZOOM_ANIM_SECS).unwrap_or(false) {
            ui.data_mut(|d| d.remove_temp::<RangeDragState>(ld_id));
            ld = None;
        }
        let base = (rs, re.max(rs + 0.000_001));
        let view = range_view(ld.as_ref(), base, now);
        let span = view.1 - view.0;
        let x_of = |ratio: f32| inner.left() + (ratio - view.0) / span * inner.width();

        if loop_on {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x_of(ls).clamp(inner.left(), inner.right()), inner.top()),
                    egui::pos2(x_of(le).clamp(inner.left(), inner.right()), inner.bottom()),
                ),
                0.0,
                egui::Color32::from_rgba_unmultiplied(255, 214, 10, 26),
            );
            // Shade outside the loop range, as the original does
            // (frontShading / rearShading).
            for (a, b) in [
                (inner.left(), x_of(ls).clamp(inner.left(), inner.right())),
                (x_of(le).clamp(inner.left(), inner.right()), inner.right()),
            ] {
                if b > a {
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(a, inner.top()),
                            egui::pos2(b, inner.bottom()),
                        ),
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                    );
                }
            }
        }
        // Yellow waveform of the region range only
        let pv0 = view.0.max(rs);
        let pv1 = view.1.min(re);
        let pw = (((pv1 - pv0) / span * inner.width()).round() as usize).max(1);
        let peaks = peaks_for_range(s, pv0, pv1, pw);
        let mid = inner.center().y;
        let amp = inner.height() * 0.46;
        for (i, (mn, mx)) in peaks.iter().enumerate() {
            let x = x_of(pv0) + i as f32 + 0.5;
            if x < inner.left() || x > inner.right() {
                continue;
            }
            painter.line_segment(
                [egui::pos2(x, mid - mx * amp), egui::pos2(x, mid - mn * amp)],
                egui::Stroke::new(1.0_f32, WAVE_YELLOW),
            );
        }
        painter.line_segment(
            [egui::pos2(inner.left(), mid), egui::pos2(inner.right(), mid)],
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgba_unmultiplied(255, 255, 255, 40)),
        );
        // Playhead (same white line as TRIM), shown while the newest
        // voice's position is inside the displayed region — during
        // loop playback it sweeps the loop range repeatedly, so the
        // cycling position is visible at a glance.
        if ph >= view.0 && ph <= view.1 {
            let px = x_of(ph).clamp(inner.left(), inner.right());
            let col = egui::Color32::from_rgba_unmultiplied(255, 255, 255, 200);
            painter.line_segment(
                [egui::pos2(px, inner.top()), egui::pos2(px, inner.bottom())],
                egui::Stroke::new(2.0_f32, col),
            );
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(px - 5.0, inner.top()),
                    egui::pos2(px + 5.0, inner.top()),
                    egui::pos2(px, inner.top() + 8.0),
                ],
                col,
                egui::Stroke::NONE,
            ));
        }
        painter.text(
            egui::pos2(inner.left() + 4.0, inner.top() + 10.0),
            egui::Align2::LEFT_CENTER,
            "LOOP",
            egui::FontId::proportional(12.0),
            WAVE_YELLOW,
        );

        if loop_on {
            let active_handle: Option<u8> =
                ld.filter(|st| !st.releasing).map(|st| st.handle);

            // Loop handles: original style — frame edges with
            // grabbable band strips; grabbed band turns amber
            // (the original swaps to an active handle image).
            draw_range_handles(&painter, inner, x_of(ls), x_of(le), WAVE_YELLOW, active_handle);

            // Press / drag: decoded 2.1.1 range handling (relative
            // 1:1, band hit-test with right priority, body moves the
            // whole loop, minimum length 5.4% of the region, clamped
            // inside the region, long-press x3 zoom).
            // 0=loop start, 1=loop end, 4=body.
            if let Some((na, nb)) = range_drag_step(
                ui,
                &response,
                ld_id,
                egui::Id::new("loop-down"),
                inner,
                base,
                view,
                ls,
                le,
                (rs, re),
                MIN_LOOP_FRAC * (re - rs),
                (ls, le),
            ) {
                if na != ls {
                    set_norm(setter, &params.loop_start, na);
                }
                if nb != le {
                    set_norm(setter, &params.loop_end, nb);
                }
            }
            if response.secondary_clicked() {
                if let Some(p) = response.interact_pointer_pos() {
                    let candidates: [(u8, f32); 2] = [(0, x_of(ls)), (1, x_of(le))];
                    let mut best: Option<(u8, f32)> = None;
                    for (h, hx) in candidates {
                        let d = (p.x - hx).abs();
                        if d < 30.0 && best.map(|(_, bd)| d < bd).unwrap_or(true) {
                            best = Some((h, d));
                        }
                    }
                    *open_edit = Some(match best.map(|(h, _)| h) {
                        Some(0) => "loop_start",
                        Some(1) => "loop_end",
                        _ => {
                            if p.x < rect.center().x {
                                "loop_start"
                            } else {
                                "loop_end"
                            }
                        }
                    });
                }
            }
        }
    } else {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "音源をドロップ / ファイル名をクリックして選択",
            egui::FontId::proportional(15.0),
            TAB,
        );
    }

    // Under-wave info row (common readout format, all views)
    ui.add_space(6.0);
    if let Some(s) = &snapshot {
        let dur = s.frames.len() as f32 / s.sample_rate;
        let loop_text = if loop_on {
            format!(
                "{:.3} 〜 {:.3} 秒（長さ {:.3} 秒）",
                ls * dur,
                le * dur,
                (le - ls).abs() * dur
            )
        } else {
            "OFF".to_string()
        };
        readout_row(
            ui,
            &[
                ("リージョン", format!("{:.3} 秒 〜 {:.3} 秒", rs * dur, re * dur)),
                ("ループ", loop_text),
            ],
        );
    }
}

// ---------------------------------------------------------------------------
// TUNE view: Coarse / Fine knobs, integer -64..=+63, center snap at 0,
// engine normalization written back to the stored pair.
// ---------------------------------------------------------------------------
fn draw_tune(
    ui: &mut egui::Ui,
    params: &SamplerParams,
    setter: &ParamSetter,
    open_edit: &mut Option<&'static str>,
) {
    ui.vertical(|ui| {
        // Knobs (v2.1.9): vertical drag, full range over ~200 px, so
        // one integer step is ~1.6 px of drag.
        ui.set_width(ui.available_width());
        // Two knobs side by side, centred (v2.1.9: knobs instead of
        // sliders by request).
        // norm for value v in -64..=63 is (v + 64) / 127. The rounding
        // alone provides the centre snap: the raw value rounds to 0
        // only when it is within half a step of 0. (v2.1.0 and earlier
        // additionally forced -2..=+2 to 0, which made 0 jump straight
        // to 3 or -3 and made 1, 2, -1 and -2 unreachable by mouse.)
        let to_val = |n: f32| -> i32 { ((n * 127.0).round() as i32 - 64).clamp(-64, 63) };
        let mut coarse_result = (None, false, false);
        let mut fine_result = (None, false, false);
        ui.horizontal(|ui| {
            ui.add_space(((ui.available_width() - 380.0) * 0.5).max(0.0));
            coarse_result = drawn_knob(
                ui,
                "Coarse Tune",
                format!("{:+} st", params.coarse_tune.value()),
                (params.coarse_tune.value() + 64) as f32 / 127.0,
            );
            ui.add_space(20.0);
            fine_result = drawn_knob(
                ui,
                "Fine Tune",
                format!("{:+} cents", params.fine_tune.value()),
                (params.fine_tune.value() + 64) as f32 / 127.0,
            );
        });
        let (nv, r, _st) = coarse_result;
        if let Some(n) = nv {
            let v = to_val(n);
            if v != params.coarse_tune.value() {
                setter.begin_set_parameter(&params.coarse_tune);
                setter.set_parameter(&params.coarse_tune, v);
                setter.end_set_parameter(&params.coarse_tune);
            }
        }
        if r {
            *open_edit = Some("coarse");
        }
        let (nv, r, _st) = fine_result;
        if let Some(n) = nv {
            let v = to_val(n);
            if v != params.fine_tune.value() {
                setter.begin_set_parameter(&params.fine_tune);
                setter.set_parameter(&params.fine_tune, v);
                setter.end_set_parameter(&params.fine_tune);
            }
        }
        if r {
            *open_edit = Some("fine");
        }
        ui.add_space(6.0);
        ui.label(
            egui::RichText::new("範囲は本家と同じ −64〜+63。Fine はセント単位です。")
                .size(READOUT_SIZE)
                .color(TAB),
        );
        // Common readout format, same as the other views. (The knob
        // value texts above use the same size and colours.)
        readout_row(
            ui,
            &[
                ("Coarse", format!("{:+} st", params.coarse_tune.value())),
                ("Fine", format!("{:+} cents", params.fine_tune.value())),
            ],
        );
    });
}

// ---------------------------------------------------------------------------
// SHAPE view: ADSR graph editor, amp envelope only, matching the
// decoded CbAdsrControl behaviour (see
// UIモーション解読_ADSRグラフ_2026-12-19.md):
// - Four points only: start / attack / decay / release. There is no
//   sustain point; the sustain level is the decay point's height, and
//   a fixed-width horizontal segment extends right from it.
// - Horizontal layout: attack section 0.3, decay section 0.3,
//   sustain segment 0.1, release section 0.3 (attack x = 0.3*A,
//   decay x = 0.3 + 0.3*D, sustain end x = 0.7, release x = 0.7 +
//   0.3*R). The margin on every side is half the thumb width.
// - Relative dragging: the grab offset is kept, values move by the
//   pointer travel only (full A/D/R range = 0.3 of the graph width,
//   full sustain range = the graph height), linear, clamped 0..1,
//   no inertia, snapping or rounding. Attack is fixed to the top,
//   release to the bottom, decay moves in both axes (D and S).
// - A point can be grabbed only inside its thumb rectangle; when
//   thumbs overlap the frontmost wins: release > decay > attack.
// - No fill, grid or point labels; 2pt line, immediate tracking
//   with no animation or drag highlight. The numeric readout under
//   the graph is a VST-side addition restored by request, in the
//   readout format common to all views (see readout_row).
// The FILTER envelope display was removed in v2.1.10 by request:
// decoding showed it does not affect the sound in the original's
// default state, so only the amp envelope is shown. The filter
// parameters themselves stay for project compatibility.
// Right-click numeric entry is a VST-side addition and stays:
// right-clicking the attack / decay / release thumb edits that
// parameter, and right-clicking the sustain segment edits Sustain.
// ---------------------------------------------------------------------------

/// State of an in-progress ADSR point drag. Handle ids follow the
/// original point order: 1 = attack, 2 = decay, 3 = release (the
/// start point is fixed and never grabbed).
#[derive(Clone, Copy, Default)]
struct AdsrDragState {
    handle: u8,
    press_pos: egui::Pos2,
    start_a: f32,
    start_d: f32,
    start_s: f32,
    start_r: f32,
}

fn draw_shape(
    ui: &mut egui::Ui,
    params: &SamplerParams,
    setter: &ParamSetter,
    open_edit: &mut Option<&'static str>,
) {
    let (pa, pd, ps, pr) = (
        &params.amp_attack,
        &params.amp_decay,
        &params.amp_sustain,
        &params.amp_release,
    );
    let (a, d, s, r) = (pa.value(), pd.value(), ps.value(), pr.value());

    // Thumb radius; the grab area is the thumb rectangle (2r x 2r)
    // and the graph margin is half the thumb width, as decoded. The
    // thumb image's real size is inside the original's asset catalog
    // and could not be read, so the current drawn size is kept.
    const THUMB_R: f32 = 9.0;

    // Height 292 since v2.1.10 (the AMP/FILTER toggle row is gone).
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width().max(400.0), 292.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 10.0, PANEL);
    painter.rect_stroke(rect, 10.0, egui::Stroke::new(2.0_f32, BORDER), egui::StrokeKind::Inside);
    let inner = rect.shrink(THUMB_R);
    let px = |f: f32| inner.left() + f * inner.width();
    let py = |lv: f32| inner.bottom() - lv.clamp(0.0, 1.0) * inner.height();
    // start / attack / decay / release, plus the sustain segment's
    // right end (not a point).
    let pts: [egui::Pos2; 4] = [
        egui::pos2(px(0.0), py(0.0)),
        egui::pos2(px(0.3 * a), py(1.0)),
        egui::pos2(px(0.3 + 0.3 * d), py(s)),
        egui::pos2(px(0.7 + 0.3 * r), py(0.0)),
    ];
    let sustain_end = egui::pos2(px(0.7), py(s));
    // Curve: start -> attack -> decay -> sustain end -> release.
    let line = egui::Stroke::new(2.0_f32, ENV_COL);
    painter.line_segment([pts[0], pts[1]], line);
    painter.line_segment([pts[1], pts[2]], line);
    painter.line_segment([pts[2], sustain_end], line);
    painter.line_segment([sustain_end, pts[3]], line);
    // Points: start and release are hollow rings (the original's
    // thumb_round_centeronly), attack and decay filled dots
    // (thumb_round). No highlight while dragging, as decoded.
    for (i, pt) in pts.iter().enumerate() {
        if i == 0 || i == 3 {
            painter.circle_filled(*pt, THUMB_R, PANEL);
            painter.circle_stroke(*pt, THUMB_R - 1.0, egui::Stroke::new(2.0_f32, ENV_COL));
        } else {
            painter.circle_filled(*pt, THUMB_R, ENV_COL);
            painter.circle_stroke(*pt, THUMB_R, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(10, 14, 18)));
        }
    }

    // Relative dragging, grab-locked at press time. Only the thumb
    // rectangle can be grabbed; overlaps resolve frontmost-first
    // (release > decay > attack), as decoded.
    let drag_id = egui::Id::new("adsr-drag");
    let down_id = egui::Id::new("adsr-down");
    let was_down: bool = ui.data_mut(|d| d.get_temp(down_id)).unwrap_or(false);
    let down = response.is_pointer_button_down_on()
        && ui.ctx().input(|i| i.pointer.primary_down());
    if down && !was_down {
        if let Some(p) = response.interact_pointer_pos() {
            for h in [3u8, 2, 1] {
                let pt = pts[h as usize];
                if (p.x - pt.x).abs() <= THUMB_R && (p.y - pt.y).abs() <= THUMB_R {
                    let st = AdsrDragState {
                        handle: h,
                        press_pos: p,
                        start_a: a,
                        start_d: d,
                        start_s: s,
                        start_r: r,
                    };
                    ui.data_mut(|data| data.insert_temp(drag_id, st));
                    break;
                }
            }
        }
    } else if down {
        if let (Some(p), Some(st)) = (
            response.interact_pointer_pos(),
            ui.data_mut(|d| d.get_temp::<AdsrDragState>(drag_id)),
        ) {
            // Full A/D/R range is 0.3 of the graph width; full
            // sustain range is the graph height. Clamped 0..1 with
            // no rounding; the start values stay the reference, so
            // returning the pointer into range resumes tracking.
            let dx = (p.x - st.press_pos.x) / (0.3 * inner.width());
            let dy = (st.press_pos.y - p.y) / inner.height();
            match st.handle {
                1 => set_val(setter, pa, (st.start_a + dx).clamp(0.0, 1.0)),
                2 => {
                    set_val(setter, pd, (st.start_d + dx).clamp(0.0, 1.0));
                    set_val(setter, ps, (st.start_s + dy).clamp(0.0, 1.0));
                }
                _ => set_val(setter, pr, (st.start_r + dx).clamp(0.0, 1.0)),
            }
        }
    }
    if !down && was_down {
        ui.data_mut(|d| d.remove_temp::<AdsrDragState>(drag_id));
    }
    ui.data_mut(|d| d.insert_temp(down_id, down));

    // Right-click numeric entry (VST-side addition, kept): the
    // attack / decay / release thumbs edit their parameter, the
    // sustain segment edits Sustain. Nearest target within 30px,
    // with the thumbs checked before the segment so the decay thumb
    // itself stays Decay.
    if response.secondary_clicked() {
        if let Some(p) = response.interact_pointer_pos() {
            let thumb_ids: [(usize, &'static str); 3] = [
                (1, "amp_attack"),
                (2, "amp_decay"),
                (3, "amp_release"),
            ];
            let mut best: Option<(&'static str, f32)> = None;
            for (i, id) in thumb_ids {
                let dd = p.distance(pts[i]);
                if dd < 30.0 && best.map(|(_, bd)| dd < bd).unwrap_or(true) {
                    best = Some((id, dd));
                }
            }
            // Distance to the sustain segment (decay point to its
            // right end), only past the decay thumb.
            if p.x > pts[2].x + THUMB_R {
                let seg_x = p.x.clamp(pts[2].x, sustain_end.x);
                let dd = p.distance(egui::pos2(seg_x, sustain_end.y));
                if dd < 30.0 && best.map(|(_, bd)| dd < bd).unwrap_or(true) {
                    best = Some(("amp_sustain", dd));
                }
            }
            if let Some((id, _)) = best {
                *open_edit = Some(id);
            }
        }
    }

    // Numeric readout under the graph (restored by request; the
    // original has none), in the format common to all views.
    // Times use the decoded law seconds = 10 * x^4, the sustain
    // level is x^2. Graph 292 + this row stays inside the fixed
    // 320 px view area.
    let fmt_time = |v: f32| -> String {
        let secs = 10.0 * v * v * v * v;
        if secs < 1.0 {
            format!("{:.0} ms", secs * 1000.0)
        } else {
            format!("{:.2} 秒", secs)
        }
    };
    ui.add_space(6.0);
    readout_row(
        ui,
        &[
            ("Attack", fmt_time(a)),
            ("Decay", fmt_time(d)),
            ("Sustain", format!("{:.0} %", s * s * 100.0)),
            ("Release", fmt_time(r)),
        ],
    );
}

// ---------------------------------------------------------------------------
// Keyboard: drawn keys (no artwork), clickable octave switching,
// mouse-click playing, held-key visual state shared with the audio
// thread.
// ---------------------------------------------------------------------------
fn draw_keyboard(
    ui: &mut egui::Ui,
    preview_queue: &PreviewQueue,
    octave_state: &Arc<Mutex<i32>>,
    active_notes: &Arc<Vec<std::sync::atomic::AtomicBool>>,
) {
    let octave = *octave_state.lock().unwrap_or_else(|e| e.into_inner());
    ui.horizontal(|ui| {
        // Drawn octave step buttons + value plate (no artwork)
        let oct_btn = |ui: &mut egui::Ui, glyph: &str| -> bool {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::click());
            let painter = ui.painter_at(rect);
            let fill = if resp.is_pointer_button_down_on() {
                egui::Color32::from_rgb(8, 10, 13)
            } else {
                PILL
            };
            painter.rect_filled(rect, 6.0, fill);
            painter.rect_stroke(rect, 6.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(17.0),
                TEXT,
            );
            resp.clicked()
        };
        if oct_btn(ui, "<") {
            *octave_state.lock().unwrap_or_else(|e| e.into_inner()) = (octave - 1).clamp(-3, 3);
        }
        let (vrect, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
        let vp = ui.painter_at(vrect);
        vp.rect_filled(vrect, 6.0, INSET);
        vp.rect_stroke(vrect, 6.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
        vp.text(
            vrect.center(),
            egui::Align2::CENTER_CENTER,
            format!("{}", octave),
            egui::FontId::proportional(15.0),
            TEXT,
        );
        if oct_btn(ui, ">") {
            *octave_state.lock().unwrap_or_else(|e| e.into_inner()) = (octave + 1).clamp(-3, 3);
        }
        ui.label(
            egui::RichText::new("鍵盤をクリックして試奏、オクターブは左右のボタンで変更").color(TAB),
        );
    });
    ui.add_space(4.0);

    let base: i32 = 48 + octave * 12; // C3 at octave 0
    let white_count = 22; // about 3 octaves
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 132.0), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let wk_w = rect.width() / white_count as f32;
    let white_semi = [0, 2, 4, 5, 7, 9, 11];
    let note_at = |pos: egui::Pos2| -> Option<u8> {
        if !rect.contains(pos) {
            return None;
        }
        // Black keys first (upper 62%), matching the drawn rectangle.
        if pos.y < rect.top() + rect.height() * 0.62 {
            for wi in 0..white_count {
                let semi_in_oct = white_semi[wi % 7];
                if [0, 2, 5, 7, 9].contains(&semi_in_oct) {
                    let bx = rect.left() + (wi as f32 + 1.0) * wk_w;
                    if (pos.x - bx).abs() < wk_w * 0.30 {
                        let n = base + (wi / 7) as i32 * 12 + semi_in_oct + 1;
                        if (0..=127).contains(&n) {
                            return Some(n as u8);
                        }
                    }
                }
            }
        }
        let wi = ((pos.x - rect.left()) / wk_w).floor() as usize;
        if wi >= white_count {
            return None;
        }
        let n = base + (wi / 7) as i32 * 12 + white_semi[wi % 7];
        if (0..=127).contains(&n) {
            Some(n as u8)
        } else {
            None
        }
    };
    let press_id = egui::Id::new("kb-note");
    let mouse_note: Option<u8> = ui.data_mut(|d| d.get_temp::<u8>(press_id));
    let note_down = |n: i32| -> bool {
        if !(0..=127).contains(&n) {
            return false;
        }
        mouse_note == Some(n as u8)
            || active_notes
                .get(n as usize)
                .map(|f| f.load(std::sync::atomic::Ordering::Relaxed))
                .unwrap_or(false)
    };
    // Drawn white keys
    for wi in 0..white_count {
        let x = rect.left() + wi as f32 * wk_w;
        let kr = egui::Rect::from_min_max(
            egui::pos2(x, rect.top()),
            egui::pos2(x + wk_w - 1.0, rect.bottom()),
        );
        let wn = base + (wi / 7) as i32 * 12 + white_semi[wi % 7];
        let fill = if note_down(wn) {
            egui::Color32::from_rgb(150, 168, 186)
        } else {
            egui::Color32::from_rgb(208, 214, 221)
        };
        painter.rect_filled(kr, 3.0, fill);
        painter.rect_stroke(kr, 3.0, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(98, 108, 120)), egui::StrokeKind::Inside);
        if white_semi[wi % 7] == 0 {
            painter.text(
                egui::pos2(kr.center().x, rect.bottom() - 10.0),
                egui::Align2::CENTER_CENTER,
                format!("C{}", wn / 12 - 1),
                egui::FontId::proportional(10.0),
                egui::Color32::from_rgb(70, 70, 70),
            );
        }
    }
    // Drawn black keys (outlined so they stay visible on the black theme)
    for wi in 0..white_count {
        let semi_in_oct = white_semi[wi % 7];
        if [0, 2, 5, 7, 9].contains(&semi_in_oct) {
            let bx = rect.left() + (wi as f32 + 1.0) * wk_w;
            let kr = egui::Rect::from_min_max(
                egui::pos2(bx - wk_w * 0.30, rect.top()),
                egui::pos2(bx + wk_w * 0.30, rect.top() + rect.height() * 0.62),
            );
            let bn = base + (wi / 7) as i32 * 12 + semi_in_oct + 1;
            let fill = if note_down(bn) {
                egui::Color32::from_rgb(64, 80, 96)
            } else {
                egui::Color32::from_rgb(15, 18, 22)
            };
            painter.rect_filled(kr, 3.0, fill);
            painter.rect_stroke(kr, 3.0, egui::Stroke::new(1.0_f32, BORDER), egui::StrokeKind::Inside);
        }
    }
    // Interaction: track the pressed preview note in temp data. Plain clicks
    // (press+release without dragging) must also play, so watch pointer
    // down/up transitions instead of egui drag events. Sliding across keys
    // while pressed switches the note, fixed velocity 0.9.
    let down_id = egui::Id::new("kb-down");
    let cur: Option<u8> = ui.data_mut(|d| d.get_temp::<u8>(press_id));
    let was_down: bool = ui.data_mut(|d| d.get_temp::<bool>(down_id)).unwrap_or(false);
    let down = response.is_pointer_button_down_on();
    if down {
        if let Some(p) = response.interact_pointer_pos() {
            if let Some(n) = note_at(p) {
                if cur != Some(n) {
                    if let Some(old) = cur {
                        preview_queue
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((old, 0.0, false));
                    }
                    preview_queue
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push((n, 0.9, true));
                    ui.data_mut(|d| d.insert_temp(press_id, n));
                }
            }
        }
    }
    if !down && was_down {
        if let Some(old) = cur {
            preview_queue.lock().unwrap_or_else(|e| e.into_inner()).push((old, 0.0, false));
            ui.data_mut(|d| d.remove_temp::<u8>(press_id));
        }
    }
    ui.data_mut(|d| d.insert_temp(down_id, down));
}
