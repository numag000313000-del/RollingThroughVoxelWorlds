//! World presets (Unity `WorldManager.CreateDefaultPresets`) and the 5 time-of-day phases
//! (Unity `LightShardManager.BuildTimePhases`), plus renderer settings from PC_Renderer.asset.

use crate::d3d12::FrameParams;
use crate::math::{Quat, Vec3};
use crate::sdf::Field;
use crate::sdf::TerrainType;

pub struct WorldPreset {
    pub title: &'static str,
    pub terrain: TerrainType,
    pub iterations: i32,
    pub spawn_hint: Vec3,
    pub search_min_y: f32,
    pub search_max_y: f32,
    /// Unity directional light euler Y (yaw, degrees); time phases derive from it.
    pub sun_yaw_deg: f32,
    pub sky_zenith: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub abyss_fog: [f32; 3],
    pub fog_density: f32,
    pub volumetric_intensity: f32,
}

pub const WORLDS: [WorldPreset; 3] = [
    WorldPreset {
        title: "01 Menger Cathedral",
        terrain: TerrainType::MengerCathedral,
        iterations: 4,
        spawn_hint: Vec3::new(0.0, 4.0, 0.0),
        search_min_y: -20.0,
        search_max_y: 20.0,
        sun_yaw_deg: -32.0,
        sky_zenith: [0.045, 0.16, 0.58],
        sky_horizon: [0.40, 0.58, 0.84],
        abyss_fog: [0.10, 0.16, 0.26],
        fog_density: 0.0012,
        volumetric_intensity: 0.45,
    },
    WorldPreset {
        title: "02 Sandstone Arch Canyon",
        terrain: TerrainType::SandstoneCanyon,
        iterations: 4,
        spawn_hint: Vec3::new(0.0, 20.0, 0.0),
        search_min_y: -50.0,
        search_max_y: 55.0,
        sun_yaw_deg: -125.0,
        sky_zenith: [0.045, 0.15, 0.54],
        sky_horizon: [0.52, 0.62, 0.76],
        abyss_fog: [0.16, 0.12, 0.14],
        fog_density: 0.0014,
        volumetric_intensity: 0.75,
    },
    WorldPreset {
        title: "03 Gyroid Cavern",
        terrain: TerrainType::GyroidCavern,
        iterations: 4,
        spawn_hint: Vec3::new(0.0, 20.0, 0.0),
        search_min_y: -60.0,
        search_max_y: 44.0,
        sun_yaw_deg: 40.0,
        sky_zenith: [0.05, 0.19, 0.54],
        sky_horizon: [0.46, 0.64, 0.80],
        abyss_fog: [0.04, 0.12, 0.10],
        fog_density: 0.0006,
        volumetric_intensity: 0.4,
    },
];

pub struct TimePhase {
    pub name: &'static str,
    pub sun_pitch_deg: f32,
    pub sun_yaw_offset_deg: f32,
    /// None = use the world preset's colours
    pub sky_zenith: Option<[f32; 3]>,
    pub sky_horizon: Option<[f32; 3]>,
    pub abyss_fog: Option<[f32; 3]>,
    pub fog_density_scale: f32,
    /// None = use the world preset's value
    pub volumetric_intensity: Option<f32>,
}

pub const TIME_PHASES: [TimePhase; 5] = [
    TimePhase {
        name: "MORNING LIGHT",
        sun_pitch_deg: 36.0,
        sun_yaw_offset_deg: 0.0,
        sky_zenith: None,
        sky_horizon: None,
        abyss_fog: None,
        fog_density_scale: 1.0,
        volumetric_intensity: None,
    },
    TimePhase {
        name: "HIGH NOON",
        sun_pitch_deg: 64.0,
        sun_yaw_offset_deg: 35.0,
        sky_zenith: Some([0.035, 0.14, 0.60]),
        sky_horizon: Some([0.36, 0.56, 0.86]),
        abyss_fog: Some([0.09, 0.16, 0.26]),
        fog_density_scale: 0.85,
        volumetric_intensity: Some(0.40),
    },
    TimePhase {
        name: "LATE AFTERNOON",
        sun_pitch_deg: 26.0,
        sun_yaw_offset_deg: 80.0,
        sky_zenith: Some([0.10, 0.22, 0.52]),
        sky_horizon: Some([0.84, 0.66, 0.48]),
        abyss_fog: Some([0.14, 0.14, 0.20]),
        fog_density_scale: 1.05,
        volumetric_intensity: Some(0.80),
    },
    TimePhase {
        name: "GOLDEN HOUR",
        sun_pitch_deg: 13.0,
        sun_yaw_offset_deg: 120.0,
        sky_zenith: Some([0.08, 0.13, 0.34]),
        sky_horizon: Some([0.95, 0.52, 0.30]),
        abyss_fog: Some([0.18, 0.10, 0.14]),
        fog_density_scale: 1.25,
        volumetric_intensity: Some(1.25),
    },
    TimePhase {
        name: "BLUE HOUR TWILIGHT",
        sun_pitch_deg: 6.0,
        sun_yaw_offset_deg: 150.0,
        sky_zenith: Some([0.03, 0.06, 0.20]),
        sky_horizon: Some([0.54, 0.36, 0.52]),
        abyss_fog: Some([0.05, 0.07, 0.16]),
        fog_density_scale: 1.35,
        volumetric_intensity: Some(1.15),
    },
];

/// Sun light state + time-of-day theme values (what Unity's directional light and
/// `FractalVoxelRendererFeature.ActiveTheme` hold).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyState {
    /// Directional light rotation (Unity euler (pitch, yaw, 0)); sun dir = -forward
    pub sun_rot: Quat,
    pub sky_zenith: [f32; 3],
    pub sky_horizon: [f32; 3],
    pub abyss_fog: [f32; 3],
    pub fog_density: f32,
    pub volumetric_intensity: f32,
}

impl SkyState {
    /// `LightShardManager.ApplyTimePhaseImmediate` target for a world / phase.
    pub fn for_phase(world: &WorldPreset, phase: &TimePhase) -> SkyState {
        SkyState {
            sun_rot: Quat::euler_deg(phase.sun_pitch_deg, world.sun_yaw_deg + phase.sun_yaw_offset_deg, 0.0),
            sky_zenith: phase.sky_zenith.unwrap_or(world.sky_zenith),
            sky_horizon: phase.sky_horizon.unwrap_or(world.sky_horizon),
            abyss_fog: phase.abyss_fog.unwrap_or(world.abyss_fog),
            fog_density: world.fog_density * phase.fog_density_scale,
            volumetric_intensity: phase.volumetric_intensity.unwrap_or(world.volumetric_intensity),
        }
    }

    /// `TransitionToTimePhase` blend (Slerp for the light, Lerp for the rest).
    pub fn lerp(a: &SkyState, b: &SkyState, t: f32) -> SkyState {
        let l3 = |x: [f32; 3], y: [f32; 3]| [x[0] + (y[0] - x[0]) * t, x[1] + (y[1] - x[1]) * t, x[2] + (y[2] - x[2]) * t];
        SkyState {
            sun_rot: Quat::slerp(a.sun_rot, b.sun_rot, t),
            sky_zenith: l3(a.sky_zenith, b.sky_zenith),
            sky_horizon: l3(a.sky_horizon, b.sky_horizon),
            abyss_fog: l3(a.abyss_fog, b.abyss_fog),
            fog_density: a.fog_density + (b.fog_density - a.fog_density) * t,
            volumetric_intensity: a.volumetric_intensity + (b.volumetric_intensity - a.volumetric_intensity) * t,
        }
    }

    pub fn sun_dir(&self) -> Vec3 {
        -self.sun_rot.rotate(Vec3::new(0.0, 0.0, 1.0))
    }
}

fn rgb(c: [f32; 3]) -> [f32; 4] {
    [c[0], c[1], c[2], 1.0]
}

/// Fill the world/time-dependent and static renderer fields of `FrameParams`.
pub fn apply_visuals(p: &mut FrameParams, world: &WorldPreset, sky: &SkyState) {
    let sun = sky.sun_dir();
    p.sun_dir = [sun.x, sun.y, sun.z, 0.0];
    p.sky_zenith_color = rgb(sky.sky_zenith);
    p.sky_horizon_color = rgb(sky.sky_horizon);
    p.abyss_fog_color = rgb(sky.abyss_fog);
    p.fog_density = sky.fog_density;
    p.volumetric_intensity = sky.volumetric_intensity;

    p.terrain_type = world.terrain as i32;
    p.fractal_iterations = world.iterations;

    // PC_Renderer.asset (FractalVoxelRendererFeature settings)
    p.voxel_size = 0.25;
    p.max_distance = 1500.0;
    p.lod_distance = 100.0;
    p.shadow_sharpness = 16.0;
    p.enable_gi = 1;
    p.gi_intensity = 1.2;
    p.render_sky = 1;
    // 0.45 in PC_Renderer.asset; lowered now that FXAA smooths the 0.75x edges first
    p.sharpen_strength = 0.2;
}

// LightShardManager (Main.unity serialized values)
pub const SHARDS_PER_WORLD: usize = 4;
const SHARD_MIN_SPAWN_RADIUS: f32 = 28.0;
const SHARD_MAX_SPAWN_RADIUS: f32 = 500.0;
const SHARD_MIN_SPACING: f32 = 32.0;

/// Port of `LightShardManager.FindShardPosition` for all shards (ground positions).
pub fn find_shard_positions(world: &WorldPreset, center: Vec3) -> [Vec3; SHARDS_PER_WORLD] {
    let spawn = |hint: Vec3| {
        crate::sdf::find_safe_spawn(hint, world.search_min_y, world.search_max_y, world.iterations, world.terrain)
    };
    let mut placed: Vec<Vec3> = Vec::with_capacity(SHARDS_PER_WORLD);
    for index in 0..SHARDS_PER_WORLD {
        let base_angle = std::f32::consts::TAU * index as f32 / SHARDS_PER_WORLD as f32;
        let mut found = None;
        for attempt in 0..16 {
            let angle = base_angle + attempt as f32 * 0.42;
            let frac = (index as f32 * 0.37 + attempt as f32 * 0.19) % 1.0;
            let dist = SHARD_MIN_SPAWN_RADIUS + (SHARD_MAX_SPAWN_RADIUS - SHARD_MIN_SPAWN_RADIUS) * frac;
            let hint = Vec3::new(center.x + angle.cos() * dist, center.y, center.z + angle.sin() * dist);
            let cand = spawn(hint);
            let near_center = {
                let d = cand - center;
                d.dot(d) < (SHARD_MIN_SPAWN_RADIUS * 0.6).powi(2)
            };
            let near_other = placed.iter().any(|p| {
                let d = cand - *p;
                d.dot(d) < SHARD_MIN_SPACING * SHARD_MIN_SPACING
            });
            if !near_center && !near_other {
                found = Some(cand);
                break;
            }
        }
        let pos = found.unwrap_or_else(|| {
            spawn(center + Vec3::new(base_angle.cos(), 0.0, base_angle.sin()) * SHARD_MIN_SPAWN_RADIUS)
        });
        placed.push(pos);
    }
    [placed[0], placed[1], placed[2], placed[3]]
}

// ---------------------------------------------------------------------------
// Light Shards + time-of-day progression (LightShardManager)
// ---------------------------------------------------------------------------

/// Main.unity: pickupRadius 12, timeTransitionDuration 3.2
pub const PICKUP_RADIUS: f32 = 12.0;
pub const TIME_TRANSITION_DURATION: f32 = 3.2;
// ToastRoutine: fade in 0.35 s, hold 2.2 s, fade out 0.8 s
const TOAST_FADE_IN: f32 = 0.35;
const TOAST_HOLD: f32 = 2.2;
const TOAST_FADE_OUT: f32 = 0.8;

pub struct Shard {
    pub base: Vec3,
    pub phase_offset: f32,
    pub angle_deg: f32,
    pub active: bool,
}

impl Shard {
    pub fn crystal_center(&self, t: f32) -> Vec3 {
        let bob = (t * 2.2 + self.phase_offset).sin() * 0.35;
        self.base + Vec3::new(0.0, 1.4 + bob, 0.0)
    }
    /// Unity: localRotation Euler(35, 45, 35), then Rotate(up, angle, World)
    pub fn rotation(&self) -> Quat {
        (Quat::from_axis_angle(Vec3::UP, self.angle_deg.to_radians()) * Quat::euler_deg(35.0, 45.0, 35.0)).normalize()
    }
    /// Unity pickup test: horizontal distance <= 12 and -2 <= dy <= 12 (relative to the ground base)
    pub fn in_pickup_range(&self, player: Vec3) -> bool {
        let d = player - self.base;
        d.x * d.x + d.z * d.z <= PICKUP_RADIUS * PICKUP_RADIUS && d.y >= -2.0 && d.y <= 12.0
    }
}

struct Transition {
    from: SkyState,
    to: SkyState,
    elapsed: f32,
    /// tod_progress() when the transition started
    from_tod: f32,
}

pub struct Toast {
    pub text: String,
    age: f32,
}

impl Toast {
    /// Smoothstep fade like Unity's `Fade` coroutine; None when finished.
    pub fn alpha(&self) -> Option<f32> {
        let ss = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let a = self.age;
        if a < TOAST_FADE_IN {
            Some(ss(a / TOAST_FADE_IN))
        } else if a < TOAST_FADE_IN + TOAST_HOLD {
            Some(1.0)
        } else if a < TOAST_FADE_IN + TOAST_HOLD + TOAST_FADE_OUT {
            Some(1.0 - ss((a - TOAST_FADE_IN - TOAST_HOLD) / TOAST_FADE_OUT))
        } else {
            None
        }
    }
}

/// Everything that belongs to the current world: terrain field, spawn, shards,
/// collected count, time-of-day phase / transition and the toast message.
pub struct WorldState {
    pub index: usize,
    pub field: Field,
    pub spawn: Vec3,
    pub shards: Vec<Shard>,
    pub collected: usize,
    /// Target time-of-day phase (0..=4)
    pub phase: usize,
    /// Current (possibly mid-transition) sky
    pub sky: SkyState,
    transition: Option<Transition>,
    pub toast: Option<Toast>,
}

impl WorldState {
    /// `WorldManager.ApplyWorldImmediate` + `LightShardManager.SetupWorldShards`.
    pub fn load(index: usize, voxel_size: f32) -> WorldState {
        let w = &WORLDS[index];
        let field = Field { terrain: w.terrain, iterations: w.iterations, voxel_size };
        let spawn = crate::sdf::find_safe_spawn(w.spawn_hint, w.search_min_y, w.search_max_y, w.iterations, w.terrain);
        let shards = find_shard_positions(w, spawn)
            .iter()
            .enumerate()
            .map(|(i, &base)| Shard { base, phase_offset: i as f32 * 1.3, angle_deg: 0.0, active: true })
            .collect();
        WorldState {
            index,
            field,
            spawn,
            shards,
            collected: 0,
            phase: 0,
            sky: SkyState::for_phase(w, &TIME_PHASES[0]),
            transition: None,
            toast: None,
        }
    }

    pub fn preset(&self) -> &'static WorldPreset {
        &WORLDS[self.index]
    }

    /// Start a smooth transition to `phase` from the current sky (TransitionToTimePhase).
    pub fn set_phase(&mut self, phase: usize) {
        let from_tod = self.tod_progress();
        self.phase = phase.min(TIME_PHASES.len() - 1);
        self.transition = Some(Transition {
            from: self.sky,
            to: SkyState::for_phase(self.preset(), &TIME_PHASES[self.phase]),
            elapsed: 0.0,
            from_tod,
        });
    }

    /// Continuous time-of-day progress 0.0 .. 4.0 (follows the eased sky transition);
    /// drives the music colour.
    pub fn tod_progress(&self) -> f32 {
        match &self.transition {
            Some(tr) => {
                let t = (tr.elapsed / TIME_TRANSITION_DURATION).clamp(0.0, 1.0);
                let eased = t * t * (3.0 - 2.0 * t);
                tr.from_tod + (self.phase as f32 - tr.from_tod) * eased
            }
            None => self.phase as f32,
        }
    }

    /// Per-frame update: shard animation, pickups (returns how many were collected now),
    /// time-of-day transition and toast timer.
    pub fn update(&mut self, player: Vec3, dt: f32) -> usize {
        let mut picked = 0;
        for s in &mut self.shards {
            s.angle_deg = (s.angle_deg + 55.0 * dt) % 360.0;
            if s.active && s.in_pickup_range(player) {
                s.active = false;
                picked += 1;
            }
        }
        for _ in 0..picked {
            self.collected += 1;
            let phase = self.collected.min(TIME_PHASES.len() - 1);
            self.set_phase(phase);
            let name = TIME_PHASES[phase].name;
            let text = if self.collected >= SHARDS_PER_WORLD {
                format!("ALL SHARDS COLLECTED - {name}")
            } else {
                format!("LIGHT SHIFT - {name}")
            };
            self.toast = Some(Toast { text, age: 0.0 });
        }

        if let Some(tr) = &mut self.transition {
            tr.elapsed += dt;
            let t = (tr.elapsed / TIME_TRANSITION_DURATION).clamp(0.0, 1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            self.sky = SkyState::lerp(&tr.from, &tr.to, eased);
            if t >= 1.0 {
                self.sky = tr.to; // ApplyTimePhaseImmediate
                self.transition = None;
            }
        }

        if let Some(toast) = &mut self.toast {
            toast.age += dt;
            if toast.alpha().is_none() {
                self.toast = None;
            }
        }
        picked
    }

    /// Floating-origin shift of everything world-anchored.
    pub fn shift(&mut self, delta: Vec3) {
        self.spawn = self.spawn + delta;
        for s in &mut self.shards {
            s.base = s.base + delta;
        }
    }

    pub fn phase_name(&self) -> &'static str {
        TIME_PHASES[self.phase].name
    }
}

/// The Shards collected in this session, per world (kept across world switches and respawns,
/// never saved to disk), and the first-person view they unlock once all of them are in.
#[derive(Default)]
pub struct Progress {
    taken: [[bool; SHARDS_PER_WORLD]; WORLDS.len()],
    /// All the Shards of all the worlds collected: F switches to the first person
    pub fpv_unlocked: bool,
}

impl Progress {
    /// Note the loaded world's collected Shards (after a pickup). The pickup that completes the
    /// last world unlocks the first person (its toast says so); returns true then.
    pub fn record(&mut self, ws: &mut WorldState) -> bool {
        for (taken, s) in self.taken[ws.index].iter_mut().zip(&ws.shards) {
            *taken |= !s.active;
        }
        if self.fpv_unlocked || self.total() < self.capacity() {
            return false;
        }
        self.fpv_unlocked = true;
        ws.toast = Some(Toast { text: "ALL WORLDS CLEAR - F: FIRST PERSON".to_string(), age: 0.0 });
        true
    }

    /// A freshly loaded world takes back what this session collected there: those Shards
    /// stay gone, the count and the time of day they reached (at once, no transition)
    pub fn restore(&self, ws: &mut WorldState) {
        let taken = self.taken[ws.index];
        for (s, &t) in ws.shards.iter_mut().zip(&taken) {
            s.active = !t;
        }
        ws.collected = taken.iter().filter(|&&t| t).count();
        ws.phase = ws.collected.min(TIME_PHASES.len() - 1);
        ws.sky = SkyState::for_phase(ws.preset(), &TIME_PHASES[ws.phase]);
        ws.transition = None;
    }

    /// Shards collected in world `index`
    pub fn in_world(&self, index: usize) -> usize {
        self.taken[index].iter().filter(|&&t| t).count()
    }

    pub fn total(&self) -> usize {
        (0..WORLDS.len()).map(|i| self.in_world(i)).sum()
    }

    pub fn capacity(&self) -> usize {
        SHARDS_PER_WORLD * WORLDS.len()
    }

    /// T: on to the next time of day (the usual eased sky / irradiance / look transition,
    /// round from the last phase to the first) - once everything is unlocked, or in a
    /// development build (`dev_build`) at any time. Returns whether it moved.
    pub fn cycle_time(&self, ws: &mut WorldState, dev_build: bool) -> bool {
        if !self.fpv_unlocked && !dev_build {
            return false;
        }
        ws.set_phase((ws.phase + 1) % TIME_PHASES.len());
        true
    }

    /// Development builds (K): every Shard collected, the first person unlocked; the loaded
    /// world's Shards go, its time of day moves to the last phase
    #[cfg(any(dev_tools, test))]
    pub fn collect_all(&mut self, ws: &mut WorldState) {
        for s in &mut ws.shards {
            s.active = false;
        }
        ws.collected = SHARDS_PER_WORLD;
        if ws.phase != TIME_PHASES.len() - 1 {
            ws.set_phase(TIME_PHASES.len() - 1);
        }
        self.taken = [[true; SHARDS_PER_WORLD]; WORLDS.len()];
        self.fpv_unlocked = false;
        self.record(ws);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &SkyState, b: &SkyState) -> bool {
        let q = (a.sun_rot.x * b.sun_rot.x + a.sun_rot.y * b.sun_rot.y + a.sun_rot.z * b.sun_rot.z + a.sun_rot.w * b.sun_rot.w).abs();
        q > 0.99999
            && (a.fog_density - b.fog_density).abs() < 1e-6
            && (a.volumetric_intensity - b.volumetric_intensity).abs() < 1e-5
            && (0..3).all(|i| (a.sky_horizon[i] - b.sky_horizon[i]).abs() < 1e-5)
    }

    #[test]
    fn sun_dir_matches_unity_euler() {
        // Unity: forward of Euler(36, -32, 0); sun = -forward
        let q = Quat::euler_deg(36.0, -32.0, 0.0);
        let sun = -q.rotate(Vec3::new(0.0, 0.0, 1.0));
        let (sp, cp) = 36f32.to_radians().sin_cos();
        let (sy, cy) = (-32f32).to_radians().sin_cos();
        let expect = Vec3::new(-cp * sy, sp, -cp * cy);
        assert!((sun - expect).length() < 1e-5, "{sun:?} vs {expect:?}");
    }

    #[test]
    fn pickup_counts_once_and_only_in_range() {
        let mut ws = WorldState::load(0, 0.25);
        let base = ws.shards[2].base;
        // far away: nothing
        assert_eq!(ws.update(base + Vec3::new(100.0, 0.0, 0.0), 0.016), 0);
        // above the 12 m height window: nothing
        assert_eq!(ws.update(base + Vec3::new(0.0, 13.0, 0.0), 0.016), 0);
        // inside (horizontal 11 m, 1.35 m up)
        assert_eq!(ws.update(base + Vec3::new(11.0, 1.35, 0.0), 0.016), 1);
        assert!(!ws.shards[2].active && ws.collected == 1 && ws.phase == 1);
        // standing there again does not count twice
        for _ in 0..10 {
            assert_eq!(ws.update(base + Vec3::new(0.0, 1.35, 0.0), 0.016), 0);
        }
        assert_eq!(ws.collected, 1);
        assert!(ws.toast.as_ref().unwrap().text.starts_with("LIGHT SHIFT"));
        assert_eq!(ws.shards.iter().filter(|s| s.active).count(), 3);
    }

    #[test]
    fn phases_advance_and_converge() {
        let mut ws = WorldState::load(1, 0.25);
        let start = ws.sky;
        for i in 0..SHARDS_PER_WORLD {
            let p = ws.shards[i].base + Vec3::new(0.0, 1.0, 0.0);
            assert_eq!(ws.update(p, 0.016), 1);
            assert_eq!(ws.phase, i + 1);
            // half-way through the transition the sky is in between
            for _ in 0..100 {
                ws.update(Vec3::new(1e6, 0.0, 0.0), 0.016);
            }
            let target = SkyState::for_phase(ws.preset(), &TIME_PHASES[i + 1]);
            assert!(!close(&ws.sky, &target), "phase {} converged too early", i + 1);
            for _ in 0..200 {
                ws.update(Vec3::new(1e6, 0.0, 0.0), 0.016);
            }
            assert!(close(&ws.sky, &target), "phase {} did not converge", i + 1);
        }
        assert_eq!(ws.collected, 4);
        assert_eq!(ws.phase_name(), "BLUE HOUR TWILIGHT");
        assert!(ws.toast.is_none() || ws.toast.as_ref().unwrap().text.starts_with("ALL SHARDS"));
        assert!(!close(&start, &ws.sky));
    }

    /// The session keeps each world's Shards across switches; the last Shard of the last
    /// world unlocks the first person, and nothing (switches) takes the unlock back
    #[test]
    fn progress_spans_worlds_and_unlocks_first_person() {
        let mut progress = Progress::default();
        for (n, &index) in [1usize, 0, 2].iter().enumerate() {
            let mut ws = WorldState::load(index, 0.25);
            progress.restore(&mut ws);
            assert_eq!(ws.collected, 0);
            for i in 0..SHARDS_PER_WORLD {
                let p = ws.shards[i].base + Vec3::new(0.0, 1.0, 0.0);
                assert_eq!(ws.update(p, 0.016), 1);
                let unlocked_now = progress.record(&mut ws);
                let last = n == 2 && i == SHARDS_PER_WORLD - 1;
                assert_eq!(unlocked_now, last, "world {index} shard {i}");
                assert_eq!(progress.fpv_unlocked, last);
                // (a world switch half-way: the Shards taken so far stay taken)
                if i == 1 {
                    let mut again = WorldState::load(index, 0.25);
                    progress.restore(&mut again);
                    assert_eq!(again.collected, 2);
                    assert_eq!(again.phase, 2);
                    assert!(!again.shards[0].active && !again.shards[1].active && again.shards[2].active);
                }
            }
            assert_eq!(progress.in_world(index), SHARDS_PER_WORLD);
        }
        assert_eq!(progress.total(), 12);
        assert!(progress.fpv_unlocked);
        // back to a finished world: all gone, last phase, still unlocked; no second unlock
        let mut ws = WorldState::load(0, 0.25);
        progress.restore(&mut ws);
        assert!(ws.shards.iter().all(|s| !s.active) && ws.collected == SHARDS_PER_WORLD);
        assert_eq!(ws.phase, TIME_PHASES.len() - 1);
        assert!(close(&ws.sky, &SkyState::for_phase(&WORLDS[0], &TIME_PHASES[4])));
        assert!(!progress.record(&mut ws) && progress.fpv_unlocked);
        // the development shortcut gets there from nothing
        let mut fresh = Progress::default();
        let mut ws = WorldState::load(2, 0.25);
        fresh.collect_all(&mut ws);
        assert!(fresh.fpv_unlocked && fresh.total() == 12 && ws.collected == SHARDS_PER_WORLD);
        assert!(ws.toast.as_ref().unwrap().text.contains("FIRST PERSON"));
    }

    /// T: nothing before all twelve Shards are in (a release build), every phase in turn
    /// after (round and round, through R-free world switches too); a development build
    /// cycles from the start
    #[test]
    fn time_key_unlocks_with_all_shards() {
        let mut progress = Progress::default();
        let mut ws = WorldState::load(0, 0.25);
        progress.restore(&mut ws);
        let sky = ws.sky;
        assert!(!progress.cycle_time(&mut ws, false));
        assert_eq!(ws.phase, 0);
        assert!(ws.transition.is_none() && close(&ws.sky, &sky));
        // 11 of 12: still locked
        progress.taken = [[true; SHARDS_PER_WORLD]; WORLDS.len()];
        progress.taken[2][3] = false;
        assert!(!progress.record(&mut ws) && !progress.cycle_time(&mut ws, false));
        // a development build: T works anyway
        assert!(progress.cycle_time(&mut ws, true));
        assert_eq!(ws.phase, 1);
        // the last Shard: T in a release build too, every phase and round again
        let mut w3 = WorldState::load(2, 0.25);
        progress.restore(&mut w3);
        let p = w3.shards[3].base + Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(w3.update(p, 0.016), 1);
        assert!(progress.record(&mut w3) && progress.fpv_unlocked);
        // (finish the transition the pickup started)
        w3.update(Vec3::new(0.0, -1e4, 0.0), 10.0);
        let start = w3.phase;
        assert_eq!(start, TIME_PHASES.len() - 1);
        let mut seen = Vec::new();
        for _ in 0..TIME_PHASES.len() + 1 {
            assert!(progress.cycle_time(&mut w3, false));
            assert!(w3.transition.is_some(), "an eased transition");
            w3.update(Vec3::new(0.0, -1e4, 0.0), 10.0);
            assert!(w3.transition.is_none());
            assert!(close(&w3.sky, &SkyState::for_phase(&WORLDS[2], &TIME_PHASES[w3.phase])));
            assert!((w3.tod_progress() - w3.phase as f32).abs() < 1e-6);
            seen.push(w3.phase);
        }
        assert_eq!(seen, vec![0, 1, 2, 3, 4, 0], "phases in turn");
        assert!(w3.shards.iter().all(|s| !s.active) && w3.collected == SHARDS_PER_WORLD);
        // a world switch: that world's own state back, T still on
        let mut w1 = WorldState::load(0, 0.25);
        progress.restore(&mut w1);
        assert_eq!(w1.phase, TIME_PHASES.len() - 1);
        assert!(progress.cycle_time(&mut w1, false) && w1.phase == 0);
    }

    #[test]
    fn world_switch_resets_everything() {
        let mut ws = WorldState::load(0, 0.25);
        let p = ws.shards[0].base;
        ws.update(p, 0.016);
        ws.set_phase(3);
        let ws2 = WorldState::load(2, 0.25);
        assert_eq!(ws2.index, 2);
        assert_eq!(ws2.collected, 0);
        assert_eq!(ws2.phase, 0);
        assert!(ws2.shards.iter().all(|s| s.active));
        assert!(ws2.toast.is_none());
        assert!(close(&ws2.sky, &SkyState::for_phase(&WORLDS[2], &TIME_PHASES[0])));
    }
}
