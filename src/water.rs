//! Still water on World 1's lowest floor (exp/w1-underground-water): the CPU side of
//! shaders/fractal_voxel.hlsl's CSWater.
//!
//! - Where: a flat surface 0.35 m over y = -128, the floor plane under the whole Menger.
//!   Nothing lies below that floor and the water layer holds no step: every column is pillar or
//!   open air from the floor up through the surface (the Menger's faces lie on a 0.79 m lattice
//!   from the floor, so the lowest one above it is 0.44 m over the water; the tests scan a whole
//!   cell). So the water fills only the lowest halls - around the pillar feet, under the lowest
//!   ledges, up to the lower third of the ball - and never hangs as a film in a shaft. Visual
//!   only: the physics and the colliders never see it.
//! - The gate (0..1): World 1 only, by the camera's depth below the surface (y = 0): shut down
//!   to 56 m (the middle layer's halls: the U warp's hall at y -50 with the camera's whole
//!   reach below its pivot, 5.75 m at full speed and the lowest pitch), open from 84 m (the
//!   lowest layer starts at 85.3 m). Exactly 0 on the surface, in the middle layer and in the
//!   other worlds: main.rs then records neither CSWater nor CSWaterSim and every later pass
//!   reads Resolved, the v1.2.0 frame. A blend weight, so the frame the gate opens on still
//!   shows no water; a fall down a shaft fades the water in over those 28 m (a shaft seen from
//!   the middle layer shows the lowest floor dry).
//! - The reflection's share by the eye height over the water: it fades out as the camera comes
//!   down to the water (the collision keeps the eye 0.45 m off the floor, 0.10 m over the
//!   water, where only the tinted water is left). The shader tints pixels whose near-plane
//!   point is under the water on its own.
//! - The ripple time: the simulation's time (held by F7, so A/B frames match), wrapped every
//!   100 s - every wave's frequency is a whole multiple of 0.01 Hz, so the wrap is seamless.
//! - Shallow-water waves (CSWaterSim, run only with the gate open): a 64 m grid of 0.25 m cells
//!   around the ball, stepped at 60 Hz (at most SIM_MAX_STEPS a frame; none under F7). The grid
//!   moves by whole cells (the step after a move shifts the state by them; a floating-origin
//!   shift is 1024 cells and moves nothing); it starts flat after a warp / respawn / world
//!   switch / resize and whenever the gate opens. Sources: the ball's wake while its bottom is
//!   in the water and the rings of its entries / exits (Contact, which also drives the splash
//!   sounds). CSWater adds the waves' slope to the ripples.

use crate::d3d12::FrameParams;
use crate::math::Vec3;

/// World 1's lowest floor: the floor plane under the Menger (m)
pub const FLOOR_Y: f32 = -128.0;
/// Depth of the water over it (m)
pub const DEPTH: f32 = 0.35;
/// The water surface (the shader's WATER_Y)
pub const WATER_Y: f32 = FLOOR_Y + DEPTH;
/// The gate opens between these depths of the camera below y = 0 (m)
const GATE_DEPTH: (f32, f32) = (56.0, 84.0);
/// The reflection fades in between these eye heights over the water (m)
const REFLECTION_HEIGHT: (f32, f32) = (0.15, 0.6);
/// The ripple time wraps after this long (s): a common period of every wave
const TIME_WRAP_S: f64 = 100.0;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The gate of world `world` with the camera's eye at height `eye_y` (absolute: the floating
/// origin shifts only x / z): 0 outside World 1's underground
pub fn gate(world: usize, eye_y: f32) -> f32 {
    if world != 0 {
        return 0.0;
    }
    smoothstep(GATE_DEPTH.0, GATE_DEPTH.1, -eye_y)
}

/// The reflection's share at eye height `eye_h` over the water (negative: under it): 0 at and
/// under the surface, 1 well above it
pub fn reflection_share(eye_h: f32) -> f32 {
    smoothstep(REFLECTION_HEIGHT.0, REFLECTION_HEIGHT.1, eye_h)
}

/// The shallow-water grid (CSWaterSim): cells along each side, their size (m; the shader's
/// WATER_SIM_N / WATER_SIM_DX). 64 m across, centred on the ball; 1024 cells per 256 m
pub const SIM_N: i32 = 256;
pub const SIM_DX: f32 = 0.25;
/// Its fixed step (s; WATER_SIM_DT) and the most steps one frame runs (the rest of a longer
/// frame is dropped)
pub const SIM_DT: f32 = 1.0 / 60.0;
pub const SIM_MAX_STEPS: u32 = 3;
/// Step flags (the first step of a frame): start from a flat surface, add the ring
pub const SIM_CLEAR: u32 = 1;
pub const SIM_RING: u32 = 2;
/// The wake: its amplitude with the ball's bottom at the floor (m, less as it rises out), its
/// width as a share of the waterline radius (m), at least WAKE_WIDTH_MIN
const WAKE_AMP: f32 = 0.06;
const WAKE_WIDTH: f32 = 0.8;
const WAKE_WIDTH_MIN: f32 = 0.2;
/// The rings (m): entry a crater of (base + per m/s down) up to max, exit a hump of the same
/// form (the opposite phase, gentler); their width (m)
const RING_ENTRY: (f32, f32, f32) = (0.024, 0.008, 0.08);
const RING_EXIT: (f32, f32, f32) = (0.012, 0.004, 0.04);
const RING_WIDTH: f32 = 0.6;
/// The ball counts as in the water with its bottom at or under the surface, and as out of it
/// again only this much over it (no chatter at a bounce)
const CONTACT_HYSTERESIS: f32 = 0.03;
/// Splash sounds: an entry from this speed down (m/s), an exit from this speed up, at most one
/// of each per cooldown (s)
pub const SPLASH_ENTRY_MIN_SPEED: f32 = 1.0;
pub const SPLASH_EXIT_MIN_SPEED: f32 = 0.8;
pub const SPLASH_COOLDOWN: f32 = 0.15;

/// The steps of one frame's shallow-water simulation (CSWaterSim, main.rs record_passes)
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct SimPlan {
    /// The state texture (WaterSim0 / 1) the first step reads; step i writes the other one
    pub read: usize,
    pub steps: u32,
    /// The first step's shift of the previous state (cells, x / z) and its flags
    pub shift: [i32; 2],
    pub flags: u32,
}

impl SimPlan {
    /// The texture holding the state after the steps (CSWater reads it)
    pub fn state(&self) -> usize {
        (self.read + self.steps as usize) % 2
    }

    /// Step i's root constants: the shift (x, z), the flags, the step's index
    pub fn consts(&self, i: u32) -> [u32; 4] {
        if i == 0 {
            [self.shift[0] as u32, self.shift[1] as u32, self.flags, 0]
        } else {
            [0, 0, 0, i]
        }
    }
}

/// The ripple clock and the shallow-water simulation's state on the CPU
pub struct Water {
    time: f64,
    /// This frame's gate (fill)
    gate: f32,
    /// The gate was open the frame before
    was_open: bool,
    /// The origin cell (x, z) of the state in the textures
    origin: [i32; 2],
    /// Simulation time not yet stepped (s, < SIM_DT): CSWater carries the heights ahead by it
    acc: f32,
    /// The texture holding the state
    cur: usize,
    /// The next step starts flat (the textures hold nothing of this place)
    clear: bool,
    /// A step has run since the last clear (CSWater adds the waves)
    valid: bool,
    /// The ball (x, z) at the last step: the start of the next wake
    last_ball: [f32; 2],
    /// A ring waiting for the next step: x, z, amplitude (signed)
    ring: Option<[f32; 3]>,
}

impl Water {
    pub fn new() -> Self {
        Water {
            time: 0.0,
            gate: 0.0,
            was_open: false,
            origin: [0; 2],
            acc: 0.0,
            cur: 0,
            clear: true,
            valid: false,
            last_ball: [0.0; 2],
            ring: None,
        }
    }

    /// Advance the ripple time by `dt` (the simulation step: 0 under F7) and fill the water row
    /// of `params`. `enabled`: false turns the water off (the look off, an F8 debug view,
    /// development builds' H). Returns the gate as recorded (0: no CSWater this frame).
    pub fn fill(&mut self, params: &mut FrameParams, world: usize, eye_y: f32, enabled: bool, dt: f32) -> f32 {
        self.time = (self.time + f64::from(dt.max(0.0))) % TIME_WRAP_S;
        let g = if enabled { gate(world, eye_y) } else { 0.0 };
        self.gate = g;
        if g <= 0.0 {
            params.water = [0.0; 4];
            return 0.0;
        }
        params.water = [g, self.time as f32, reflection_share(eye_y - WATER_Y), 0.0];
        g
    }

    /// The shallow-water steps of this frame (after `fill`): none while the gate is shut (nor
    /// under F7: `dt` 0). Starts flat after `reset` (a warp, a respawn, a world switch, a resize:
    /// main.rs's reset_history) and whenever the gate opens. The grid follows `ball` by whole
    /// cells; the wake runs from the ball at the last step to `ball`. Fills the sim rows of
    /// `params` and water.w (the waves' weight: 0 until a step has run)
    pub fn sim(&mut self, params: &mut FrameParams, ball: Vec3, radius: f32, dt: f32, reset: bool) -> SimPlan {
        if self.gate <= 0.0 {
            self.was_open = false;
            self.ring = None;
            return SimPlan { read: self.cur, ..Default::default() };
        }
        let want = grid_origin(ball);
        if reset || !self.was_open {
            self.clear = true;
            self.valid = false;
            self.acc = 0.0;
            self.origin = want;
            self.last_ball = [ball.x, ball.z];
        }
        self.was_open = true;
        self.acc += dt.max(0.0);
        let mut steps = 0;
        while self.acc >= SIM_DT && steps < SIM_MAX_STEPS {
            self.acc -= SIM_DT;
            steps += 1;
        }
        if self.acc >= SIM_DT {
            self.acc %= SIM_DT;
        }
        let mut plan = SimPlan { read: self.cur, steps, ..Default::default() };
        if steps > 0 {
            plan.shift = [want[0] - self.origin[0], want[1] - self.origin[1]];
            self.origin = want;
            if self.clear {
                plan.flags |= SIM_CLEAR;
                self.clear = false;
            }
            if let Some(r) = self.ring.take() {
                plan.flags |= SIM_RING;
                params.water_src[2] = r[2];
                params.water_src[3] = RING_WIDTH;
                params.water_ring = [r[0], r[1], 0.0, 0.0];
            }
            let (amp, width) = wake(ball.y, radius);
            params.water_src[0] = amp;
            params.water_src[1] = width;
            params.water_seg = [self.last_ball[0], self.last_ball[1], ball.x, ball.z];
            self.last_ball = [ball.x, ball.z];
            self.cur = plan.state();
            self.valid = true;
        }
        params.water_grid = [self.origin[0] as f32, self.origin[1] as f32, steps as f32, self.acc];
        params.water[3] = if self.valid { 1.0 } else { 0.0 };
        plan
    }

    /// A ring for the next step: entry (down: the speed down, m/s) or exit
    pub fn splash(&mut self, ball: Vec3, splash: Splash) {
        let amp = match splash {
            Splash::Entry(v) => -(RING_ENTRY.0 + RING_ENTRY.1 * v).min(RING_ENTRY.2),
            Splash::Exit(v) => (RING_EXIT.0 + RING_EXIT.1 * v).min(RING_EXIT.2),
        };
        // (the stronger of two before a step)
        if self.ring.is_none_or(|r| r[2].abs() < amp.abs()) {
            self.ring = Some([ball.x, ball.z, amp]);
        }
    }

    /// Floating-origin shift (whole 256 m periods: 1024 cells)
    pub fn shift(&mut self, delta: Vec3) {
        self.origin[0] += (delta.x / SIM_DX).round() as i32;
        self.origin[1] += (delta.z / SIM_DX).round() as i32;
        self.last_ball = [self.last_ball[0] + delta.x, self.last_ball[1] + delta.z];
        if let Some(r) = &mut self.ring {
            r[0] += delta.x;
            r[1] += delta.z;
        }
    }
}

/// The grid's origin cell for the ball at `ball`: the ball's cell in the middle
pub fn grid_origin(ball: Vec3) -> [i32; 2] {
    [(ball.x / SIM_DX).floor() as i32 - SIM_N / 2, (ball.z / SIM_DX).floor() as i32 - SIM_N / 2]
}

/// The wake of the ball at height `y` (its centre) with `radius`: (amplitude, width; m). 0 while
/// its bottom is over the surface
pub fn wake(y: f32, radius: f32) -> (f32, f32) {
    let immersion = WATER_Y - (y - radius);
    if immersion <= 0.0 {
        return (0.0, 0.0);
    }
    let waterline = (radius * radius - (y - WATER_Y) * (y - WATER_Y)).max(0.0).sqrt();
    (WAKE_AMP * (immersion / DEPTH).min(1.0), (waterline * WAKE_WIDTH).max(WAKE_WIDTH_MIN))
}

/// The ball entering or leaving the water: its speed down / up (m/s)
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Splash {
    Entry(f32),
    Exit(f32),
}

/// The ball's contact with the water (main.rs's fixed steps): the entry and exit events for
/// the rings and the splash sounds, and how deep it wades
pub struct Contact {
    wet: bool,
    last_entry: f32,
    last_exit: f32,
}

impl Contact {
    pub fn new() -> Self {
        Contact { wet: false, last_entry: f32::NEG_INFINITY, last_exit: f32::NEG_INFINITY }
    }

    /// After a fixed step: the ball (centre, radius) in world `world`, its velocity before and
    /// after the step, the time (s). `snap`: the ball was teleported (a warp, a respawn, a world
    /// switch) - take its state as it is, no event. Returns (the event, whether its sound is
    /// due: over the speed threshold and out of the cooldown)
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, world: usize, pos: Vec3, radius: f32, vel_before: Vec3, vel_after: Vec3, time: f32, snap: bool) -> Option<(Splash, bool)> {
        let bottom = pos.y - radius;
        let wet = world == 0 && if self.wet { bottom <= WATER_Y + CONTACT_HYSTERESIS } else { bottom <= WATER_Y };
        let was = self.wet;
        self.wet = wet;
        if snap || wet == was {
            return None;
        }
        if wet {
            let v = (-vel_before.y).max(0.0);
            let sound = v >= SPLASH_ENTRY_MIN_SPEED && time - self.last_entry >= SPLASH_COOLDOWN;
            if sound {
                self.last_entry = time;
            }
            Some((Splash::Entry(v), sound))
        } else {
            let v = vel_after.y.max(0.0);
            let sound = v >= SPLASH_EXIT_MIN_SPEED && time - self.last_exit >= SPLASH_COOLDOWN;
            if sound {
                self.last_exit = time;
            }
            Some((Splash::Exit(v), sound))
        }
    }
}

/// How deep the ball at height `y` (its centre) with `radius` wades in World 1's water, 0..1
/// (1: its bottom at the floor): the wading sound's level
pub fn wading(world: usize, y: f32, radius: f32) -> f32 {
    if world != 0 {
        return 0.0;
    }
    ((WATER_Y - (y - radius)) / DEPTH).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acoustics::tests::field;
    use crate::math::Vec3;
    use crate::sdf::TerrainType;

    const SRC: &str = include_str!("../shaders/fractal_voxel.hlsl");

    /// The text after `static const <ty> NAME =` up to the `;`
    fn shader_const(ty: &str, name: &str) -> &'static str {
        let line = SRC
            .lines()
            .find(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                w.len() > 4 && w[0] == "static" && w[1] == "const" && w[2] == ty && w[3] == name && w[4] == "="
            })
            .unwrap_or_else(|| panic!("{name} in the shader"));
        line.split('=').nth(1).unwrap().split(';').next().unwrap().trim()
    }

    fn shader_f32(name: &str) -> f32 {
        shader_const("float", name).parse().unwrap_or_else(|_| panic!("{name}: number"))
    }

    fn shader_f32x4(name: &str) -> [f32; 4] {
        let v = shader_const("float4", name);
        let inner = v.trim_start_matches("float4(").trim_end_matches(')');
        let n: Vec<f32> = inner.split(',').map(|s| s.trim().parse().unwrap()).collect();
        [n[0], n[1], n[2], n[3]]
    }

    /// The waves (m, n, slope, Hz): 0-2 the base swell, 3-4 the fine octave
    fn waves() -> [[f32; 4]; 5] {
        std::array::from_fn(|i| shader_f32x4(&format!("WATER_WAVE_{i}")))
    }

    /// (WATER_BAND_LO, WATER_BAND_HI, WATER_GROUT_WIDTH, WATER_GROUT_FADE_LO, WATER_GROUT_FADE_HI)
    fn filter_consts() -> [f32; 5] {
        static C: std::sync::OnceLock<[f32; 5]> = std::sync::OnceLock::new();
        *C.get_or_init(|| {
            ["WATER_BAND_LO", "WATER_BAND_HI", "WATER_GROUT_WIDTH", "WATER_GROUT_FADE_LO", "WATER_GROUT_FADE_HI"].map(shader_f32)
        })
    }

    /// CPU copy of the shader's WaterBand
    fn band(wavelength: f32, footprint: f32) -> f32 {
        let c = filter_consts();
        smoothstep(c[0], c[1], wavelength / footprint.max(1e-4))
    }

    /// CPU copy of the shader's WaterGroutLine
    fn grout_line(u: f32, w: f32) -> f32 {
        let c = filter_consts();
        let g = c[2];
        let h = w.max(1e-3) * 0.5;
        let a = u + 0.5 * g - h;
        let b = u + 0.5 * g + h;
        let ia = a.floor() * g + (a - a.floor()).min(g);
        let ib = b.floor() * g + (b - b.floor()).min(g);
        let box_ = (ib - ia) / (2.0 * h);
        box_ + (g - box_) * smoothstep(c[3], c[4], w)
    }

    #[test]
    fn the_shader_has_the_same_level() {
        assert_eq!(shader_f32("WATER_Y"), WATER_Y);
        assert_eq!(shader_f32("WATER_FLOOR_Y"), FLOOR_Y);
        assert!((0.30..=0.45).contains(&DEPTH), "0.30-0.45 m over the floor: {DEPTH}");
    }

    /// The lowest the camera's eye gets under a ball at `ball_y`: the whole orbit (with the
    /// full speed extra) at the lowest pitch, below the pivot, over open air (no floor lift)
    fn lowest_eye(ball_y: f32) -> f32 {
        use crate::camera::{ORBIT_RADIUS, PITCH_MIN_DEG, PIVOT_HEIGHT, SPEED_EXTRA_RADIUS};
        ball_y + PIVOT_HEIGHT + (ORBIT_RADIUS + SPEED_EXTRA_RADIUS) * PITCH_MIN_DEG.to_radians().sin()
    }

    #[test]
    fn gate_is_world1_lowest_layer_only() {
        // World 1: the spawn on the surface, a shallow well, the middle layer, the flooded floor
        assert_eq!(gate(0, 1.37), 0.0);
        assert_eq!(gate(0, -20.0), 0.0);
        assert_eq!(gate(0, -GATE_DEPTH.0), 0.0);
        assert_eq!(gate(0, -GATE_DEPTH.1), 1.0);
        assert_eq!(gate(0, WATER_Y + 1.5), 1.0);
        // the U view: the middle layer's hall (ball at y -49.75 on the floor at -50.25) stays
        // shut over the camera's whole reach, and so do its pillar tops 4 m up
        for ball_y in [-49.75f32, -45.75] {
            assert!(lowest_eye(ball_y) > -GATE_DEPTH.0, "{}", lowest_eye(ball_y));
            assert_eq!(gate(0, lowest_eye(ball_y)), 0.0);
            assert_eq!(gate(0, ball_y + 6.0), 0.0);
        }
        // the lowest layer (85.3 m down and deeper) sees the water in full from every eye the
        // camera can reach above the flooded floor
        assert!(GATE_DEPTH.1 < 256.0 / 3.0);
        for y in [-85.4f32, -100.0, -120.0, FLOOR_Y + crate::camera::CAMERA_RADIUS] {
            assert_eq!(gate(0, y), 1.0, "{y}");
        }
        // never in World 2 / 3, whatever the depth
        for y in [40.0, 1.0, -20.0, -60.0, -127.0] {
            assert_eq!(gate(1, y), 0.0);
            assert_eq!(gate(2, y), 0.0);
        }
        // continuous and rising with depth (no step: the frame it opens on shows no water)
        let mut last = 0.0;
        for i in 0..=1300 {
            let g = gate(0, -(i as f32) * 0.1);
            assert!(g >= last && g - last < 0.01, "depth {}: {last} -> {g}", i as f32 * 0.1);
            last = g;
        }
        assert!(gate(0, -GATE_DEPTH.0 - 0.05) < 1e-3);
    }

    /// The development builds' warps from the World 1 spawn: U (the middle layer's hall) shut,
    /// Y (the flooded floor) open
    #[cfg(dev_tools)]
    #[test]
    fn gate_at_the_debug_warps() {
        let f = field(TerrainType::MengerCathedral);
        let spawn = crate::sdf::find_safe_spawn(Vec3::new(0.0, 4.0, 0.0), -20.0, 20.0, f.iterations, f.terrain);
        let hall = f.find_cave_spot(spawn, false).expect("U: a hall");
        // the ball drops 0.85 m onto the floor; the eye anywhere from the lowest reach to 6 m up
        for ball_y in [hall.y, hall.y - 0.85] {
            eprintln!("U ball y {ball_y}: lowest eye {}", lowest_eye(ball_y));
            assert!(ball_y > -GATE_DEPTH.0 && ball_y < -40.0, "{hall:?}");
            assert_eq!(gate(0, lowest_eye(ball_y)), 0.0);
            assert_eq!(gate(0, ball_y + 6.0), 0.0);
        }
        let flooded = f.find_flooded_spot(spawn).expect("Y: the flooded floor");
        assert_eq!(gate(0, flooded.y), 1.0);
        assert_eq!(gate(0, flooded.y + 5.0), 1.0);
    }

    #[test]
    fn fill_records_nothing_outside_the_gate() {
        let mut w = Water::new();
        let mut p = FrameParams { water: [9.0; 4], ..Default::default() };
        // W1 surface, its middle layer (the U view), World 2 / 3 underground, the water off: an
        // empty row and no pass
        for (world, y, on) in [(0, 1.37, true), (0, -48.0, true), (1, -100.0, true), (2, -100.0, true), (0, -100.0, false)] {
            p.water = [9.0; 4];
            assert_eq!(w.fill(&mut p, world, y, on, 0.016), 0.0);
            assert_eq!(p.water, [0.0; 4]);
        }
        // the flooded halls: the gate, the time, a full reflection 1.5 m over the water
        let g = w.fill(&mut p, 0, WATER_Y + 1.5, true, 0.016);
        assert_eq!(g, 1.0);
        assert_eq!(p.water[0], 1.0);
        assert!(p.water[1] > 0.0);
        assert_eq!(p.water[2], 1.0);
    }

    #[test]
    fn ripple_time_wraps_and_holds_under_f7() {
        let mut w = Water::new();
        let mut p = FrameParams::default();
        w.fill(&mut p, 0, -100.0, true, 0.5);
        let t = p.water[1];
        // F7: the simulation step is 0, the ripples stand still
        w.fill(&mut p, 0, -100.0, true, 0.0);
        assert_eq!(p.water[1], t);
        for _ in 0..250 {
            w.fill(&mut p, 0, -100.0, true, 0.5);
            assert!((0.0..100.0).contains(&p.water[1]));
        }
        // every wave runs a whole number of cycles in the wrap: no jump
        for wv in waves() {
            let cycles = f64::from(wv[3]) * TIME_WRAP_S;
            assert!((cycles - cycles.round()).abs() < 1e-3, "{} Hz", wv[3]);
        }
    }

    #[test]
    fn reflection_fades_out_down_at_the_water() {
        // under the water and just over it: none (the tinted water alone)
        assert_eq!(reflection_share(-0.5), 0.0);
        assert_eq!(reflection_share(0.0), 0.0);
        assert_eq!(reflection_share(REFLECTION_HEIGHT.0), 0.0);
        // the lowest eye the camera collision allows (0.45 m off the floor): none either
        let lowest = FLOOR_Y + crate::camera::CAMERA_RADIUS - WATER_Y;
        assert!(lowest > 0.0 && reflection_share(lowest) == 0.0, "{lowest}");
        // a normal follow height (~1.5 m over the ball on the floor): full
        assert_eq!(reflection_share(1.5), 1.0);
        let mut last = 0.0;
        for i in 0..=100 {
            let r = reflection_share(i as f32 * 0.01);
            assert!(r >= last);
            last = r;
        }
        // the shader tints the pixels whose near-plane point is under the water on its own
        assert!(SRC.contains("bool under = ro.y < WATER_Y;"));
    }

    #[test]
    fn water_sits_on_the_lowest_floor_only() {
        let f = field(TerrainType::MengerCathedral);
        let solid = |x: f32, y: f32, z: f32| f.sdf(Vec3::new(x, y, z)) <= 0.0;
        let mut open = 0;
        let mut columns = 0;
        // one whole 128 m cell on a 1 m grid
        for i in 0..128 {
            for k in 0..128 {
                let (x, z) = (i as f32 + 0.37, k as f32 + 0.61);
                columns += 1;
                // the floor plane is the lowest terrain: solid just under it everywhere
                assert!(solid(x, FLOOR_Y - 0.01, z), "({x}, {z}): air under the floor");
                // no step inside the water layer: a column is pillar or open from the floor up
                // through the surface (air at the surface always reaches down to the floor)
                let s = solid(x, FLOOR_Y + 0.02, z);
                for k in 1..=7 {
                    let y = FLOOR_Y + 0.02 + (WATER_Y + 0.01 - FLOOR_Y - 0.02) * k as f32 / 7.0;
                    assert_eq!(s, solid(x, y, z), "({x}, {z}): a step in the water at {y}");
                }
                if !s {
                    open += 1;
                }
            }
        }
        // the flooded floor is a wide hall between the pillars
        assert!(open * 2 > columns, "open {open} of {columns}");
    }

    #[test]
    fn ripples_are_band_limited() {
        let w = waves();
        for (i, wv) in w.iter().enumerate() {
            // whole cycles per 256 m: seamless across the floating-origin shift
            assert_eq!(wv[0].fract(), 0.0);
            assert_eq!(wv[1].fract(), 0.0);
            let wavelength = 256.0 / wv[0].hypot(wv[1]);
            let range = if i < 3 { 1.5..=3.0 } else { 0.4..=0.8 };
            assert!(range.contains(&wavelength), "wave {i}: {wavelength} m");
            assert!(wv[2] > 0.0 && wv[2] < 0.05 && wv[3] > 0.0 && wv[3] < 1.0);
        }
        // a calm surface: the slopes add up to a few degrees at most
        assert!(w.iter().map(|wv| wv[2]).sum::<f32>() < 0.12);
        // the fine octave only within 8 m of the camera
        assert!(shader_f32("WATER_DETAIL_FAR") <= 8.0);
        assert!(shader_f32("WATER_DETAIL_NEAR") < shader_f32("WATER_DETAIL_FAR"));
        // gone at the Nyquist limit, whole from twice it, and the fine waves fade first
        assert_eq!(band(1.0, 0.5), 0.0);
        assert_eq!(band(1.0, 0.25), 1.0);
        for k in 1..200 {
            let fp = k as f32 * 0.01;
            let fine = band(256.0 / w[4][0].hypot(w[4][1]), fp);
            let base = band(256.0 / w[0][0].hypot(w[0][1]), fp);
            assert!(fine <= base);
        }
    }

    #[test]
    fn grout_is_filtered_to_its_mean() {
        let tile = shader_f32("WATER_TILE");
        let g = shader_f32("WATER_GROUT_WIDTH");
        assert!((0.5..=1.0).contains(&tile));
        // on the Menger's lattice (half its finest hole) and whole in the 256 m shift
        assert!((128.0 / tile - 162.0).abs() < 1e-3);
        assert!((256.0 / tile - 324.0).abs() < 2e-3);
        assert!((0.15..=0.30).contains(&shader_f32("WATER_GROUT_DARK")));
        // sharp up close: inside a groove and in the middle of a tile
        assert!(grout_line(0.0, 0.002) > 0.99);
        assert!(grout_line(0.5, 0.002) < 0.01);
        // the box filter is the true average of the grooves over the footprint
        for &(u, w) in &[(0.1f32, 0.05f32), (0.97, 0.2), (3.3, 0.3), (-7.02, 0.12)] {
            let n = 20_000;
            let avg = (0..n)
                .map(|i| {
                    let x = u - w * 0.5 + w * (i as f32 + 0.5) / n as f32;
                    let d = x - x.round();
                    if d.abs() <= g * 0.5 { 1.0 } else { 0.0 }
                })
                .sum::<f32>()
                / n as f32;
            assert!((grout_line(u, w) - avg).abs() < 2e-3, "u {u} w {w}: {} vs {avg}", grout_line(u, w));
        }
        // far away exactly the mean everywhere (no moire), and the swing shrinks as it fades
        let swing = |w: f32| {
            let v: Vec<f32> = (0..500).map(|i| grout_line(i as f32 * 0.0137, w)).collect();
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!(swing(shader_f32("WATER_GROUT_FADE_HI")) < 1e-6);
        assert!(swing(2.0) < 1e-6);
        let mut last = swing(shader_f32("WATER_GROUT_FADE_LO"));
        for k in 1..=10 {
            let w = shader_f32("WATER_GROUT_FADE_LO") + k as f32 * 0.035;
            let s = swing(w);
            assert!(s <= last + 1e-4, "w {w}: {s} > {last}");
            last = s;
        }
    }

    #[test]
    fn reflection_march_matches_world1() {
        // the unrolled Menger of the reflection has World 1's levels
        let levels: i32 = shader_const("int", "WATER_MENGER_LEVELS").parse().unwrap();
        assert_eq!(crate::world::WORLDS[0].terrain, TerrainType::MengerCathedral);
        assert_eq!(crate::world::WORLDS[0].iterations, levels);
        // the levels only carve: the distance over all but the finest is a lower bound of the
        // whole (the shader steps by it when it is over 2 m)
        let mut k = 0u32;
        for i in 0..4000 {
            k = k.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = |sh: u32| ((k >> sh) & 0x3ff) as f32 / 1023.0;
            let p = Vec3::new(r(0) * 256.0 - 128.0, -r(10) * 130.0, r(20) * 256.0 - 128.0 + i as f32 * 1e-3);
            let coarse = crate::sdf::evaluate(p, levels - 1, TerrainType::MengerCathedral);
            let full = crate::sdf::evaluate(p, levels, TerrainType::MengerCathedral);
            assert!(coarse <= full + 1e-4, "{p:?}: {coarse} > {full}");
        }
    }

    #[test]
    fn water_code_stays_out_of_the_raymarch_and_the_resolve() {
        for kernel in ["void CSRaymarch(", "void CSResolve("] {
            let start = SRC.find(kernel).unwrap();
            let end = start + SRC[start..].find("\n}").unwrap();
            assert!(!SRC[start..end].contains("Water"), "{kernel} touches the water");
        }
        // the reflection marches the Menger without its floor plane (the reflected rays point
        // up: the plane would only shrink the steps at grazing angles)
        let start = SRC.find("float WaterMengerSDF(").unwrap();
        let end = start + SRC[start..].find("\n}").unwrap();
        assert!(!SRC[start..end].contains("floorDist") && !SRC[start..end].contains("min(mengerDist"));
    }

    /// CSWater's far-floor fix-up over the water: a hit at `ph` is taken down onto the floor only
    /// where the floor is the nearest surface to it (World 1's field holds the floor plane, so
    /// that is where the field equals the height over the floor)
    fn floor_nearest(ph: Vec3) -> bool {
        crate::sdf::evaluate(ph, 4, TerrainType::MengerCathedral) >= ph.y - FLOOR_Y - 1e-3
    }

    /// ...or where the ray `rd` meets the water plane before the plane of that nearest wall (a
    /// stopped ray down a corridor, nearer a side wall it runs along or away from)
    fn fixup_floors(ph: Vec3, rd: Vec3) -> bool {
        let f = |x: f32, y: f32, z: f32| crate::sdf::evaluate(Vec3::new(x, y, z), 4, TerrainType::MengerCathedral);
        let d = f(ph.x, ph.y, ph.z);
        if floor_nearest(ph) {
            return true;
        }
        if d <= 0.0 {
            return false;
        }
        let e = 0.01;
        let n = Vec3::new(
            f(ph.x + e, ph.y, ph.z) - f(ph.x - e, ph.y, ph.z),
            f(ph.x, ph.y + e, ph.z) - f(ph.x, ph.y - e, ph.z),
            f(ph.x, ph.y, ph.z + e) - f(ph.x, ph.y, ph.z - e),
        )
        .normalize();
        (ph.y - FLOOR_Y - DEPTH) * n.dot(rd) > d * rd.y
    }

    #[test]
    fn far_floor_fixup_spares_wall_feet() {
        let start = SRC.find("void CSWater(").unwrap();
        assert!(SRC[start..].contains("floorHit = hitH < d;"));
        assert!(SRC[start..].contains(
            "floorHit = (hitH - (WATER_Y - WATER_FLOOR_Y)) * dot(WaterMengerNormal(ph), rd) > d * rd.y;"
        ));
        let toward = Vec3::new(-1.0, -0.02, 0.0).normalize();
        let away = Vec3::new(1.0, -0.02, 0.0).normalize();
        let along = Vec3::new(0.0, -0.02, 1.0).normalize();
        let (mut open, mut along_kept) = (0, 0);
        // Grazing rays (2 % down) stopped on a pillar's face 0.5-2 m over the floor: the water
        // plane under such a ray lies tens of metres behind the face, often in the open beyond,
        // and that test alone flooded the wall's foot (triangles along the waterline)
        let (mut feet, mut flooded_before) = (0, 0);
        for k in 0..64 {
            let z = 3.1 + k as f32 * 1.93;
            for i in 0..2560 {
                let x = -64.0 + i as f32 * 0.05;
                if !(pillar(x, z) && !pillar(x + 0.05, z)) {
                    continue;
                }
                for h in [0.5f32, 1.0, 2.0] {
                    let ph = Vec3::new(x + 0.06, FLOOR_Y + h, z);
                    if crate::sdf::evaluate(ph, 4, TerrainType::MengerCathedral) > 0.1 {
                        continue; // an opening at this height, not a face
                    }
                    feet += 1;
                    flooded_before += usize::from(!pillar(ph.x - (h - DEPTH) / 0.02, z));
                    assert!(!floor_nearest(ph), "{ph:?}");
                    // a ray into the face stays dry; one running away from it (down the
                    // corridor in front: the far dark line under the vanishing line) or along
                    // it reaches the water
                    assert!(!fixup_floors(ph, toward), "{ph:?}");
                    if crate::sdf::evaluate(ph, 4, TerrainType::MengerCathedral) > 0.0 {
                        open += 1; // (not inside a slab at this height: no ray stops there)
                        assert!(fixup_floors(ph, away), "{ph:?}");
                        along_kept += usize::from(fixup_floors(ph, along));
                    }
                }
            }
        }
        assert!(feet > 100 && flooded_before > feet / 10, "{flooded_before} of {feet}");
        assert!(open > 100 && along_kept * 10 > open * 9, "{along_kept} of {open}");
        // the open floor: a stopped grazing ray over it (up to 0.06 t, the far dark line) is
        // still taken down onto it
        let [x, z] = open_spot(12.0);
        for h in [0.4f32, 1.0, 2.0, 3.0] {
            assert!(floor_nearest(Vec3::new(x, FLOOR_Y + h, z)), "{h}");
        }
    }

    #[test]
    fn reflection_is_hazed_as_the_direct_view() {
        // The reflection's only fog is the cave haze over both legs, the direct view's fog at the
        // mirrored point's distance: it carries on from the wall above the waterline. A fade of
        // its own over the reflected leg bent a corridor's walls into a bright pool; one over the
        // whole path fogged it twice (a bright sheet along the far waterline)
        let start = SRC.find("float3 WaterReflection(").unwrap();
        let body = &SRC[start..start + SRC[start..].find("\n}").unwrap()];
        assert!(body.contains("float od = odCam + t * CaveHazeDensity("));
        assert!(!body.contains("smoothstep(") && !body.contains("lerp(W1Colour"));
        // a ray out of steps or range is lit as the face it ran along, as a hit is (as a wall
        // facing back it read as dark streaks down the corridor)
        assert!(!body.contains(": -r") && !body.contains("W1_WALL"));
        assert!(body.contains("c = W1Colour(n) * e;"));
        // skipped only where the camera's leg alone lets less than 1/256 through
        assert!(SRC.contains("if (reflW > 0.001 && haze < 1.0 - 1.0 / 256.0)"));
        assert!(shader_f32("WATER_REFL_MAX") >= 160.0);
    }


    // ---- shallow-water waves -----------------------------------------------------------

    fn shader_int(name: &str) -> i32 {
        shader_const("int", name).parse().unwrap_or_else(|_| panic!("{name}: int"))
    }

    /// The shader's WaterPillar (World 1's Menger cut at the water's height, every level)
    fn pillar(x: f32, z: f32) -> bool {
        let rc = |v: f32, p: f32| {
            let t = v + p * 0.5;
            t - p * (t / p).floor() - p * 0.5
        };
        let q = [rc(x + 32.0, 128.0) / 64.0, (WATER_Y + 64.0) / 64.0, rc(z + 32.0, 128.0) / 64.0];
        let o = q.map(|c| c.abs() - 1.0);
        let mut d = o.map(|c| c.max(0.0)).iter().map(|c| c * c).sum::<f32>().sqrt() + o[0].max(o[1]).max(o[2]).min(0.0);
        let mut s = 1.0f32;
        for _ in 0..4 {
            let a = q.map(|c| {
                let a = (c * s).abs();
                1.0 - (a - 2.0 * (a * 0.5).floor() - 1.0).abs()
            });
            let r = a.map(|a| (1.0 - 3.0 * a).abs());
            let m = r[0].max(r[1]).min(r[1].max(r[2])).min(r[2].max(r[0]));
            d = d.max((m - 1.0) / (3.0 * s));
            s *= 3.0;
        }
        d <= 0.0
    }

    /// An f32 rounded to the nearest half float (the RG16F state)
    fn half(x: f32) -> f32 {
        if !x.is_finite() {
            return x;
        }
        if x.abs() < 6.103_515_6e-5 {
            let step = 2f32.powi(-24);
            return (x / step).round() * step;
        }
        let b = x.to_bits();
        f32::from_bits((b + 0x0FFF + ((b >> 13) & 1)) & !0x1FFF)
    }

    /// The constants CSWaterSim runs with
    struct K {
        dx: f32,
        dt: f32,
        c2: f32,
        damp: f32,
        sponge_cells: f32,
        sponge_damp: f32,
        eta_max: f32,
        rate_max: f32,
        solid: f32,
    }

    fn k() -> &'static K {
        static K: std::sync::OnceLock<K> = std::sync::OnceLock::new();
        K.get_or_init(|| K {
            dx: shader_f32("WATER_SIM_DX"),
            dt: shader_f32("WATER_SIM_DT"),
            c2: shader_f32("WATER_SIM_C2"),
            damp: shader_f32("WATER_SIM_DAMP"),
            sponge_cells: shader_f32("WATER_SPONGE_CELLS"),
            sponge_damp: shader_f32("WATER_SPONGE_DAMP"),
            eta_max: shader_f32("WATER_ETA_MAX"),
            rate_max: shader_f32("WATER_RATE_MAX"),
            solid: shader_f32("WATER_SIM_SOLID"),
        })
    }

    /// The pillar cells of an n x n grid at `origin` (row z)
    fn mask(n: i32, origin: [i32; 2]) -> Vec<bool> {
        (0..n * n)
            .map(|i| pillar((origin[0] + i % n) as f32 * SIM_DX + 0.5 * SIM_DX, (origin[1] + i / n) as f32 * SIM_DX + 0.5 * SIM_DX))
            .collect()
    }

    /// A CPU copy of CSWaterSim on an n x n grid (the shader's is SIM_N): one step from
    /// `prev` (eta, rate per cell, row z) for the grid at `origin` (its pillar cells `solid`),
    /// shifted / cleared / with the sources as the root constants and the cbuffer give them;
    /// `sponge` false leaves the absorbing band out (to measure what it absorbs)
    #[allow(clippy::too_many_arguments)]
    fn step(
        n: i32,
        solid: &[bool],
        prev: &[[f32; 2]],
        origin: [i32; 2],
        shift: [i32; 2],
        clear: bool,
        wake: Option<([f32; 4], f32, f32)>,
        ring: Option<([f32; 2], f32, f32)>,
        sponge: bool,
    ) -> Vec<[f32; 2]> {
        let k = k();
        let at = |cx: i32, cz: i32| -> [f32; 2] {
            let (sx, sz) = (cx + shift[0], cz + shift[1]);
            if clear || sx < 0 || sz < 0 || sx >= n || sz >= n {
                [0.0, 0.0]
            } else {
                prev[(sz * n + sx) as usize]
            }
        };
        let mut out = vec![[0.0f32; 2]; (n * n) as usize];
        for cz in 0..n {
            for cx in 0..n {
                let x = (origin[0] as f32 + cx as f32 + 0.5) * k.dx;
                let z = (origin[1] as f32 + cz as f32 + 0.5) * k.dx;
                let o = &mut out[(cz * n + cx) as usize];
                if solid[(cz * n + cx) as usize] {
                    *o = [0.0, k.solid];
                    continue;
                }
                let [mut eta, mut rate] = at(cx, cz);
                let mut lap = 0.0;
                for (ox, oz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let nb = at(cx + ox, cz + oz);
                    lap += if nb[1] > 2.0 { 0.0 } else { nb[0] - eta };
                }
                lap /= k.dx * k.dx;
                let e = cx.min(cz).min(n - 1 - cx).min(n - 1 - cz) as f32;
                let sp = if sponge { (1.0 - e / k.sponge_cells).clamp(0.0, 1.0).powi(2) } else { 0.0 };
                rate = (rate + k.dt * k.c2 * lap) / (1.0 + k.dt * (k.damp + k.sponge_damp * sp));
                eta = (eta + k.dt * rate) / (1.0 + k.dt * k.sponge_damp * 0.5 * sp);
                if let Some((seg, amp, w)) = wake {
                    let bump = |c: [f32; 2], len: [f32; 2]| {
                        let h = [len[0] * 0.5, len[1] * 0.5];
                        let q = [x - c[0], z - c[1]];
                        let t = ((q[0] * h[0] + q[1] * h[1]) / (h[0] * h[0] + h[1] * h[1]).max(1e-8)).clamp(-1.0, 1.0);
                        let d = [q[0] - h[0] * t, q[1] - h[1] * t];
                        (-(d[0] * d[0] + d[1] * d[1]) / (w * w)).exp()
                    };
                    let len = [seg[2] - seg[0], seg[3] - seg[1]];
                    eta += amp * (bump([seg[2], seg[3]], len) - bump([seg[0], seg[1]], len));
                }
                if let Some((c, amp, w)) = ring {
                    let r2 = ((x - c[0]).powi(2) + (z - c[1]).powi(2)) / (w * w);
                    eta += amp * (1.0 - r2) * (-r2).exp();
                }
                eta = if eta.abs() < 1.0 { eta.clamp(-k.eta_max, k.eta_max) } else { 0.0 };
                rate = if rate.abs() < 100.0 { rate.clamp(-k.rate_max, k.rate_max) } else { 0.0 };
                *o = [half(eta), half(rate)];
            }
        }
        out
    }

    /// Sum of eta and of eta^2 over the fluid cells
    fn volume_energy(g: &[[f32; 2]]) -> (f32, f32) {
        g.iter().filter(|c| c[1] < 2.0).fold((0.0, 0.0), |(v, e), c| (v + c[0], e + c[0] * c[0]))
    }

    /// An open place of the flooded floor (no pillar within `r` m of it)
    fn open_spot(r: f32) -> [f32; 2] {
        for i in 0..400 {
            let (x, z) = (3.0 + i as f32 * 1.37, 5.0 + i as f32 * 0.73);
            let clear = (0..64).all(|a| {
                let ang = a as f32 * std::f32::consts::TAU / 64.0;
                (1..=8).all(|j| !pillar(x + ang.cos() * r * j as f32 / 8.0, z + ang.sin() * r * j as f32 / 8.0))
            });
            if clear {
                return [x, z];
            }
        }
        panic!("no open spot");
    }

    #[test]
    fn sim_matches_the_shader() {
        assert_eq!(shader_int("WATER_SIM_N"), SIM_N);
        assert_eq!(shader_f32("WATER_SIM_DX"), SIM_DX);
        assert!((shader_f32("WATER_SIM_DT") - SIM_DT).abs() < 1e-8);
        assert_eq!(shader_int("WATER_SIM_CLEAR") as u32, SIM_CLEAR);
        assert_eq!(shader_int("WATER_SIM_RING") as u32, SIM_RING);
        // c^2 = g h over this water's depth
        assert!((shader_f32("WATER_SIM_C2") - 9.81 * DEPTH).abs() < 1e-3);
        // 0.25-0.35 m cells, 128-256 of them, whole cells per 256 m (the floating-origin shift)
        assert!((0.25..=0.35).contains(&SIM_DX) && (128..=256).contains(&SIM_N));
        assert_eq!((256.0 / SIM_DX).fract(), 0.0);
        assert!((2..=4).contains(&SIM_MAX_STEPS));
        // the pillar marker is out of the rate's clamp
        assert!(shader_f32("WATER_SIM_SOLID") > 2.0 && shader_f32("WATER_RATE_MAX") < 2.0);
    }

    /// CFL: c dt / dx at most 1/sqrt(2) (2D, symplectic Euler) - well under it
    #[test]
    fn sim_step_is_within_cfl() {
        let c = shader_f32("WATER_SIM_C2").sqrt();
        let cfl = c * SIM_DT / SIM_DX;
        eprintln!("c {c:.3} m/s, CFL {cfl:.3}");
        assert!((1.80..=1.90).contains(&c));
        // (0.6 is itself under 1/sqrt 2)
        assert!(cfl <= 0.6);
    }

    #[test]
    fn grid_follows_by_whole_cells() {
        // the ball's cell in the middle, whole cells, exact across the 256 m shift
        assert_eq!(grid_origin(Vec3::new(0.1, 0.0, -0.1)), [-128, -129]);
        assert_eq!(grid_origin(Vec3::new(10.24, -127.0, 3.0)), [40 - 128, 12 - 128]);
        let mut w = Water::new();
        let mut p = FrameParams::default();
        w.fill(&mut p, 0, -126.0, true, SIM_DT);
        let ball = Vec3::new(300.3, -127.5, -20.6);
        let plan = w.sim(&mut p, ball, 0.5, SIM_DT, true);
        assert_eq!(plan.steps, 1);
        assert_eq!(plan.flags & SIM_CLEAR, SIM_CLEAR);
        assert_eq!([p.water_grid[0] as i32, p.water_grid[1] as i32], grid_origin(ball));
        // 0.3 m on: one cell, a whole-cell shift of the state
        let ball2 = ball + Vec3::new(0.3, 0.0, -0.05);
        w.fill(&mut p, 0, -126.0, true, SIM_DT);
        let plan = w.sim(&mut p, ball2, 0.5, SIM_DT, false);
        assert_eq!(plan.shift, [grid_origin(ball2)[0] - grid_origin(ball)[0], grid_origin(ball2)[1] - grid_origin(ball)[1]]);
        assert_eq!(plan.flags & SIM_CLEAR, 0);
        // the floating-origin shift: 1024 cells, no shift of the state, no clear, the wake's
        // start moved along
        let delta = Vec3::new(-256.0, 0.0, 0.0);
        w.shift(delta);
        let before = [p.water_grid[0] as i32, p.water_grid[1] as i32];
        w.fill(&mut p, 0, -126.0, true, SIM_DT);
        let plan = w.sim(&mut p, ball2 + delta, 0.5, SIM_DT, false);
        assert_eq!(plan.shift, [0, 0]);
        assert_eq!(plan.flags, 0);
        assert_eq!([p.water_grid[0] as i32, p.water_grid[1] as i32], [before[0] - 1024, before[1]]);
        assert_eq!([p.water_seg[0], p.water_seg[1]], [ball2.x - 256.0, ball2.z]);
        // and the shader's cell centres stay on the same pillar mask (whole 128 m cells)
        for i in 0..200 {
            let x = (i as f32 + 0.5) * SIM_DX;
            assert_eq!(pillar(x, 7.125), pillar(x - 256.0, 7.125));
        }
    }

    #[test]
    fn sim_steps_at_60_hz_capped_and_held() {
        let mut w = Water::new();
        let mut p = FrameParams::default();
        let ball = Vec3::new(1.0, -127.5, 2.0);
        let run = |w: &mut Water, p: &mut FrameParams, dt: f32, reset: bool| {
            *p = FrameParams::default();
            w.fill(p, 0, -126.0, true, dt);
            w.sim(p, ball, 0.5, dt, reset)
        };
        // 120 fps: a step every other frame; CSWater carries the heights ahead in between
        assert_eq!(run(&mut w, &mut p, 1.0 / 120.0, true).steps, 0);
        assert_eq!(p.water[3], 0.0); // nothing to add before the first step
        assert_eq!(run(&mut w, &mut p, 1.0 / 120.0, false).steps, 1);
        assert_eq!(p.water[3], 1.0);
        assert_eq!(run(&mut w, &mut p, 1.0 / 120.0, false).steps, 0);
        assert!((p.water_grid[3] - 1.0 / 120.0).abs() < 1e-6);
        // a long frame: at most SIM_MAX_STEPS, the rest dropped
        assert_eq!(run(&mut w, &mut p, 0.1, false).steps, SIM_MAX_STEPS);
        assert!(p.water_grid[3] < SIM_DT);
        // F7 (dt 0): no step, the waves held as they are
        let plan = run(&mut w, &mut p, 0.0, false);
        assert_eq!(plan.steps, 0);
        assert_eq!(p.water[3], 1.0);
        // the plan's ping-pong: step i reads (read + i) % 2, the state ends in state()
        let plan = SimPlan { read: 1, steps: 3, shift: [2, -1], flags: SIM_RING };
        assert_eq!(plan.state(), 0);
        assert_eq!(plan.consts(0), [2, (-1i32) as u32, SIM_RING, 0]);
        assert_eq!(plan.consts(2), [0, 0, 0, 2]);
    }

    /// Flat after a warp / respawn / world switch / resize and when the gate opens; nothing
    /// recorded with the gate shut; a ring goes into the next step only
    #[test]
    fn sim_clears_and_skips() {
        let mut w = Water::new();
        let mut p = FrameParams::default();
        let ball = Vec3::new(1.0, -127.5, 2.0);
        let frame = |w: &mut Water, eye: f32, reset: bool| {
            let mut p = FrameParams::default();
            w.fill(&mut p, 0, eye, true, SIM_DT);
            (w.sim(&mut p, ball, 0.5, SIM_DT, reset), p)
        };
        let (plan, _) = frame(&mut w, -126.0, false);
        assert_eq!(plan.flags & SIM_CLEAR, SIM_CLEAR); // the gate opened
        let (plan, _) = frame(&mut w, -126.0, false);
        assert_eq!(plan.flags & SIM_CLEAR, 0);
        let (plan, _) = frame(&mut w, -126.0, true); // a warp
        assert_eq!(plan.flags & SIM_CLEAR, SIM_CLEAR);
        // the gate shut (the U view): no step, empty rows; open again: flat
        let (plan, q) = frame(&mut w, -49.75, false);
        assert_eq!(plan.steps, 0);
        assert_eq!((q.water, q.water_grid, q.water_seg, q.water_src, q.water_ring), ([0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4], [0.0; 4]));
        let (plan, _) = frame(&mut w, -126.0, false);
        assert_eq!(plan.flags & SIM_CLEAR, SIM_CLEAR);
        // H / the look off: the same as the gate shut
        w.fill(&mut p, 0, -126.0, false, SIM_DT);
        assert_eq!(w.sim(&mut p, ball, 0.5, SIM_DT, false).steps, 0);
        // a ring: in the next step's flags and rows, once
        let (_, _) = frame(&mut w, -126.0, false);
        w.splash(ball, Splash::Entry(6.0));
        let (plan, q) = frame(&mut w, -126.0, false);
        assert_eq!(plan.flags & SIM_RING, SIM_RING);
        assert!(q.water_src[2] < 0.0 && q.water_src[3] > 0.0 && q.water_ring[0] == ball.x);
        let (plan, _) = frame(&mut w, -126.0, false);
        assert_eq!(plan.flags & SIM_RING, 0);
        // the wake: only with the ball's bottom in the water
        assert_eq!(wake(WATER_Y + 0.6, 0.5).0, 0.0);
        let (a_floor, w_floor) = wake(FLOOR_Y + 0.5, 0.5);
        let (a_half, _) = wake(WATER_Y + 0.4, 0.5);
        assert!(a_floor > a_half && a_half > 0.0 && w_floor >= 0.2);
    }

    /// Every source adds no net volume, and a ring dies away without blowing up
    #[test]
    fn sim_sources_hold_no_volume_and_decay() {
        let n = 96;
        let spot = open_spot(13.0);
        let origin = [(spot[0] / SIM_DX) as i32 - n / 2, (spot[1] / SIM_DX) as i32 - n / 2];
        let m = mask(n, origin);
        let flat = vec![[0.0f32; 2]; (n * n) as usize];
        let ring = step(n, &m, &flat, origin, [0, 0], true, None, Some((spot, -0.05, 0.6)), true);
        let (v, e) = volume_energy(&ring);
        assert!(e > 0.0 && v.abs() < 0.01 * ring.iter().map(|c| c[0].abs()).sum::<f32>(), "ring volume {v}");
        let seg = [spot[0] - 0.4, spot[1], spot[0] + 0.4, spot[1] + 0.1];
        let wk = step(n, &m, &flat, origin, [0, 0], true, Some((seg, 0.03, 0.4)), None, true);
        let (v, _) = volume_energy(&wk);
        assert!(v.abs() < 0.01 * wk.iter().map(|c| c[0].abs()).sum::<f32>(), "wake volume {v}");
        // the ring runs out and fades: no NaN, energy falling, a few % left after 8 s
        let mut g = ring;
        let e0 = volume_energy(&g).1;
        for _ in 0..480 {
            g = step(n, &m, &g, origin, [0, 0], false, None, None, true);
        }
        assert!(g.iter().all(|c| c[0].is_finite() && c[1].is_finite()));
        let e8 = volume_energy(&g).1;
        assert!(e8 < e0 * 0.05, "energy {e0} -> {e8}");
    }

    /// The absorbing band: a wave that reaches the edge leaves far less behind than at a bare
    /// edge (which reflects it)
    #[test]
    fn sim_edge_absorbs() {
        let n = 64;
        let spot = open_spot(9.0);
        let origin = [(spot[0] / SIM_DX) as i32 - n / 2, (spot[1] / SIM_DX) as i32 - n / 2];
        let m = mask(n, origin);
        let flat = vec![[0.0f32; 2]; (n * n) as usize];
        let run = |sponge: bool| {
            let mut g = step(n, &m, &flat, origin, [0, 0], true, None, Some((spot, -0.05, 0.6)), sponge);
            // 8 m to the edge at 1.85 m/s: out and back by ~9 s
            for _ in 0..540 {
                g = step(n, &m, &g, origin, [0, 0], false, None, None, sponge);
            }
            volume_energy(&g).1
        };
        let (absorbed, bare) = (run(true), run(false));
        eprintln!("energy left: sponge {absorbed:.3e}, bare edge {bare:.3e}");
        assert!(absorbed < bare * 0.2);
    }

    /// The pillars: their cells hold 0 and the marker whatever comes, the fluid's volume is
    /// kept round them (Neumann: nothing flows into a pillar) while a ring reflects off them
    #[test]
    fn sim_reflects_off_pillars() {
        let n = 96;
        // a place with pillars in reach: a spot next to one
        let mut spot = [0.0f32; 2];
        'find: for i in 0..2000 {
            let (x, z) = (1.0 + i as f32 * 0.61, 2.0 + i as f32 * 0.37);
            if !pillar(x, z) && pillar(x + 2.0, z) && !pillar(x - 2.0, z) {
                spot = [x, z];
                break 'find;
            }
        }
        assert!(spot != [0.0, 0.0]);
        let origin = [(spot[0] / SIM_DX) as i32 - n / 2, (spot[1] / SIM_DX) as i32 - n / 2];
        let m = mask(n, origin);
        let flat = vec![[0.0f32; 2]; (n * n) as usize];
        let mut g = step(n, &m, &flat, origin, [0, 0], true, None, Some((spot, 0.04, 0.5)), false);
        let solid: Vec<bool> = g.iter().map(|c| c[1] > 2.0).collect();
        assert!(solid.iter().any(|&s| s) && solid.iter().any(|&s| !s));
        let v0 = volume_energy(&g).0;
        let marker = [0.0, k().solid];
        // before the wave reaches the bare edge (12 m at 1.85 m/s)
        for _ in 0..300 {
            g = step(n, &m, &g, origin, [0, 0], false, None, None, false);
            for (c, &s) in g.iter().zip(&solid) {
                if s {
                    assert_eq!(*c, marker);
                }
            }
        }
        let v1 = volume_energy(&g).0;
        assert!((v1 - v0).abs() < 0.02, "volume {v0} -> {v1}");
        // the reflection: the field on the ring's side of the pillar differs from the same
        // ring with the pillar's cells left open (mirror the open side: x < spot)
        let k = k();
        let cell = |x: f32, z: f32| (((z / k.dx) as i32 - origin[1]) * n + ((x / k.dx) as i32 - origin[0])) as usize;
        let back = g[cell(spot[0] - 1.0, spot[1])][0];
        let front = g[cell(spot[0] + 1.0, spot[1])][0];
        assert!(g.iter().all(|c| c[0].is_finite()));
        eprintln!("eta 1 m behind {back:.5}, 1 m toward the pillar {front:.5}");
        assert!((front - back).abs() > 1e-5);
    }

    /// The state follows the grid by whole cells: a shifted step is the same step read one
    /// cell over, and cells new at the edge start flat; a clear ignores whatever was there
    #[test]
    fn sim_shift_and_clear() {
        let n = 48;
        let spot = open_spot(7.0);
        let origin = [(spot[0] / SIM_DX) as i32 - n / 2, (spot[1] / SIM_DX) as i32 - n / 2];
        let m = mask(n, origin);
        let flat = vec![[0.0f32; 2]; (n * n) as usize];
        let mut g = step(n, &m, &flat, origin, [0, 0], true, None, Some((spot, -0.04, 0.5)), true);
        for _ in 0..30 {
            g = step(n, &m, &g, origin, [0, 0], false, None, None, true);
        }
        let moved = [origin[0] + 3, origin[1] - 2];
        // (no sponge: it is tied to the grid, not to the place)
        let a = step(n, &m, &g, origin, [0, 0], false, None, None, false);
        let b = step(n, &mask(n, moved), &g, moved, [3, -2], false, None, None, false);
        for cz in 0..n {
            for cx in 0..n {
                let (sx, sz) = (cx + 3, cz - 2);
                let got = b[(cz * n + cx) as usize];
                if sx >= 1 && sz >= 1 && sx < n - 1 && sz < n - 1 {
                    assert_eq!(got, a[(sz * n + sx) as usize], "cell {cx},{cz}");
                } else if sx < 0 || sz < 0 || sx >= n || sz >= n {
                    assert!(got[0].abs() < 1e-9 && (got[1] == 0.0 || got[1] > 2.0), "new cell {cx},{cz}: {got:?}");
                }
            }
        }
        // a clear starts flat even over garbage (NaN)
        let junk = vec![[f32::NAN, f32::NAN]; (n * n) as usize];
        let c = step(n, &m, &junk, origin, [5, 5], true, None, None, true);
        assert!(c.iter().all(|v| v[0] == 0.0 && (v[1] == 0.0 || v[1] > 2.0)));
        // and NaN that slipped in without a clear comes out finite
        let c = step(n, &m, &junk, origin, [0, 0], false, None, None, true);
        assert!(c.iter().all(|v| v[0].is_finite() && v[1].is_finite()));
    }

    /// The 2D mask CSWaterSim uses is World 1's 3D field at the water's height, cell for cell
    #[test]
    fn pillar_mask_is_the_field_at_the_water() {
        let mut solid = 0;
        let mut total = 0;
        // (a whole 128 m cell, every other cell centre each way)
        for k in 0..256 {
            for i in 0..256 {
                let (x, z) = ((2.0 * i as f32 + 0.5) * SIM_DX - 32.0, (2.0 * k as f32 + 1.5) * SIM_DX + 17.0);
                let field = crate::sdf::evaluate(Vec3::new(x, WATER_Y, z), 4, TerrainType::MengerCathedral) <= 0.0;
                assert_eq!(pillar(x, z), field, "({x}, {z})");
                solid += usize::from(field);
                total += 1;
            }
        }
        // pillars and open water both (the pillars' feet are a few percent of the floor)
        assert!(solid > total / 100 && solid < total / 2, "{solid} of {total}");
    }

    #[test]
    fn contact_fires_entries_and_exits() {
        let r = 0.5;
        let up = Vec3::new(0.0, 4.0, 0.0);
        let down = Vec3::new(0.0, -6.0, 0.0);
        let at = |bottom: f32| Vec3::new(3.0, bottom + r, 4.0);
        let mut c = Contact::new();
        // the first step after the spawn snaps (no splash for starting in the water)
        assert_eq!(c.update(0, at(FLOOR_Y), r, Vec3::ZERO, Vec3::ZERO, 0.0, true), None);
        assert!(c.wet);
        // a jump out: an exit with the speed up
        assert_eq!(c.update(0, at(WATER_Y + 0.1), r, up, up, 1.0, false), Some((Splash::Exit(4.0), true)));
        // and back in: an entry with the speed down (before the floor stops it)
        assert_eq!(c.update(0, at(FLOOR_Y), r, down, Vec3::ZERO, 1.6, false), Some((Splash::Entry(6.0), true)));
        // a bounce just over the surface is still in the water (no chatter)
        assert_eq!(c.update(0, at(WATER_Y + 0.02), r, up, up, 1.7, false), None);
        // the cooldown: an exit and an entry again at once ring, but their sounds wait
        assert_eq!(c.update(0, at(WATER_Y + 0.1), r, up, up, 1.75, false), Some((Splash::Exit(4.0), true)));
        assert_eq!(c.update(0, at(FLOOR_Y), r, down, Vec3::ZERO, 1.7, false).map(|e| e.1), Some(false));
        assert_eq!(c.update(0, at(WATER_Y + 0.1), r, up, up, 1.8, false).map(|e| e.1), Some(false));
        assert_eq!(c.update(0, at(FLOOR_Y), r, down, Vec3::ZERO, 2.0, false).map(|e| e.1), Some(true));
        // a slow drop in: a ring, no sound
        let slow = Vec3::new(0.0, -0.5, 0.0);
        c.update(0, at(WATER_Y + 0.2), r, up, up, 3.0, false);
        assert_eq!(c.update(0, at(FLOOR_Y), r, slow, Vec3::ZERO, 4.0, false), Some((Splash::Entry(0.5), false)));
        // a warp out of the water and back (or a world switch): no splash either way
        assert_eq!(c.update(0, at(-40.0), r, down, down, 5.0, true), None);
        assert_eq!(c.update(0, at(FLOOR_Y), r, down, down, 5.1, true), None);
        assert_eq!(c.update(1, at(FLOOR_Y), r, down, down, 6.0, true), None);
        // World 2 / 3: never in water at any height
        assert_eq!(c.update(1, at(FLOOR_Y), r, down, down, 7.0, false), None);
        assert!(!c.wet);
        // the wading level
        assert!((wading(0, FLOOR_Y + r, r) - 1.0).abs() < 1e-4);
        assert_eq!(wading(0, WATER_Y + r + 0.1, r), 0.0);
        assert_eq!(wading(2, FLOOR_Y + r, r), 0.0);
    }
}
