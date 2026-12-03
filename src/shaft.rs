//! Light shafts (exp/cave-lightshafts): the CPU side of the 2D screen-space light curtains of
//! shaders/fractal_voxel.hlsl (CSShaftMask, CSShaftBlur x 3 and CSToneMap's AddShafts).
//!
//! - The gate (0..1) decides where they exist at all. In the open the whole sky is in view and a
//!   streaked sky would only be a glow, so they are kept for what the reference images show:
//!   light falling into a dark space through an opening.
//!   - World 3 (Gyroid caverns): the enclosure of the acoustic probe (src/acoustics.rs: 14 voxel
//!     rays from the ball, the CPU's view of the sky visibility the shaders bake on the GPU)
//!   - World 1 (Menger): the ball's depth below the surface (y = 0): the halls underground
//!   - World 2: never
//!
//!   Times the time of day (none at blue hour). Smoothed over SMOOTH_S, so walking in or out
//!   never pops; snapped on a warp / respawn / world switch. Below GATE_MIN the gate is exactly
//!   0 and main.rs records none of the shaft passes (the open-air frame runs none of it); above
//!   it the strength starts from 0 again (no step at the threshold).
//! - The streak direction: the direction to the sun in clip space (x, y, w). The shader takes
//!   V = sun.xy - p * sun.w at the screen point p, which is the projected sun direction plus a
//!   radial part weighted by w = dot(camera forward, sun): toward the sun where it is in front,
//!   the plain projected direction at 90 deg, away from the antisolar point behind; continuous
//!   all the way round, with no division (the tests below hold a CPU copy).
//! - The tint per world and time of day: clean white at noon, warm late in the day, soft gold at
//!   the golden hour; World 1's halls a pale cool skylight.

use crate::d3d12::FrameParams;
use crate::math::{Mat4, Vec3};

/// Smoothing time constant of the gate (s)
const SMOOTH_S: f32 = 0.6;
/// Below this the gate is shut: no shaft passes are recorded
pub const GATE_MIN: f32 = 0.01;
/// World 1: the gate opens between these depths of the ball below y = 0 (m) - under the street
/// level and the shallow wells, into the halls
const W1_DEPTH: (f32, f32) = (8.0, 20.0);
/// World 3: the gate opens over this range of the probe's enclosure (measured on the terrain,
/// src/acoustics.rs: open-sky spots median 0.12, q90 0.44; roofed caves q10 0.54, median 0.69)
const W3_ENCLOSURE: (f32, f32) = (0.5, 0.8);
/// Time-of-day weight: MORNING LIGHT, HIGH NOON, LATE AFTERNOON, GOLDEN HOUR, BLUE HOUR
const TIME_WEIGHT: [f32; 5] = [0.85, 1.0, 0.95, 0.85, 0.0];
/// Strength per world (exposed units per unit of the mask, before the shader's soft ceiling;
/// World 2 has none)
const STRENGTH: [f32; 3] = [0.6, 0.0, 0.6];
/// World 3's strength factor per time of day (as TIME_WEIGHT). The low golden-hour sun never
/// reaches into the caves (a CPU search over the roofed spots: none of 764 sees it, where the
/// noon sun reaches 94 of the 445 with the gate open), so its curtains come from the sky glow
/// in the openings alone, far from the sun (the mask's base sun weight): lifted so the gold
/// shows. The shader's soft ceiling still bounds the light. (World 1's halls look straight up
/// at any time and keep 1.)
const W3_TIME_BOOST: [f32; 5] = [1.0, 1.0, 1.0, 3.0, 3.0];
/// Tints (normalised to luminance 1 in `tint`), per time of day as in TIME_WEIGHT
const TINT_W1: [[f32; 3]; 5] = [
    [0.90, 0.98, 1.00],
    [0.86, 0.98, 1.00],
    [0.92, 0.98, 1.00],
    [1.00, 0.97, 0.92],
    [0.80, 0.92, 1.00],
];
const TINT_CAVE: [[f32; 3]; 5] = [
    [1.00, 0.97, 0.92],
    [1.00, 0.99, 0.96],
    [1.00, 0.90, 0.74],
    [1.00, 0.78, 0.50],
    [0.80, 0.88, 1.00],
];

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The gate of a place before smoothing: world `world`, the ball's height `ball_y` (absolute:
/// the floating origin shifts only x / z) and the probe's smoothed enclosure
pub fn place_gate(world: usize, ball_y: f32, enclosure: f32) -> f32 {
    match world {
        0 => smoothstep(W1_DEPTH.0, W1_DEPTH.1, -ball_y),
        2 => smoothstep(W3_ENCLOSURE.0, W3_ENCLOSURE.1, enclosure),
        _ => 0.0,
    }
}

/// Phase table value at the continuous time of day `tod` (0..4, WorldState::tod_progress)
fn at_tod<T: Copy>(table: &[T; 5], tod: f32, mix: impl Fn(T, T, f32) -> T) -> T {
    let t = tod.clamp(0.0, 4.0);
    let i = (t.floor() as usize).min(3);
    mix(table[i], table[i + 1], t - i as f32)
}

/// The time-of-day weight (0 at blue hour)
pub fn time_weight(tod: f32) -> f32 {
    at_tod(&TIME_WEIGHT, tod, |a, b, t| a + (b - a) * t)
}

/// The strength of world `world` at time of day `tod` (before the gate)
pub fn strength(world: usize, tod: f32) -> f32 {
    let boost = if world == 2 { at_tod(&W3_TIME_BOOST, tod, |a, b, t| a + (b - a) * t) } else { 1.0 };
    STRENGTH[world.min(2)] * boost
}

/// The tint of world `world` at time of day `tod`, luminance 1
pub fn tint(world: usize, tod: f32) -> [f32; 3] {
    let table = if world == 0 { &TINT_W1 } else { &TINT_CAVE };
    let c = at_tod(table, tod, |a: [f32; 3], b: [f32; 3], t| std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t));
    let l = luma(c).max(1e-3);
    [c[0] / l, c[1] / l, c[2] / l]
}

/// The gate as recorded: exactly 0 up to GATE_MIN, from 0 to 1 above it
pub fn effective(gate: f32) -> f32 {
    if gate <= GATE_MIN {
        0.0
    } else {
        ((gate - GATE_MIN) / (1.0 - GATE_MIN)).min(1.0)
    }
}

/// The direction to the sun in clip space (w = 0 input: a direction, the camera position drops
/// out). x, y and w are what the shader uses
pub fn sun_clip(view_proj: &Mat4, sun: Vec3) -> [f32; 4] {
    let v = [sun.x, sun.y, sun.z, 0.0];
    std::array::from_fn(|r| (0..4).map(|c| view_proj.at(r, c) * v[c]).sum())
}

/// The smoothed gate of the place the ball is in
pub struct Shafts {
    gate: f32,
    primed: bool,
}

impl Shafts {
    pub fn new() -> Self {
        Shafts { gate: 0.0, primed: false }
    }

    /// Jump to the next place's gate (warp, respawn, world switch, resize)
    pub fn reset(&mut self) {
        self.primed = false;
    }

    /// Advance the smoothing toward this frame's place gate; returns the smoothed gate
    pub fn update(&mut self, world: usize, ball_y: f32, enclosure: f32, dt: f32) -> f32 {
        let target = place_gate(world, ball_y, enclosure);
        if self.primed {
            self.gate += (target - self.gate) * (1.0 - (-dt.max(0.0) / SMOOTH_S).exp());
        } else {
            self.gate = target;
            self.primed = true;
        }
        self.gate
    }
}

/// Fill the shaft rows of `params` (after world::apply_visuals: it sets the sun direction).
/// `gate`: the smoothed place gate (0 turns them off: the look off, development builds' B).
/// shaft_tint.w > 0 means record the shaft passes this frame. Returns the gate as recorded
/// (with the time of day; 0: shut).
pub fn fill(params: &mut FrameParams, world: usize, tod: f32, gate: f32, view_proj: &Mat4) -> f32 {
    let strength = strength(world, tod);
    let g = effective(gate * time_weight(tod));
    if g <= 0.0 || strength <= 0.0 {
        params.shaft_sun = [0.0; 4];
        params.shaft_tint = [0.0; 4];
        return 0.0;
    }
    let t = tint(world, tod);
    let sun = Vec3::new(params.sun_dir[0], params.sun_dir[1], params.sun_dir[2]);
    params.shaft_sun = sun_clip(view_proj, sun);
    params.shaft_tint = [t[0], t[1], t[2], strength * g];
    g
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acoustics::tests::{field, measure, spots};
    use crate::sdf::TerrainType;
    use crate::world::WorldState;

    const SRC: &str = include_str!("../shaders/fractal_voxel.hlsl");

    /// `static const float NAME = value;` from the shader
    fn shader_f32(name: &str) -> f32 {
        let line = SRC
            .lines()
            .find(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                w.len() > 4 && w[0] == "static" && w[1] == "const" && w[2] == "float" && w[3] == name && w[4] == "="
            })
            .unwrap_or_else(|| panic!("{name} in the shader"));
        line.split('=').nth(1).unwrap().split(';').next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{name}: number"))
    }

    /// (SHAFT_SPAN, SHAFT_MAX_LEN) of the shader, parsed once
    fn streak_consts() -> (f32, f32) {
        static C: std::sync::OnceLock<(f32, f32)> = std::sync::OnceLock::new();
        *C.get_or_init(|| (shader_f32("SHAFT_SPAN"), shader_f32("SHAFT_MAX_LEN")))
    }

    /// CPU copy of the shader's ShaftStreak: the whole streak at `uv` in shaft texels
    fn streak(sun: [f32; 4], uv: [f32; 2], size: [f32; 2]) -> [f32; 2] {
        let (span, max_len) = streak_consts();
        let ndc = [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0];
        let v = [sun[0] - ndc[0] * sun[3], sun[1] - ndc[1] * sun[3]];
        let px = [v[0] * 0.5 * span * size[0], -v[1] * 0.5 * span * size[1]];
        let len = (px[0] * px[0] + px[1] * px[1]).sqrt();
        let k = (max_len * size[1] / len.max(1e-4)).min(1.0);
        [px[0] * k, px[1] * k]
    }

    fn len(v: [f32; 2]) -> f32 {
        (v[0] * v[0] + v[1] * v[1]).sqrt()
    }

    /// The game's camera matrices (60 deg, 16:9) for a yaw / pitch, at the origin
    fn view_proj(yaw_deg: f32, pitch_deg: f32) -> Mat4 {
        let (sy, cy) = yaw_deg.to_radians().sin_cos();
        let (sp, cp) = pitch_deg.to_radians().sin_cos();
        let fwd = Vec3::new(sy * cp, sp, cy * cp);
        Mat4::perspective_lh(60f32.to_radians(), 16.0 / 9.0, 0.3, 3000.0) * Mat4::look_to_lh(Vec3::ZERO, fwd, Vec3::UP)
    }

    fn sun_at(elev_deg: f32) -> Vec3 {
        let (s, c) = elev_deg.to_radians().sin_cos();
        Vec3::new(0.0, s, c) // azimuth +Z
    }

    /// 1080p fullscreen: internal 1440 x 810, the shaft textures 1/4 of that
    const SIZE: [f32; 2] = [360.0, 203.0];

    #[test]
    fn streak_follows_the_sun_in_front_at_the_side_and_behind() {
        let sun = sun_at(0.0);
        // in front: nothing at the sun's own screen point, toward it elsewhere
        let s = sun_clip(&view_proj(0.0, 0.0), sun);
        assert!(s[3] > 0.99);
        assert!(len(streak(s, [0.5, 0.5], SIZE)) < 1e-3);
        let l = streak(s, [0.25, 0.5], SIZE);
        assert!(l[0] > 1.0 && l[1].abs() < 1e-3, "left of the sun: toward it {l:?}");
        let b = streak(s, [0.5, 0.8], SIZE);
        assert!(b[1] < -1.0 && b[0].abs() < 1e-3, "below the sun: up {b:?}");
        // 90 deg to the right (camera facing -X): the same projected direction everywhere
        let s = sun_clip(&view_proj(-90.0, 0.0), sun);
        assert!(s[3].abs() < 1e-5 && s[0] > 0.5);
        let a = streak(s, [0.1, 0.2], SIZE);
        let c = streak(s, [0.9, 0.9], SIZE);
        assert!(a[0] > 1.0 && (a[0] - c[0]).abs() < 1e-3 && (a[1] - c[1]).abs() < 1e-3, "{a:?} {c:?}");
        // behind: away from the antisolar point (the screen centre)
        let s = sun_clip(&view_proj(180.0, 0.0), sun);
        assert!(s[3] < -0.99);
        assert!(len(streak(s, [0.5, 0.5], SIZE)) < 1e-3);
        let l = streak(s, [0.25, 0.5], SIZE);
        assert!(l[0] < -1.0 && l[1].abs() < 1e-3, "{l:?}");
    }

    /// No NaN / infinity and never longer than the clamp: every yaw, pitch, sun height and screen
    /// point, including the sun exactly ahead (zero vector) and exactly at 90 deg (w = 0)
    #[test]
    fn streak_is_finite_and_clamped() {
        let max = shader_f32("SHAFT_MAX_LEN") * SIZE[1] + 1e-3;
        for elev in [0.0, 13.0, 26.0, 36.0, 64.0, 89.9] {
            let sun = sun_at(elev);
            for yaw in (0..360).map(|d| d as f32) {
                for pitch in [-60.0, -20.0, 0.0, elev, 40.0, 75.0] {
                    let s = sun_clip(&view_proj(yaw, pitch), sun);
                    for j in 0..=8 {
                        for i in 0..=8 {
                            let v = streak(s, [i as f32 / 8.0, j as f32 / 8.0], SIZE);
                            assert!(v[0].is_finite() && v[1].is_finite(), "yaw {yaw} pitch {pitch} elev {elev}");
                            assert!(len(v) <= max, "{} > {max}", len(v));
                        }
                    }
                }
            }
        }
    }

    /// A full turn in 0.25 deg steps: the streak at any screen point moves by at most a texel and
    /// a half per step (a jump - the vector flipping, the clamp switching - would be ~120)
    #[test]
    fn streak_is_continuous_all_the_way_round() {
        let mut worst = 0.0f32;
        for elev in [5.0, 26.0, 64.0] {
            let sun = sun_at(elev);
            for pitch in [0.0, 20.0, -15.0] {
                let mut prev: Option<[f32; 4]> = None;
                for step in 0..=1440 {
                    let s = sun_clip(&view_proj(step as f32 * 0.25, pitch), sun);
                    if let Some(p) = prev {
                        for j in 0..=10 {
                            for i in 0..=10 {
                                let uv = [i as f32 / 10.0, j as f32 / 10.0];
                                let (a, b) = (streak(p, uv, SIZE), streak(s, uv, SIZE));
                                worst = worst.max(len([b[0] - a[0], b[1] - a[1]]));
                            }
                        }
                    }
                    prev = Some(s);
                }
            }
        }
        eprintln!("largest streak change per 0.25 deg: {worst:.3} texels");
        assert!(worst < 1.5, "{worst}");
    }

    /// The finest blur stride (L / 64) stays within one texel at 1080p: no gaps, no stair bands
    #[test]
    fn finest_stride_within_a_texel() {
        assert!(shader_f32("SHAFT_MAX_LEN") * SIZE[1] / 64.0 <= 1.0);
    }

    #[test]
    fn gate_shut_in_the_open_and_open_in_the_caves() {
        // the spawns (open sky) of all three worlds
        for world in 0..3 {
            let ws = WorldState::load(world, 0.25);
            let ball = ws.spawn - Vec3::new(0.0, 0.85, 0.0);
            let (e, _) = measure(&ws.field, ball);
            assert_eq!(place_gate(world, ball.y, e), 0.0, "world {world} spawn: enclosure {e}, y {}", ball.y);
        }
        // World 2 never; World 1 by depth (its surface level and wells shut, the halls open)
        assert_eq!(place_gate(1, -60.0, 1.0), 0.0);
        for y in [12.0, 0.5, -4.0, -7.9] {
            assert_eq!(place_gate(0, y, 1.0), 0.0, "World 1 at y {y}");
        }
        assert_eq!(place_gate(0, -20.0, 0.0), 1.0);
        assert_eq!(place_gate(0, -49.0, 0.0), 1.0);
        // World 3 on the terrain: open-sky spots (zenith clear) and roofed caves
        let f = field(TerrainType::GyroidCavern);
        let sky = spots(&f, &[60.0, 30.0, 10.0, -10.0], false);
        let caves = spots(&f, &[20.0, 0.0, -20.0, -40.0, -60.0, -90.0], true);
        let gate = |b: &Vec3| place_gate(2, b.y, measure(&f, *b).0);
        let shut = sky.iter().filter(|b| gate(b) == 0.0).count();
        let mut cave: Vec<f32> = caves.iter().map(gate).collect();
        cave.sort_by(f32::total_cmp);
        let q = |k: f32| cave[((cave.len() - 1) as f32 * k) as usize];
        eprintln!(
            "World 3 gate: open sky {shut} of {} shut; roofed caves q10 {:.2} median {:.2} q90 {:.2}",
            sky.len(),
            q(0.1),
            q(0.5),
            q(0.9)
        );
        assert!(shut * 100 >= sky.len() * 90, "open-sky spots with a gate: {} of {}", sky.len() - shut, sky.len());
        assert!(q(0.5) > 0.5, "roofed caves median gate {}", q(0.5));
    }

    /// Walking in: no step larger than a frame's share of the smoothing; a warp snaps
    #[test]
    fn gate_rises_smoothly_and_snaps_on_a_warp() {
        let mut s = Shafts::new();
        assert_eq!(s.update(2, 0.0, 0.0, 1.0 / 60.0), 0.0);
        let mut prev = 0.0;
        let max_step = 1.0 - (-1.0f32 / 60.0 / SMOOTH_S).exp() + 1e-6;
        for _ in 0..120 {
            let g = s.update(2, 0.0, 1.0, 1.0 / 60.0);
            assert!(g >= prev && g - prev <= max_step, "{prev} -> {g}");
            prev = g;
        }
        assert!(prev > 0.9, "after 2 s: {prev}");
        // F7 (dt 0) holds it
        assert_eq!(s.update(2, 0.0, 0.0, 0.0), prev);
        s.reset();
        assert_eq!(s.update(2, 0.0, 0.0, 1.0 / 60.0), 0.0);
        s.reset();
        assert_eq!(s.update(0, -49.0, 0.0, 1.0 / 60.0), 1.0);
    }

    #[test]
    fn blue_hour_has_none() {
        assert_eq!(time_weight(4.0), 0.0);
        assert_eq!(time_weight(1.0), 1.0);
        assert!(time_weight(3.9) < 0.1);
        let vp = view_proj(0.0, 0.0);
        let mut p = FrameParams { sun_dir: [0.0, 0.5, 0.87, 0.0], ..Default::default() };
        assert_eq!(fill(&mut p, 2, 4.0, 1.0, &vp), 0.0);
        assert_eq!(p.shaft_tint, [0.0; 4]);
        assert_eq!(fill(&mut p, 2, 1.0, 1.0, &vp), 1.0);
        assert_eq!(p.shaft_tint[3], STRENGTH[2]);
        assert!((luma([p.shaft_tint[0], p.shaft_tint[1], p.shaft_tint[2]]) - 1.0).abs() < 1e-4);
        assert!(p.shaft_sun[3] > 0.8);
        // the time weight is continuous: no step on the way into the blue hour
        let mut prev = time_weight(0.0);
        for i in 1..=400 {
            let w = time_weight(i as f32 * 0.01);
            assert!((w - prev).abs() < 0.01, "tod {}", i as f32 * 0.01);
            prev = w;
        }
    }

    /// World 3's golden hour lifted (sky-lit curtains), its noon / late afternoon and World 1 as
    /// they were; the light (strength x time weight) continuous over the day
    #[test]
    fn golden_lift_world3_only() {
        assert_eq!(strength(2, 3.0), 3.0 * STRENGTH[2]);
        for tod in [0.0, 1.0, 2.0] {
            assert_eq!(strength(2, tod), STRENGTH[2], "tod {tod}");
        }
        for tod in [0.0, 1.0, 2.0, 3.0, 3.5] {
            assert_eq!(strength(0, tod), STRENGTH[0], "tod {tod}");
        }
        assert_eq!(strength(1, 3.0), 0.0);
        let mut prev = strength(2, 0.0) * time_weight(0.0);
        for i in 1..=400 {
            let tod = i as f32 * 0.01;
            let x = strength(2, tod) * time_weight(tod);
            assert!((x - prev).abs() < 0.02, "tod {tod}");
            prev = x;
        }
    }

    /// Shut below GATE_MIN (the passes are skipped) and continuous above it; off (gate 0) and
    /// World 2 leave both rows 0 - the tone map's zero path
    #[test]
    fn shut_gate_skips_the_passes() {
        assert_eq!(effective(0.0), 0.0);
        assert_eq!(effective(GATE_MIN), 0.0);
        assert!(effective(GATE_MIN + 1e-4) < 1e-3);
        assert_eq!(effective(1.0), 1.0);
        let vp = view_proj(30.0, 10.0);
        let mut p = FrameParams { sun_dir: [0.0, 0.5, 0.87, 0.0], ..Default::default() };
        for (world, gate) in [(2, 0.0), (0, GATE_MIN * 0.9), (1, 1.0)] {
            assert_eq!(fill(&mut p, world, 1.0, gate, &vp), 0.0);
            assert_eq!(p.shaft_tint, [0.0; 4], "world {world} gate {gate}");
            assert_eq!(p.shaft_sun, [0.0; 4]);
        }
        assert!(SRC.contains("if (_ShaftTint.w > 0.0)"));
        assert!(SRC.contains("color = AddShafts(OpticalVeil(color, bright, uv, hdr.a), id.xy, uv);"));
    }

    /// Luminance 1; noon clean white, gold at the golden hour, World 1 cool
    #[test]
    fn tints() {
        for world in [0, 2] {
            for i in 0..=40 {
                let t = tint(world, i as f32 * 0.1);
                assert!((luma(t) - 1.0).abs() < 1e-4);
            }
        }
        let noon = tint(2, 1.0);
        let gold = tint(2, 3.0);
        assert!(noon[2] / noon[0] > 0.93, "noon {noon:?}");
        assert!(gold[2] / gold[0] < 0.6, "golden {gold:?}");
        let w1 = tint(0, 1.0);
        assert!(w1[2] > w1[0], "World 1 {w1:?}");
    }
}
