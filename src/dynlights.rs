//! Dynamic lights (experimental branch exp/dynamic-lights): additive light on top of the sun /
//! sky / irradiance lighting, which they never change.
//!
//! Layer A, up to MAX_LIGHTS point lights on existing game elements: every uncollected Shard
//! crystal, and the ball while the right button charges. Layer B, up to MAX_FIREFLIES small
//! glowing particles drifting around the player: bright where it is dark (World 1's halls
//! underground, World 3's caves, the twilight), faded out in open daylight.
//!
//! CSResolve adds albedo x colour x a windowed inverse-square falloff x (N.L + wrap) to the
//! terrain, and an analytic core + halo along each view ray for the fireflies. No shadows: the
//! baked distance volume is not metric in Worlds 2 / 3, a plain step march would cast false ones.

use crate::d3d12::FrameParams;
use crate::math::{Mat4, Vec3};
use crate::sdf::{Field, WORLD_REPEAT_PERIOD};
use crate::world::Shard;

pub const MAX_LIGHTS: usize = 8;
pub const MAX_FIREFLIES: usize = 32;

// ---- Layer A ----
/// Shard: radius (m), colour (the crystal's emission (2.4, 2.0, 1.1), normalised), intensity
const SHARD_RADIUS: f32 = 16.0;
const SHARD_COLOR: [f32; 3] = [1.0, 0.833, 0.458];
const SHARD_INTENSITY: f32 = 3.5;
/// The ball while charging: radius from no to full charge (m), a cool white, the intensity at
/// full charge - kept low, the ball sits in the auto exposure's centre weight (the darkening
/// must stay inside its +-1 EV dead zone)
const CHARGE_RADIUS: [f32; 2] = [8.0, 14.0];
const CHARGE_COLOR: [f32; 3] = [0.80, 0.93, 1.0];
const CHARGE_INTENSITY: f32 = 1.2;
const CHARGE_MIN: f32 = 0.01;
/// Layer A lights whose sphere starts farther than this from the camera are left out (m)
const LIGHT_VIEW_DIST: f32 = 120.0;

// ---- Layer B ----
/// Particles kept around the player (about a third are in view; the culling uploads up to
/// MAX_FIREFLIES of them)
const POOL: usize = 64;
/// Uploaded up to this distance from the camera (m; the shader fades them out from 35 m)
pub const FIREFLY_VIEW_DIST: f32 = 45.0;
/// Their light on the terrain ends here (m; their glow in the air, FF_HALO_END x FF_HALO_RADIUS
/// in the shader, 2.5 m, well inside)
const FIREFLY_RADIUS: f32 = 6.0;
/// Screen tiles of the firefly masks (CSResolve's FireflyTileMask: 8 x 4 over the frame, row
/// by row from the top left)
pub const TILES_X: usize = 8;
pub const TILES_Y: usize = 4;
/// Per world: warm amber in the white Menger halls, gold in the canyon, a cool green in the
/// chalk caves
const FIREFLY_COLOR: [[f32; 3]; 3] = [[1.0, 0.72, 0.38], [1.0, 0.80, 0.50], [0.50, 1.0, 0.78]];
/// Spawn: horizontal distance from the player (m), height offset range (m)
const SPAWN_MIN: f32 = 3.0;
const SPAWN_MAX: f32 = 28.0;
const SPAWN_DY: [f32; 2] = [-6.0, 9.0];
/// Beyond these (horizontal / vertical, wrapped) from the player a particle fades out and its
/// slot respawns
const DESPAWN_DIST: f32 = 40.0;
const DESPAWN_DY: f32 = 18.0;
/// Drift (Lissajous): amplitude per axis (m: horizontal, vertical) and angular frequency (rad/s)
const AMP_H: [f32; 2] = [0.4, 1.2];
const AMP_V: [f32; 2] = [0.2, 0.6];
const FREQ_H: [f32; 2] = [0.22, 0.55];
const FREQ_V: [f32; 2] = [0.30, 0.70];
/// Blink (rad/s)
const BLINK_FREQ: [f32; 2] = [0.8, 1.8];
/// Free air around the whole drift box (m): more than a voxel's half diagonal (0.22), so the
/// voxel a particle is in is always an air voxel
const CLEARANCE: f32 = 0.5;
/// Fade in after a spawn / out before a respawn (s), and the life span (s)
const FADE_S: f32 = 1.2;
const LIFE_S: [f32; 2] = [25.0, 60.0];
/// Spawn attempts per frame (each up to 27 field samples and 5 voxel rays, none in World 1): more while the
/// pool is less than half full (after a world switch / teleport)
const TRIES_FILL: usize = 12;
const TRIES_STEADY: usize = 3;
/// Openness: rays toward the sky from a new particle (m)
const OPEN_RAY_DIST: f32 = 40.0;
/// World 1: the halls below this count as underground (smooth from .. to, y in m; half at -8)
const W1_UNDER: [f32; 2] = [-6.0, -10.0];
/// Brightness under the open sky by the time of day (0..4: MORNING, NOON, LATE AFTERNOON,
/// GOLDEN, BLUE HOUR): none in daylight, a little at the golden hour, more at the blue hour
const OPEN_BY_TOD: [f32; 5] = [0.0, 0.0, 0.0, 0.10, 0.25];
/// Not uploaded below this brightness
const MIN_BRIGHTNESS: f32 = 0.004;

fn lerp2(r: [f32; 2], t: f32) -> f32 {
    r[0] + (r[1] - r[0]) * t
}

fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `p` moved by whole world-repeat periods along x and z to the copy nearest `reference` (y
/// does not repeat). The terrain repeats every WORLD_REPEAT_PERIOD m, so a particle anchored
/// anywhere is drawn at the copy next to the camera: a floating-origin shift (whole periods) or
/// a walk across a period boundary never makes it jump.
pub fn wrap_near(p: Vec3, reference: Vec3) -> Vec3 {
    let w = |v: f32, r: f32| v - WORLD_REPEAT_PERIOD * ((v - r) / WORLD_REPEAT_PERIOD).round();
    Vec3::new(w(p.x, reference.x), p.y, w(p.z, reference.z))
}

/// CPU mirror of the shader's falloff (CSResolve DynWindowAtten, the test checks the HLSL has
/// the same expression): saturate(1 - (d/R)^4)^2 / (d^2 + 0.5). Exactly 0 from d = R on and
/// continuous there, monotone decreasing, finite at d = 0.
#[cfg(test)]
fn window_atten(d: f32, r: f32) -> f32 {
    if d >= r {
        return 0.0;
    }
    let x = (d * d) / (r * r);
    let w = (1.0 - x * x).clamp(0.0, 1.0);
    w * w / (d * d + 0.5)
}

/// The six clip planes of a view-projection (D3D: -w <= x, y <= w, 0 <= z <= w), normalised
pub struct Frustum([[f32; 4]; 6]);

impl Frustum {
    pub fn new(vp: &Mat4) -> Frustum {
        let row = |r: usize| [vp.at(r, 0), vp.at(r, 1), vp.at(r, 2), vp.at(r, 3)];
        let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
        let add = |a: [f32; 4], b: [f32; 4], s: f32| [a[0] + s * b[0], a[1] + s * b[1], a[2] + s * b[2], a[3] + s * b[3]];
        let mut planes = [add(r3, r0, 1.0), add(r3, r0, -1.0), add(r3, r1, 1.0), add(r3, r1, -1.0), r2, add(r3, r2, -1.0)];
        for p in &mut planes {
            let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt().max(1e-12);
            for v in p.iter_mut() {
                *v /= l;
            }
        }
        Frustum(planes)
    }

    /// False only when the sphere lies wholly outside one of the planes
    pub fn sphere_visible(&self, c: Vec3, r: f32) -> bool {
        self.0.iter().all(|p| p[0] * c.x + p[1] * c.y + p[2] * c.z + p[3] >= -r)
    }
}

/// A layer A light before culling
#[derive(Clone, Copy, Debug)]
struct LightCand {
    pos: Vec3,
    radius: f32,
    /// linear colour x intensity
    color: [f32; 3],
    kind: f32,
}

/// The lights whose sphere reaches into the view and starts within LIGHT_VIEW_DIST, the most
/// important (luminance / distance^2) first, at most MAX_LIGHTS
fn select_lights(mut cands: Vec<LightCand>, eye: Vec3, frustum: &Frustum) -> Vec<LightCand> {
    let importance = |l: &LightCand| {
        let d2 = (l.pos - eye).dot(l.pos - eye).max(1.0);
        (0.2126 * l.color[0] + 0.7152 * l.color[1] + 0.0722 * l.color[2]) / d2
    };
    cands.retain(|l| (l.pos - eye).length() - l.radius <= LIGHT_VIEW_DIST && frustum.sphere_visible(l.pos, l.radius));
    sort_small(&mut cands, |l| -importance(l));
    cands.truncate(MAX_LIGHTS);
    cands
}

/// The screen tiles (x0, y0, x1, y1, inclusive) a sphere's projection can touch: the bounding
/// rectangle of its bounding box's corners in the shader's uv (top-left origin), widened a
/// hair; every tile while a corner is not in front of the camera, none when it is off screen.
/// Conservative: every pixel whose ray passes through the sphere lies in these tiles (the box
/// holds the sphere, and in front of the camera the projection keeps it inside the corners' hull).
fn sphere_tiles(vp: &Mat4, c: Vec3, r: f32) -> Option<[usize; 4]> {
    let (mut u0, mut v0, mut u1, mut v1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for k in 0..8 {
        let s = |bit: usize| if k & bit == 0 { -r } else { r };
        let p = Vec3::new(c.x + s(1), c.y + s(2), c.z + s(4));
        let clip = |row: usize| vp.at(row, 0) * p.x + vp.at(row, 1) * p.y + vp.at(row, 2) * p.z + vp.at(row, 3);
        let w = clip(3);
        if w <= 1e-4 {
            return Some([0, 0, TILES_X - 1, TILES_Y - 1]);
        }
        let (u, v) = (clip(0) / w * 0.5 + 0.5, 0.5 - clip(1) / w * 0.5);
        u0 = u0.min(u);
        u1 = u1.max(u);
        v0 = v0.min(v);
        v1 = v1.max(v);
    }
    if u1 < 0.0 || v1 < 0.0 || u0 > 1.0 || v0 > 1.0 {
        return None;
    }
    let tile = |t: f32, n: usize| ((t.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1);
    Some([tile(u0 - 1e-3, TILES_X), tile(v0 - 1e-3, TILES_Y), tile(u1 + 1e-3, TILES_X), tile(v1 + 1e-3, TILES_Y)])
}

/// Ascending by `key`, stable: an insertion sort (at most POOL items) instead of std's sort,
/// whose two instantiations here cost ~7 KB of exe
fn sort_small<T>(v: &mut [T], key: impl Fn(&T) -> f32) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && key(&v[j - 1]) > key(&v[j]) {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// Brightness of a particle under the open sky at this time of day (0..4, piecewise linear)
fn open_brightness(tod: f32) -> f32 {
    let t = tod.clamp(0.0, 4.0);
    let i = (t.floor() as usize).min(3);
    OPEN_BY_TOD[i] + (OPEN_BY_TOD[i + 1] - OPEN_BY_TOD[i]) * (t - i as f32)
}

/// The whole drift box (anchor +- amp) in free air: the metric distance at the anchor clears
/// the box's half diagonal by CLEARANCE, and the field is air at the box's corners, edge and
/// face centres pushed out by CLEARANCE (the first-order metric distance of the scaled World 2
/// / 3 fields can overestimate away from the surface)
fn drift_box_clear(field: &Field, anchor: Vec3, amp: Vec3) -> bool {
    if field.metric_sdf(anchor) < amp.length() + CLEARANCE {
        return false;
    }
    let e = amp + Vec3::new(CLEARANCE, CLEARANCE, CLEARANCE);
    for sx in [-1.0f32, 0.0, 1.0] {
        for sy in [-1.0f32, 0.0, 1.0] {
            for sz in [-1.0f32, 0.0, 1.0] {
                if (sx, sy, sz) == (0.0, 0.0, 0.0) {
                    continue;
                }
                if field.sdf(anchor + Vec3::new(e.x * sx, e.y * sy, e.z * sz)) <= 0.0 {
                    return false;
                }
            }
        }
    }
    true
}

/// 0 under the open sky .. 1 closed in. World 1 by depth alone: its halls below W1_UNDER (also
/// under the open shafts down to them), never the pits and window holes of the surface (their
/// rays see stone, but the surface stays as it was in daylight). Elsewhere the share of five
/// rays toward the sky (straight up 0.4, four at 45 deg 0.15 each) blocked within OPEN_RAY_DIST.
fn enclosure(field: &Field, p: Vec3, world: usize) -> f32 {
    if world == 0 {
        return smooth((p.y - W1_UNDER[0]) / (W1_UNDER[1] - W1_UNDER[0]));
    }
    let d = std::f32::consts::FRAC_1_SQRT_2;
    let rays = [
        (Vec3::new(0.0, 1.0, 0.0), 0.4),
        (Vec3::new(d, d, 0.0), 0.15),
        (Vec3::new(-d, d, 0.0), 0.15),
        (Vec3::new(0.0, d, d), 0.15),
        (Vec3::new(0.0, d, -d), 0.15),
    ];
    let mut closed = 0.0f32;
    for (dir, w) in rays {
        if field.raycast_voxel(p, dir, OPEN_RAY_DIST).is_some() {
            closed += w;
        }
    }
    closed.min(1.0)
}

#[derive(Clone, Copy, Debug, Default)]
struct Particle {
    alive: bool,
    anchor: Vec3,
    amp: Vec3,
    freq: Vec3,
    phase: Vec3,
    blink_freq: f32,
    blink_phase: f32,
    /// 0 open sky .. 1 closed in (see `enclosure`)
    enclosed: f32,
    age: f32,
    life: f32,
    /// > 0: fading out, the time left (s)
    leaving: f32,
}

impl Particle {
    fn pos(&self, t: f32) -> Vec3 {
        self.anchor
            + Vec3::new(
                self.amp.x * (self.freq.x * t + self.phase.x).sin(),
                self.amp.y * (self.freq.y * t + self.phase.y).sin(),
                self.amp.z * (self.freq.z * t + self.phase.z).sin(),
            )
    }

    /// Fade in after the spawn, out while leaving
    fn fade(&self) -> f32 {
        let out = if self.leaving > 0.0 { smooth(self.leaving / FADE_S) } else { 1.0 };
        smooth(self.age / FADE_S) * out
    }

    /// A firefly's slow pulse: a steady glow, brighter now and then
    fn blink(&self, t: f32) -> f32 {
        let s = 0.5 + 0.5 * (self.blink_freq * t + self.blink_phase).sin();
        0.5 + 0.5 * s * s * s
    }
}

pub struct DynLights {
    particles: [Particle; POOL],
    /// xorshift32 state (seeded per world: the same world gives the same sequence)
    rng: u32,
    /// Simulation time (s): stands still while the simulation is frozen (F7)
    time: f32,
    world: usize,
    /// Layer A / B entries the last `fill` uploaded (development title)
    pub counts: [u32; 2],
}

impl DynLights {
    pub fn new(world: usize) -> Self {
        let mut d = DynLights { particles: [Particle::default(); POOL], rng: 1, time: 0.0, world, counts: [0; 2] };
        d.reset(world);
        d
    }

    /// World switch / teleport / respawn: every particle gone, the world's sequence restarts
    pub fn reset(&mut self, world: usize) {
        self.particles = [Particle::default(); POOL];
        self.world = world.min(2);
        self.rng = 0x2545_F491 ^ (self.world as u32 + 1).wrapping_mul(0x9E37_79B9);
        self.time = 0.0;
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Per frame: drift time, fades, respawns around the player. Nothing moves while the
    /// simulation is frozen (sim_dt 0).
    pub fn update(&mut self, field: &Field, player: Vec3, sim_dt: f32) {
        if sim_dt <= 0.0 {
            return;
        }
        self.time += sim_dt;
        let mut alive = 0;
        for p in &mut self.particles {
            if !p.alive {
                continue;
            }
            // the copy next to the player (small coordinates after a floating-origin shift)
            p.anchor = wrap_near(p.anchor, player);
            p.age += sim_dt;
            let d = p.anchor - player;
            let away = d.x * d.x + d.z * d.z > DESPAWN_DIST * DESPAWN_DIST || d.y.abs() > DESPAWN_DY;
            if p.leaving <= 0.0 && (away || p.age >= p.life) {
                p.leaving = FADE_S;
            }
            if p.leaving > 0.0 {
                p.leaving -= sim_dt;
                if p.leaving <= 0.0 {
                    p.alive = false;
                    continue;
                }
            }
            alive += 1;
        }
        let tries = if alive < POOL / 2 { TRIES_FILL } else { TRIES_STEADY };
        for _ in 0..tries {
            let Some(slot) = self.particles.iter().position(|p| !p.alive) else { break };
            if let Some(p) = self.try_spawn(field, player) {
                self.particles[slot] = p;
            }
        }
    }

    /// One spawn attempt: a random point around the player whose whole drift box is free air
    fn try_spawn(&mut self, field: &Field, player: Vec3) -> Option<Particle> {
        let ang = self.rand() * std::f32::consts::TAU;
        // uniform over the ring's area
        let r = (SPAWN_MIN * SPAWN_MIN + (SPAWN_MAX * SPAWN_MAX - SPAWN_MIN * SPAWN_MIN) * self.rand()).sqrt();
        let dy = lerp2(SPAWN_DY, self.rand());
        let anchor = player + Vec3::new(ang.cos() * r, dy, ang.sin() * r);
        let amp = Vec3::new(lerp2(AMP_H, self.rand()), lerp2(AMP_V, self.rand()), lerp2(AMP_H, self.rand()));
        let freq = Vec3::new(lerp2(FREQ_H, self.rand()), lerp2(FREQ_V, self.rand()), lerp2(FREQ_H, self.rand()));
        let tau = std::f32::consts::TAU;
        let phase = Vec3::new(self.rand() * tau, self.rand() * tau, self.rand() * tau);
        let blink_freq = lerp2(BLINK_FREQ, self.rand());
        let blink_phase = self.rand() * tau;
        let life = lerp2(LIFE_S, self.rand());
        if !drift_box_clear(field, anchor, amp) {
            return None;
        }
        Some(Particle {
            alive: true,
            anchor,
            amp,
            freq,
            phase,
            blink_freq,
            blink_phase,
            enclosed: enclosure(field, anchor, self.world),
            age: 0.0,
            life,
            leaving: 0.0,
        })
    }

    /// Pack this frame's lights into `params`, positions next to the camera; the counts say how
    /// many entries are in use, the others stay zero. Shards are single objects drawn at their
    /// own position (the terrain repeats, they do not), so their light stays there unwrapped.
    #[allow(clippy::too_many_arguments)]
    pub fn fill(&mut self, params: &mut FrameParams, eye: Vec3, view_proj: &Mat4, shards: &[Shard], time: f32, ball: Vec3, charge: f32, tod: f32) {
        let frustum = Frustum::new(view_proj);
        params.dyn_light_counts = [0; 4];
        params.dyn_light_pos_rad = [[0.0; 4]; MAX_LIGHTS];
        params.dyn_light_color = [[0.0; 4]; MAX_LIGHTS];
        params.firefly_pos = [[0.0; 4]; MAX_FIREFLIES];
        params.firefly_tile_mask = [[0; 4]; TILES_X * TILES_Y / 4];

        // Layer A
        let scale = |c: [f32; 3], k: f32| [c[0] * k, c[1] * k, c[2] * k];
        let mut cands: Vec<LightCand> = shards
            .iter()
            .filter(|s| s.active)
            .map(|s| LightCand { pos: s.crystal_center(time), radius: SHARD_RADIUS, color: scale(SHARD_COLOR, SHARD_INTENSITY), kind: 0.0 })
            .collect();
        if charge > CHARGE_MIN {
            let c = charge.min(1.0);
            cands.push(LightCand { pos: ball, radius: lerp2(CHARGE_RADIUS, c), color: scale(CHARGE_COLOR, CHARGE_INTENSITY * c), kind: 1.0 });
        }
        let lights = select_lights(cands, eye, &frustum);
        for (i, l) in lights.iter().enumerate() {
            params.dyn_light_pos_rad[i] = l.pos.to4(l.radius);
            params.dyn_light_color[i] = [l.color[0], l.color[1], l.color[2], l.kind];
        }

        // Layer B
        let open = open_brightness(tod);
        let mut flies: Vec<(f32, [f32; 4])> = Vec::with_capacity(POOL);
        for p in self.particles.iter().filter(|p| p.alive) {
            let b = (p.enclosed + (1.0 - p.enclosed) * open) * p.fade() * p.blink(self.time);
            if b < MIN_BRIGHTNESS {
                continue;
            }
            let pos = wrap_near(p.pos(self.time), eye);
            let d = (pos - eye).length();
            if d > FIREFLY_VIEW_DIST || !frustum.sphere_visible(pos, FIREFLY_RADIUS) {
                continue;
            }
            flies.push((d, pos.to4(b)));
        }
        sort_small(&mut flies, |f| f.0);
        flies.truncate(MAX_FIREFLIES);
        // each firefly's bit in the screen tiles its light sphere can reach (the shader loops
        // over those only; its glow ends well inside the sphere)
        let mut masks = [0u32; TILES_X * TILES_Y];
        for (i, f) in flies.iter().enumerate() {
            params.firefly_pos[i] = f.1;
            if let Some([x0, y0, x1, y1]) = sphere_tiles(view_proj, Vec3::new(f.1[0], f.1[1], f.1[2]), FIREFLY_RADIUS) {
                for ty in y0..=y1 {
                    for m in &mut masks[ty * TILES_X + x0..=ty * TILES_X + x1] {
                        *m |= 1 << i;
                    }
                }
            }
        }
        for (t, m) in masks.iter().enumerate() {
            params.firefly_tile_mask[t / 4][t % 4] = *m;
        }
        let c = FIREFLY_COLOR[self.world];
        params.firefly_color_rad = [c[0], c[1], c[2], FIREFLY_RADIUS];

        params.dyn_light_counts = [lights.len() as u32, flies.len() as u32, 0, 0];
        self.counts = [lights.len() as u32, flies.len() as u32];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::WorldState;

    fn view_proj(eye: Vec3, forward: Vec3) -> Mat4 {
        Mat4::perspective_lh(60f32.to_radians(), 16.0 / 9.0, 0.3, 3000.0) * Mat4::look_to_lh(eye, forward, Vec3::UP)
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    #[test]
    fn wrap_takes_the_nearest_copy() {
        let p = WORLD_REPEAT_PERIOD;
        // already the nearest copy: unchanged (y never wraps)
        assert!(close(wrap_near(Vec3::new(10.0, 50.0, -20.0), Vec3::ZERO), Vec3::new(10.0, 50.0, -20.0)));
        // 250 m away along x is 6 m away on the other side
        assert!(close(wrap_near(Vec3::new(250.0, 0.0, 0.0), Vec3::ZERO), Vec3::new(-6.0, 0.0, 0.0)));
        // straddling a period boundary: the reference at x 127.9, the light at -127.9 -> 0.2 m apart
        let w = wrap_near(Vec3::new(-127.9, 3.0, 5.0), Vec3::new(127.9, 0.0, 0.0));
        assert!(close(w, Vec3::new(128.1, 3.0, 5.0)), "{w:?}");
        // a floating-origin shift of whole periods (either the point or the reference) changes nothing
        let a = Vec3::new(37.0, -12.0, -91.0);
        let r = Vec3::new(-20.0, 0.0, 44.0);
        for k in [-3.0f32, -1.0, 1.0, 2.0, 7.0] {
            let shifted = Vec3::new(a.x + k * p, a.y, a.z - k * p);
            assert!(close(wrap_near(shifted, r), wrap_near(a, r)));
            let r2 = Vec3::new(r.x + k * p, r.y, r.z + k * p);
            assert!(close(wrap_near(a, r2) - r2, wrap_near(a, r) - r));
        }
        // the wrapped copy is always within half a period of the reference on each axis
        for i in 0..200 {
            let q = Vec3::new(i as f32 * 37.3 - 3000.0, 1.0, 1900.0 - i as f32 * 21.7);
            let w = wrap_near(q, r);
            assert!((w.x - r.x).abs() <= p * 0.5 + 1e-3 && (w.z - r.z).abs() <= p * 0.5 + 1e-3);
        }
    }

    #[test]
    fn falloff_ends_at_the_radius() {
        // the shader evaluates the same expression (from d^2 and R^2)
        let hlsl = include_str!("../shaders/fractal_voxel.hlsl");
        for line in ["float DynWindowAtten(float d2, float r2)", "float x = d2 / r2;", "float w = saturate(1.0 - x * x);", "return w * w / (d2 + 0.5);"] {
            assert!(hlsl.contains(line), "DynWindowAtten in the shader no longer has: {line}");
        }
        for r in [5.5f32, 8.0, 14.0, 16.0] {
            assert_eq!(window_atten(r, r), 0.0);
            assert_eq!(window_atten(r + 0.01, r), 0.0);
            assert_eq!(window_atten(r * 3.0, r), 0.0);
            // continuous at R: just inside it is next to nothing
            assert!(window_atten(r - 1e-3, r) < 1e-6);
            // finite at the light, non-negative, never rising with distance
            assert!((window_atten(0.0, r) - 2.0).abs() < 1e-6);
            let mut prev = f32::INFINITY;
            for i in 0..=2000 {
                let a = window_atten(r * i as f32 / 2000.0, r);
                assert!(a >= 0.0 && a <= prev, "r {r}: rises at step {i}");
                prev = a;
            }
        }
    }

    #[test]
    fn culling_caps_and_counts() {
        let eye = Vec3::new(0.0, 5.0, 0.0);
        let fwd = Vec3::new(0.0, 0.0, 1.0);
        let vp = view_proj(eye, fwd);
        let fr = Frustum::new(&vp);
        // frustum: ahead in, behind out, a light behind but its sphere reaching the near plane in
        assert!(fr.sphere_visible(eye + fwd * 20.0, 0.1));
        assert!(!fr.sphere_visible(eye - fwd * 20.0, 5.0));
        assert!(fr.sphere_visible(eye - fwd * 4.0, 5.0));

        // 12 visible layer A lights: the 8 most important (nearest here) are kept
        let cands: Vec<LightCand> = (0..12)
            .map(|i| LightCand { pos: eye + fwd * (5.0 + i as f32 * 3.0), radius: 10.0, color: [1.0, 1.0, 1.0], kind: 0.0 })
            .collect();
        let sel = select_lights(cands, eye, &fr);
        assert_eq!(sel.len(), MAX_LIGHTS);
        assert!(sel.windows(2).all(|w| (w[0].pos - eye).length() <= (w[1].pos - eye).length()));
        // the small sort: ascending and stable
        let mut v: Vec<(f32, usize)> = [3.0, 1.0, 2.0, 1.0, 0.5, 3.0].iter().copied().zip(0..).collect();
        sort_small(&mut v, |x| x.0);
        assert_eq!(v, [(0.5, 4), (1.0, 1), (1.0, 3), (2.0, 2), (3.0, 0), (3.0, 5)]);

        // Shards: collected ones are dark, the charge light only while charging
        let mut d = DynLights::new(0);
        let shard = |x: f32, active: bool| Shard { base: Vec3::new(x, 0.0, 30.0), phase_offset: 0.0, angle_deg: 0.0, active };
        let shards = [shard(-10.0, true), shard(0.0, false), shard(10.0, true), shard(20.0, true)];
        let mut params = FrameParams::default();
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye + fwd * 5.0, 0.0, 0.0);
        assert_eq!(params.dyn_light_counts[0], 3);
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye + fwd * 5.0, 1.0, 0.0);
        assert_eq!(params.dyn_light_counts[0], 4);
        assert!(params.dyn_light_color[..4].iter().any(|c| c[3] == 1.0));

        // 40 bright particles in view: 32 uploaded (the nearest), every slot past the count zero,
        // each within the view distance
        for (i, p) in d.particles.iter_mut().enumerate() {
            *p = Particle {
                alive: true,
                anchor: eye + Vec3::new((i % 5) as f32 - 2.0, 0.0, 4.0 + i as f32),
                enclosed: 1.0,
                age: 10.0,
                life: 100.0,
                ..Particle::default()
            };
        }
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye, 0.0, 0.0);
        let n = params.dyn_light_counts[1] as usize;
        assert_eq!(n, MAX_FIREFLIES);
        assert_eq!(d.counts, [3, MAX_FIREFLIES as u32]);
        for f in &params.firefly_pos[..n] {
            assert!(f[3] > 0.0 && (Vec3::new(f[0], f[1], f[2]) - eye).length() <= FIREFLY_VIEW_DIST);
        }
        assert!(params.firefly_pos[n..].iter().all(|f| *f == [0.0; 4]));
        assert!(params.dyn_light_pos_rad[3..].iter().all(|f| *f == [0.0; 4]));
        // a particle behind the camera (sphere outside the view) or beyond 45 m is left out
        for p in d.particles.iter_mut() {
            p.anchor = eye - fwd * 30.0;
        }
        d.particles[0].anchor = eye + fwd * 60.0;
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye, 0.0, 0.0);
        assert_eq!(params.dyn_light_counts[1], 0);

        // open daylight: particles under the open sky are not uploaded at all
        for (i, p) in d.particles.iter_mut().enumerate() {
            p.anchor = eye + Vec3::new(0.0, 0.0, 4.0 + i as f32);
            p.enclosed = 0.0;
        }
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye, 0.0, 0.0);
        assert_eq!(params.dyn_light_counts[1], 0);
        d.fill(&mut params, eye, &vp, &shards, 0.0, eye, 0.0, 4.0);
        assert_eq!(params.dyn_light_counts[1], MAX_FIREFLIES as u32);
    }

    /// Every pixel whose ray (as the shader casts it) passes through a firefly's light sphere
    /// lies in a tile that carries its bit: the tile masks never cut light off
    #[test]
    fn tiles_cover_every_reached_pixel() {
        let (w, h) = (1440usize, 810usize);
        let eye = Vec3::new(3.0, 2.0, -5.0);
        let fwd = Vec3::new(0.3, -0.2, 1.0).normalize();
        let right = Vec3::UP.cross(fwd).normalize();
        let up = fwd.cross(right);
        let vp = view_proj(eye, fwd);
        let inv = vp.inverse();
        let xform = |m: &Mat4, p: [f32; 4]| {
            let r = |row: usize| m.at(row, 0) * p[0] + m.at(row, 1) * p[1] + m.at(row, 2) * p[2] + m.at(row, 3) * p[3];
            [r(0), r(1), r(2), r(3)]
        };
        // the primary rays of every 3rd pixel, with their tile (GetPrimaryRay / FireflyTileMask)
        let mut rays = Vec::new();
        for py in (0..h).step_by(3) {
            for px in (0..w).step_by(3) {
                let (u, v) = ((px as f32 + 0.5) / w as f32, (py as f32 + 0.5) / h as f32);
                let ndc = [u * 2.0 - 1.0, 1.0 - v * 2.0];
                let n = xform(&inv, [ndc[0], ndc[1], 0.0, 1.0]);
                let f = xform(&inv, [ndc[0], ndc[1], 1.0, 1.0]);
                let ro = Vec3::new(n[0] / n[3], n[1] / n[3], n[2] / n[3]);
                let rd = (Vec3::new(f[0] / f[3], f[1] / f[3], f[2] / f[3]) - ro).normalize();
                let tile = ((u * 8.0) as usize).min(7) + ((v * 4.0) as usize).min(3) * TILES_X;
                rays.push((ro, rd, tile));
            }
        }
        let r = FIREFLY_RADIUS;
        let centres = [
            eye + fwd * 9.0 + right * 3.0,                // near, in view
            eye + fwd * 25.0 - right * 12.0 + up * 6.0,   // off centre
            eye + fwd * 44.0,                             // far
            eye + fwd * 10.0 + right * 14.0,              // past the right edge, light reaching in
            eye + fwd * 1.0 + up * 2.0,                   // the camera inside the sphere
            eye - fwd * 3.0 + right * 5.0,                // beside and behind the camera
        ];
        for (k, c) in centres.into_iter().enumerate() {
            let tiles = sphere_tiles(&vp, c, r);
            let mut reached = 0;
            for &(ro, rd, tile) in &rays {
                let t = (c - ro).dot(rd).max(0.0);
                if (ro + rd * t - c).length() < r {
                    reached += 1;
                    let [x0, y0, x1, y1] = tiles.unwrap_or_else(|| panic!("sphere {k}: reaches a pixel, no tiles"));
                    let (tx, ty) = (tile % TILES_X, tile / TILES_X);
                    assert!((x0..=x1).contains(&tx) && (y0..=y1).contains(&ty), "sphere {k}: tile {tx},{ty} outside {x0}..{x1}, {y0}..{y1}");
                }
            }
            assert!(reached > 0, "sphere {k} reaches no pixel: the case tests nothing");
        }
        // the near, in-view sphere does not cover the whole screen (the masks do cull)
        let [x0, y0, x1, y1] = sphere_tiles(&vp, eye + fwd * 30.0, r).unwrap();
        assert!((x1 - x0 + 1) * (y1 - y0 + 1) < TILES_X * TILES_Y / 2);
    }

    #[test]
    fn brightness_follows_the_dark() {
        assert_eq!(open_brightness(0.0), 0.0);
        assert_eq!(open_brightness(2.0), 0.0);
        assert!((open_brightness(3.0) - OPEN_BY_TOD[3]).abs() < 1e-6);
        assert!((open_brightness(4.0) - OPEN_BY_TOD[4]).abs() < 1e-6);
        assert!(open_brightness(2.5) > 0.0 && open_brightness(2.5) < OPEN_BY_TOD[3]);
        // World 3 above its top (y 36): open sky; World 1 deep in the Menger halls: closed in,
        // its surface (pits and window holes included) open
        let w3 = WorldState::load(2, 0.25).field;
        assert_eq!(enclosure(&w3, Vec3::new(3.0, 40.0, -7.0), 2), 0.0);
        let w1 = WorldState::load(0, 0.25).field;
        assert_eq!(enclosure(&w1, Vec3::new(10.0, -30.0, 10.0), 0), 1.0);
        assert_eq!(enclosure(&w1, Vec3::new(10.0, -5.0, 10.0), 0), 0.0);
    }

    /// In daylight the spawn of every world shows no firefly (the frame stays as it was)
    /// whichever way the camera looks, while the pool around it is full
    #[test]
    fn daylight_spawn_shows_none() {
        for world in 0..3 {
            let ws = WorldState::load(world, 0.25);
            let mut d = DynLights::new(world);
            for _ in 0..240 {
                d.update(&ws.field, ws.spawn, 1.0 / 30.0);
            }
            let alive = d.particles.iter().filter(|p| p.alive).count();
            assert!(alive >= 10, "world {world}: only {alive} particles");
            for tod in [0.0, 1.0, 2.0] {
                for k in 0..8 {
                    let a = k as f32 * std::f32::consts::TAU / 8.0;
                    let fwd = Vec3::new(a.cos(), -0.3, a.sin()).normalize();
                    let eye = ws.spawn - fwd * 6.0 + Vec3::new(0.0, 2.0, 0.0);
                    let mut params = FrameParams::default();
                    d.fill(&mut params, eye, &view_proj(eye, fwd), &[], 0.0, ws.spawn, 0.0, tod);
                    assert_eq!(params.dyn_light_counts, [0; 4], "world {world} tod {tod} view {k}");
                }
            }
        }
    }

    /// Spawned particles start in free air, and their whole drift path stays there (no sample
    /// in a solid voxel or inside the field) in all three worlds, around the spawn and lower down
    #[test]
    fn fireflies_never_in_rock() {
        for world in 0..3 {
            let ws = WorldState::load(world, 0.25);
            let field = ws.field;
            for (k, offset) in [Vec3::ZERO, Vec3::new(30.0, -14.0, -20.0)].into_iter().enumerate() {
                let player = ws.spawn + offset;
                let mut d = DynLights::new(world);
                for _ in 0..90 {
                    d.update(&field, player, 1.0 / 30.0);
                }
                let alive: Vec<Particle> = d.particles.iter().filter(|p| p.alive).copied().collect();
                let enclosed = alive.iter().map(|p| p.enclosed).sum::<f32>() / alive.len().max(1) as f32;
                eprintln!("world {world} around {player:?}: {} particles, mean enclosure {enclosed:.2}", alive.len());
                if k == 0 {
                    assert!(alive.len() >= 10, "world {world}: only {} particles around the spawn", alive.len());
                }
                for p in &alive {
                    assert!(field.sdf(p.anchor) > 0.0);
                    for s in 0..600 {
                        let q = p.pos(s as f32 * 0.2);
                        assert!(field.sdf(q) > 0.0, "world {world}: particle path in the field at {q:?}");
                        assert!(!field.is_voxel_solid(field.cell_of(q)), "world {world}: particle path in a solid voxel at {q:?}");
                    }
                }
            }
        }
    }
}
