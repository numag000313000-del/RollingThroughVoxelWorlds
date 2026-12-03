//! sound_lab: live sound design for the BallRolling D3D12 port.
//!
//! Compiles the game's own DSP / audio modules (src/synth.rs, src/audio.rs, ...) so what you
//! hear here is exactly what the game plays. Tune with the sliders, then
//! "Export Params" / "Export Chords" overwrite src/sound_params.rs / src/chord_data.rs;
//! rebuild the game to ship the result.
//!
//! `sound_lab --export-defaults` rewrites both files from the compiled-in defaults and exits.

#![windows_subsystem = "windows"]

#[macro_use]
#[allow(dead_code)]
#[path = "../../../src/sound_params_schema.rs"]
mod sound_params_schema;

#[allow(dead_code)]
#[path = "../../../src/audio.rs"]
mod audio;
#[allow(dead_code)]
#[path = "../../../src/chord_data.rs"]
mod chord_data;
#[allow(dead_code)]
#[path = "../../../src/sound_params.rs"]
mod sound_params;
#[allow(dead_code)]
#[path = "../../../src/synth.rs"]
mod synth;

mod export;
mod midi;

use std::path::{Path, PathBuf};

use eframe::egui;

use audio::{Audio, AudioState};
use chord_data::{ChordStep, WorldBgmData, WORLD_BGM};
use export::{WorldEdit, WORLD_NAMES};
use sound_params::{SoundParams, DEFAULT_PARAMS, PARAM_INFO};
use synth::{AudioEvent, MIX_BGM, MIX_CHARGE, MIX_ROLL, MIX_SFX, MIX_WIND};

/// Game source directory (two levels up from this crate)
fn game_src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..").join("src")
}

fn preset_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("preset.txt")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Wind,
    ChargeDash,
    Sfx,
    Bgm,
    Master,
    Cave,
    Water,
}

impl Tab {
    const ALL: [(Tab, &'static str, &'static str); 7] = [
        (Tab::Wind, "Wind", "wind"),
        (Tab::ChargeDash, "Charge & Dash", "charge_dash"),
        (Tab::Sfx, "Rolling & SFX", "sfx"),
        (Tab::Bgm, "BGM Pad & MIDI", "bgm"),
        (Tab::Master, "Master & Reverb", "master"),
        (Tab::Cave, "Cave / Acoustics", "cave"),
        (Tab::Water, "Water", "water"),
    ];
    fn group(self) -> &'static str {
        Tab::ALL.iter().find(|t| t.0 == self).map(|t| t.2).unwrap_or("")
    }
}

const PARTS: [(&str, u32); 5] = [
    ("Rolling", MIX_ROLL),
    ("Wind", MIX_WIND),
    ("Charge", MIX_CHARGE),
    ("SFX", MIX_SFX),
    ("BGM", MIX_BGM),
];

struct SoundLab {
    audio: Audio,
    params: SoundParams,
    worlds: [WorldEdit; 3],
    tab: Tab,

    // simulated play state
    playing: bool,
    world: usize,
    tod: f32,
    speed: f32,
    grounded: bool,
    charge: f32,
    charging_hold: bool,
    /// Simulated acoustics probe (the game measures these with voxel rays)
    enclosure: f32,
    room_size: f32,
    /// Simulated wading depth (the game: src/water.rs wading)
    wet: f32,
    solo: [bool; 5],
    mute: [bool; 5],

    midi_path: String,
    status: String,
    meter: [f32; 2],
    clip_hold: f32,
}

impl SoundLab {
    fn new() -> Self {
        let worlds = std::array::from_fn(|w| WorldEdit {
            bpm: WORLD_BGM[w].bpm,
            transpose: WORLD_BGM[w].transpose,
            steps: WORLD_BGM[w].steps.to_vec(),
            source: export::BUILT_IN.into(),
        });
        let audio = Audio::start();
        let status = if audio.device_ok {
            "Audio device open (48 kHz waveOut, same code as the game)".to_string()
        } else {
            "No audio output device: running silent".to_string()
        };
        let lab = SoundLab {
            audio,
            params: DEFAULT_PARAMS,
            worlds,
            tab: Tab::Wind,
            playing: true,
            world: 0,
            tod: 0.0,
            speed: 0.0,
            grounded: true,
            charge: 0.0,
            charging_hold: false,
            enclosure: 0.0,
            room_size: 0.5,
            wet: 0.0,
            solo: [false; 5],
            mute: [false; 5],
            midi_path: String::new(),
            status,
            meter: [0.0; 2],
            clip_hold: 0.0,
        };
        lab.push_params();
        lab.push_bgm();
        lab
    }

    fn push_params(&self) {
        self.audio.set_params(&self.params);
    }

    /// Hand the edited progressions to the synth ('static slices: a few bytes leak per edit)
    fn push_bgm(&self) {
        let data: [WorldBgmData; 3] = std::array::from_fn(|w| {
            let e = &self.worlds[w];
            let steps: &'static [ChordStep] = Box::leak(e.steps.clone().into_boxed_slice());
            WorldBgmData { bpm: e.bpm, transpose: e.transpose, steps }
        });
        self.audio.set_bgm(&data);
    }

    fn mix_mute_bits(&self) -> u32 {
        let any_solo = self.solo.iter().any(|&s| s);
        PARTS
            .iter()
            .enumerate()
            .filter(|(i, _)| if any_solo { !self.solo[*i] } else { self.mute[*i] })
            .fold(0, |bits, (_, (_, bit))| bits | bit)
    }

    fn load_midi(&mut self, path: &Path) {
        match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| midi::parse_smf(&b)) {
            Ok(parsed) => {
                let w = &mut self.worlds[self.world];
                w.bpm = parsed.bpm.clamp(20.0, 300.0);
                w.steps = parsed.steps;
                w.source = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.status = format!(
                    "Loaded {} -> World {}: {} chords, {:.1} BPM",
                    w.source,
                    self.world + 1,
                    w.steps.len(),
                    w.bpm
                );
                self.push_bgm();
            }
            Err(e) => self.status = format!("MIDI load failed: {e}"),
        }
    }

    fn export_params(&mut self) {
        let path = game_src_dir().join("sound_params.rs");
        self.status = match std::fs::write(&path, export::export_params(&self.params)) {
            Ok(()) => format!("Wrote {} - rebuild the game to apply", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    fn export_chords(&mut self) {
        let path = game_src_dir().join("chord_data.rs");
        self.status = match std::fs::write(&path, export::export_chords(&self.worlds)) {
            Ok(()) => format!("Wrote {} - rebuild the game to apply", path.display()),
            Err(e) => format!("Export failed: {e}"),
        };
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            let label = if self.playing { "Pause (mute)" } else { "Play" };
            if ui.button(label).clicked() {
                self.playing = !self.playing;
                self.audio.set_muted(!self.playing);
            }
            ui.separator();
            for w in 0..3 {
                if ui.selectable_label(self.world == w, format!("World {}", w + 1)).clicked() && self.world != w {
                    self.world = w;
                    self.audio.trigger(AudioEvent::WorldSwitch, w as f32);
                }
            }
            ui.separator();
            ui.add(egui::Slider::new(&mut self.tod, 0.0..=4.0).text("TOD"));
            ui.separator();
            // meters (pre-limiter peak, clip warning above 1.0)
            let (pl, pr) = self.audio.peaks();
            for (m, p) in self.meter.iter_mut().zip([pl, pr]) {
                *m = (*m * 0.85).max(p);
            }
            if pl > 1.0 || pr > 1.0 {
                self.clip_hold = 1.5;
            }
            for (name, m) in ["L", "R"].iter().zip(self.meter) {
                ui.add(egui::ProgressBar::new(m.min(1.0)).desired_width(90.0).text(format!("{name} {m:.2}")));
            }
            if self.clip_hold > 0.0 {
                ui.colored_label(egui::Color32::RED, "CLIP (limiter)");
            }
            ui.separator();
            if ui.button("Export Params -> src/sound_params.rs").clicked() {
                self.export_params();
            }
            if ui.button("Export Chords -> src/chord_data.rs").clicked() {
                self.export_chords();
            }
            ui.separator();
            if ui.button("Save preset").clicked() {
                self.status = match std::fs::write(preset_path(), export::preset_to_text(&self.params)) {
                    Ok(()) => format!("Saved {}", preset_path().display()),
                    Err(e) => format!("Save failed: {e}"),
                };
            }
            if ui.button("Load preset").clicked() {
                match std::fs::read_to_string(preset_path()) {
                    Ok(t) => {
                        self.params = export::preset_from_text(&t);
                        self.push_params();
                        self.status = format!("Loaded {}", preset_path().display());
                    }
                    Err(e) => self.status = format!("Load failed: {e}"),
                }
            }
        });
        ui.label(&self.status);
    }

    fn play_panel(&mut self, ui: &mut egui::Ui, dt: f32) {
        ui.heading("Play state");
        ui.add(egui::Slider::new(&mut self.speed, 0.0..=1000.0).text("Speed m/s"));
        ui.horizontal(|ui| {
            for s in [0.0, 25.0, 100.0, 300.0, 800.0] {
                if ui.button(format!("{s}")).clicked() {
                    self.speed = s;
                }
            }
        });
        ui.checkbox(&mut self.grounded, "Grounded");
        ui.add(egui::Slider::new(&mut self.charge, 0.0..=1.0).text("Charge"));
        let hold = ui.button("Hold: charge / release: dash");
        if hold.is_pointer_button_down_on() {
            self.charging_hold = true;
            self.charge = (self.charge + dt * 0.75).min(1.0); // game: 150 / 200 per second
        } else if self.charging_hold {
            self.charging_hold = false;
            self.audio.trigger(AudioEvent::Dash, self.charge);
            self.charge = 0.0;
        }

        ui.separator();
        ui.heading("Acoustic space");
        ui.add(egui::Slider::new(&mut self.enclosure, 0.0..=1.0).text("Enclosure"));
        ui.add(egui::Slider::new(&mut self.room_size, 0.0..=1.0).text("Room Size"));
        ui.horizontal_wrapped(|ui| {
            for (name, e, r) in [("Open Sky", 0.0, 0.5), ("Tight Tunnel", 0.95, 0.1), ("Large Cave", 0.95, 0.85)] {
                if ui.button(name).clicked() {
                    self.enclosure = e;
                    self.room_size = r;
                }
            }
        });

        ui.separator();
        ui.heading("One-shots");
        ui.horizontal_wrapped(|ui| {
            if ui.button("Jump").clicked() {
                self.audio.trigger(AudioEvent::Jump, 1.0);
            }
            if ui.button("Dash").clicked() {
                self.audio.trigger(AudioEvent::Dash, 1.0);
            }
            for (name, v) in [("Impact weak", 6.0), ("mid", 12.0), ("strong", 25.0)] {
                if ui.button(name).clicked() {
                    self.audio.trigger(AudioEvent::Impact, v);
                }
            }
        });
        ui.horizontal(|ui| {
            for n in 1..=4 {
                if ui.button(format!("Shard {n}")).clicked() {
                    self.audio.trigger(AudioEvent::Shard, n as f32);
                }
            }
        });
        if ui.button("World switch chime").clicked() {
            self.audio.trigger(AudioEvent::WorldSwitch, self.world as f32);
        }
        ui.horizontal_wrapped(|ui| {
            for (name, v) in [("Splash soft", 2.0), ("Splash hard", 14.0)] {
                if ui.button(name).clicked() {
                    self.audio.trigger(AudioEvent::WaterEntry, v);
                }
            }
            if ui.button("Water exit").clicked() {
                self.audio.trigger(AudioEvent::WaterExit, 3.0);
            }
        });
        ui.add(egui::Slider::new(&mut self.wet, 0.0..=1.0).text("Wading depth"));

        ui.separator();
        ui.heading("Solo / mute");
        egui::Grid::new("parts").show(ui, |ui| {
            for (i, (name, _)) in PARTS.iter().enumerate() {
                ui.label(*name);
                ui.checkbox(&mut self.solo[i], "solo");
                ui.checkbox(&mut self.mute[i], "mute");
                ui.end_row();
            }
        });
    }

    fn params_tab(&mut self, ui: &mut egui::Ui) {
        let group = self.tab.group();
        if ui.button("Reset this tab to defaults").clicked() {
            for (i, info) in PARAM_INFO.iter().enumerate() {
                if info.group == group {
                    self.params.set(i, DEFAULT_PARAMS.get(i));
                }
            }
            self.push_params();
        }
        let mut changed = false;
        ui.spacing_mut().slider_width = 320.0;
        egui::Grid::new(group).num_columns(2).striped(true).show(ui, |ui| {
            for (i, info) in PARAM_INFO.iter().enumerate().filter(|(_, info)| info.group == group) {
                ui.label(info.label);
                let mut v = self.params.get(i);
                let log = info.min > 0.0 && info.max / info.min >= 20.0;
                let resp = ui.add(egui::Slider::new(&mut v, info.min..=info.max).logarithmic(log));
                if resp.changed() {
                    self.params.set(i, v);
                    changed = true;
                }
                ui.end_row();
            }
        });
        if changed {
            self.push_params();
        }
    }

    fn midi_section(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading(format!("Chords: World {} ({})", self.world + 1, WORLD_NAMES[self.world]));
        ui.label("Drop a .mid file on the window, or pick one. It replaces the selected world's progression.");
        ui.horizontal(|ui| {
            ui.text_edit_singleline(&mut self.midi_path);
            if ui.button("Load path").clicked() {
                let p = PathBuf::from(self.midi_path.trim().trim_matches('"'));
                self.load_midi(&p);
            }
            if ui.button("Browse...").clicked() {
                if let Some(p) = rfd::FileDialog::new().add_filter("MIDI", &["mid", "midi"]).pick_file() {
                    self.midi_path = p.display().to_string();
                    self.load_midi(&p);
                }
            }
            if ui.button("Revert to built-in").clicked() {
                let w = self.world;
                self.worlds[w] = WorldEdit {
                    bpm: WORLD_BGM[w].bpm,
                    transpose: WORLD_BGM[w].transpose,
                    steps: WORLD_BGM[w].steps.to_vec(),
                    source: export::BUILT_IN.into(),
                };
                self.push_bgm();
            }
        });
        let mut changed = false;
        {
            let w = &mut self.worlds[self.world];
            ui.label(format!("Source: {}", w.source));
            changed |= ui.add(egui::Slider::new(&mut w.bpm, 20.0..=300.0).text("BPM")).changed();
            let mut tr = w.transpose as i32;
            if ui.add(egui::Slider::new(&mut tr, -24..=24).text("Transpose (semitones)")).changed() {
                w.transpose = tr as i8;
                changed = true;
            }
            egui::Grid::new("steps").striped(true).show(ui, |ui| {
                ui.strong("#");
                ui.strong("Beats");
                ui.strong("Notes");
                ui.end_row();
                for (i, s) in w.steps.iter().enumerate() {
                    ui.label(format!("{}", i + 1));
                    ui.label(format!("{:.2}", s.beats));
                    ui.label(midi::chord_names(s));
                    ui.end_row();
                }
            });
        }
        if changed {
            self.push_bgm();
        }
    }
}

impl eframe::App for SoundLab {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        self.clip_hold = (self.clip_hold - dt).max(0.0);

        // drag & drop .mid
        let dropped: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if let Some(p) = dropped.first() {
            self.midi_path = p.display().to_string();
            let p = p.clone();
            self.load_midi(&p);
        }

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::left("play").resizable(false).default_size(290.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.play_panel(ui, dt));
        });
        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, name, _) in Tab::ALL {
                    ui.selectable_value(&mut self.tab, tab, name);
                }
            });
            ui.separator();
            egui::ScrollArea::vertical().show(ui, |ui| {
                self.params_tab(ui);
                if self.tab == Tab::Bgm {
                    self.midi_section(ui);
                }
            });
        });

        // push the simulated game state every frame (same path as the game)
        self.audio.set_state(&AudioState {
            speed: self.speed,
            grounded: self.grounded,
            charge: self.charge,
            world: self.world as u32,
            tod: self.tod,
            focused: true,
            enclosure: self.enclosure,
            room_size: self.room_size,
            wet: self.wet,
        });
        self.audio.set_mix_mute(self.mix_mute_bits());
        ctx.request_repaint();
    }
}

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--export-defaults") {
        let worlds: [WorldEdit; 3] = std::array::from_fn(|w| WorldEdit {
            bpm: WORLD_BGM[w].bpm,
            transpose: WORLD_BGM[w].transpose,
            steps: WORLD_BGM[w].steps.to_vec(),
            source: export::BUILT_IN.into(),
        });
        let dir = game_src_dir();
        std::fs::write(dir.join("sound_params.rs"), export::export_params(&DEFAULT_PARAMS)).expect("write sound_params.rs");
        std::fs::write(dir.join("chord_data.rs"), export::export_chords(&worlds)).expect("write chord_data.rs");
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1240.0, 860.0])
            .with_drag_and_drop(true)
            .with_title("sound_lab - BallRolling audio"),
        ..Default::default()
    };
    eframe::run_native("sound_lab", options, Box::new(|_cc| Ok(Box::new(SoundLab::new()))))
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Highest pre-limiter peak the audio thread reports over `secs`.
    fn peak_over(audio: &Audio, secs: f32) -> f32 {
        let end = Instant::now() + Duration::from_secs_f32(secs);
        let mut m = 0.0f32;
        while Instant::now() < end {
            let (l, r) = audio.peaks();
            m = m.max(l).max(r);
            std::thread::sleep(Duration::from_millis(5));
        }
        m
    }

    /// Edits made in the GUI reach the running waveOut thread (skipped without an output device).
    #[test]
    fn live_edits_reach_audio_thread() {
        let audio = Audio::start();
        if !audio.device_ok {
            eprintln!("no audio device: skipped");
            return;
        }
        let state = AudioState { speed: 0.0, grounded: true, charge: 0.0, world: 0, tod: 2.0, focused: true, enclosure: 0.0, room_size: 0.5, wet: 0.0 };
        audio.set_state(&state);
        audio.set_mix_mute(MIX_ROLL | MIX_WIND | MIX_CHARGE | MIX_SFX); // BGM only
        let before = peak_over(&audio, 2.0);
        assert!(before > 1e-3, "BGM not audible at start: {before}");

        let mut p = DEFAULT_PARAMS;
        p.bgm_gain = 0.0;
        audio.set_params(&p);
        let silenced = peak_over(&audio, 4.0).min(peak_over(&audio, 0.3));
        assert!(silenced < before * 0.05, "set_params not applied: {before} -> {silenced}");

        audio.set_params(&DEFAULT_PARAMS);
        let restored = peak_over(&audio, 2.5);
        assert!(restored > before * 0.3, "params not restored: {restored}");

        // empty progressions -> no pad / bass at all
        audio.set_bgm(&[WorldBgmData { bpm: 80.0, transpose: 0, steps: &[] }; 3]);
        peak_over(&audio, 4.0);
        let no_chords = peak_over(&audio, 0.3);
        assert!(no_chords < before * 0.05, "set_bgm not applied: {before} -> {no_chords}");
        audio.set_bgm(&WORLD_BGM);
        assert!(peak_over(&audio, 2.5) > before * 0.3, "chords not restored");

        // enclosure crosses AudioState -> AudioShared -> snapshot: wind only, fast, then
        // fully enclosed (cave_wind_atten 0.6 -> wind at 40 %)
        audio.set_mix_mute(MIX_ROLL | MIX_CHARGE | MIX_SFX | MIX_BGM);
        let fast = AudioState { speed: 600.0, enclosure: 0.0, ..state };
        audio.set_state(&fast);
        peak_over(&audio, 1.5);
        let open = peak_over(&audio, 1.0);
        audio.set_state(&AudioState { enclosure: 1.0, room_size: 0.8, ..fast });
        peak_over(&audio, 1.5);
        let enclosed = peak_over(&audio, 1.0);
        assert!(open > 1e-3, "wind not audible: {open}");
        assert!(enclosed < open * 0.75, "enclosure not applied: wind {open} -> {enclosed}");
    }
}
