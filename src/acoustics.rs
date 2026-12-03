//! Acoustic space probe: how enclosed the player is (`enclosure`) and how big the space
//! around them is (`room_size`), from voxel raycasts in 14 fixed directions.
//! A few rays are refreshed per frame (round robin) and the result is smoothed, so the
//! cost stays in the microseconds; the audio thread uses both values to shape the
//! reverb, BGM low-pass and wind (see synth.rs, `cave_*` parameters).
//!
//! Tuning note: the Gyroid caverns have ceilings 50-90 m up, so the probe reaches 96 m
//! (48 m left most cave rays open and read caves as ~0.3, barely above open sky), the
//! zenith ray carries half of the "up" weight, and the raw value is normalised so that
//! open sky lands near 0 and roofed caves above 0.65 (measured on the real terrain in the
//! tests below).

use crate::math::Vec3;
use crate::sdf::Field;

/// Rays longer than this count as open
pub const MAX_PROBE_DIST: f32 = 96.0;
const RAY_COUNT: usize = 14;
/// Rays 0..5 look up (0 = zenith, 1..5 = 45 deg diagonals); 5..14 look around and down
const UP_RAYS: usize = 5;
const RAYS_PER_FRAME: usize = 3;
const SMOOTH_S: f32 = 0.45;
const UP_WEIGHT: f32 = 0.65;
/// Share of the zenith ray inside the "up" group (the 4 diagonals share the rest)
const ZENITH_WEIGHT: f32 = 0.5;
/// Raw enclosure range mapped to 0..1
const RAW_OPEN: f32 = 0.2;
const RAW_CLOSED: f32 = 0.8;
/// room_size: average hit distance mapped from ROOM_MIN..ROOM_MAX metres to 0..1
const ROOM_MIN: f32 = 3.0;
const ROOM_MAX: f32 = 40.0;
/// Probe origin above the ball centre
const ORIGIN_LIFT: f32 = 0.5;

fn directions() -> [Vec3; RAY_COUNT] {
    let mut d = [Vec3::ZERO; RAY_COUNT];
    d[0] = Vec3::new(0.0, 1.0, 0.0);
    let dir = |elev_deg: f32, azim_deg: f32| {
        let (se, ce) = elev_deg.to_radians().sin_cos();
        let (sa, ca) = azim_deg.to_radians().sin_cos();
        Vec3::new(ce * ca, se, ce * sa)
    };
    for k in 0..4 {
        d[1 + k] = dir(45.0, 45.0 + 90.0 * k as f32); // ceiling diagonals
    }
    for k in 0..6 {
        d[5 + k] = dir(0.0, 60.0 * k as f32); // horizontal walls
    }
    for k in 0..3 {
        d[11 + k] = dir(-35.0, 30.0 + 120.0 * k as f32); // floor diagonals
    }
    d
}

/// Enclosure / room size from 14 ray distances (MAX_PROBE_DIST or more = no hit).
fn evaluate(dist: &[f32; RAY_COUNT]) -> (f32, f32) {
    // near surfaces occlude fully, far ones fade out toward the probe range
    let occlusion = |d: f32| if d < MAX_PROBE_DIST { 1.0 - (d / MAX_PROBE_DIST).powi(3) } else { 0.0 };
    let diagonals = dist[1..UP_RAYS].iter().map(|&d| occlusion(d)).sum::<f32>() / (UP_RAYS - 1) as f32;
    let up = occlusion(dist[0]) * ZENITH_WEIGHT + diagonals * (1.0 - ZENITH_WEIGHT);
    let around = dist[UP_RAYS..].iter().map(|&d| occlusion(d)).sum::<f32>() / (RAY_COUNT - UP_RAYS) as f32;
    let raw = up * UP_WEIGHT + around * (1.0 - UP_WEIGHT);
    let enclosure = ((raw - RAW_OPEN) / (RAW_CLOSED - RAW_OPEN)).clamp(0.0, 1.0);

    let (sum, hits) = dist.iter().filter(|&&d| d < MAX_PROBE_DIST).fold((0.0, 0u32), |(s, n), &d| (s + d, n + 1));
    let room_size = if hits == 0 { 0.5 } else { ((sum / hits as f32 - ROOM_MIN) / (ROOM_MAX - ROOM_MIN)).clamp(0.0, 1.0) };
    (enclosure, room_size)
}

pub struct AcousticProbe {
    dirs: [Vec3; RAY_COUNT],
    /// Latest hit distance per direction (MAX_PROBE_DIST = no hit)
    dist: [f32; RAY_COUNT],
    next: usize,
    primed: bool,
    /// Smoothed 0..1 values sent to the audio thread
    pub enclosure: f32,
    pub room_size: f32,
}

impl AcousticProbe {
    pub fn new() -> Self {
        AcousticProbe {
            dirs: directions(),
            dist: [MAX_PROBE_DIST; RAY_COUNT],
            next: 0,
            primed: false,
            enclosure: 0.0,
            room_size: 0.5,
        }
    }

    /// Re-measure every ray on the next update (world switch, respawn, teleport).
    pub fn reset(&mut self) {
        self.primed = false;
    }

    fn cast(&mut self, field: &Field, origin: Vec3, i: usize) {
        self.dist[i] = field
            .raycast_voxel(origin, self.dirs[i], MAX_PROBE_DIST)
            .map_or(MAX_PROBE_DIST, |(t, _)| t.clamp(0.0, MAX_PROBE_DIST));
    }

    /// Unsmoothed (enclosure, room_size) from the current ray distances.
    pub fn raw(&self) -> (f32, f32) {
        evaluate(&self.dist)
    }

    /// Refresh a few rays from the ball centre and advance the smoothing.
    pub fn update(&mut self, field: &Field, ball_center: Vec3, dt: f32) {
        let origin = ball_center + Vec3::new(0.0, ORIGIN_LIFT, 0.0);
        if !self.primed {
            for i in 0..RAY_COUNT {
                self.cast(field, origin, i);
            }
            (self.enclosure, self.room_size) = self.raw();
            self.primed = true;
            return;
        }
        for _ in 0..RAYS_PER_FRAME {
            self.cast(field, origin, self.next);
            self.next = (self.next + 1) % RAY_COUNT;
        }
        let (e, r) = self.raw();
        let k = 1.0 - (-dt.max(0.0) / SMOOTH_S).exp();
        self.enclosure += (e - self.enclosure) * k;
        self.room_size += (r - self.room_size) * k;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sdf::{find_safe_spawn, TerrainType};

    pub(crate) fn field(terrain: TerrainType) -> Field {
        Field { terrain, iterations: 4, voxel_size: 0.25 }
    }

    /// Unsmoothed (enclosure, room size) of a freshly primed probe at `ball`
    pub(crate) fn measure(f: &Field, ball: Vec3) -> (f32, f32) {
        let mut p = AcousticProbe::new();
        p.update(f, ball, 0.016);
        p.raw()
    }

    /// Ball positions resting on the floor below a coarse grid of free points at the given
    /// heights, keeping those whose zenith ray is blocked (`roofed`) or open (`!roofed`).
    /// (The gyroid SDF is not metric, so the clearance checks are in SDF units.)
    pub(crate) fn spots(f: &Field, levels: &[f32], roofed: bool) -> Vec<Vec3> {
        let mut out = Vec::new();
        for &y in levels {
            for ix in -14..14 {
                for iz in -14..14 {
                    let p = Vec3::new(ix as f32 * 6.3 + 1.1, y, iz as f32 * 5.9 + 2.3);
                    if f.sdf(p) < 0.8 {
                        continue;
                    }
                    let Some((t, _)) = f.raycast_voxel(p, Vec3::new(0.0, -1.0, 0.0), 128.0) else { continue };
                    let ball = p - Vec3::new(0.0, t - 0.5, 0.0);
                    if f.sdf(ball) < 0.15 {
                        continue;
                    }
                    let origin = ball + Vec3::new(0.0, ORIGIN_LIFT, 0.0);
                    if f.raycast_voxel(origin, Vec3::new(0.0, 1.0, 0.0), 128.0).is_some() == roofed {
                        out.push(ball);
                    }
                }
            }
        }
        out
    }

    /// (10th percentile, median, 90th percentile) of the enclosure over `spots`
    fn enclosure_stats(f: &Field, spots: &[Vec3]) -> (f32, f32, f32) {
        let mut v: Vec<f32> = spots.iter().map(|&b| measure(f, b).0).collect();
        v.sort_by(f32::total_cmp);
        let q = |k: f32| v[((v.len() - 1) as f32 * k) as usize];
        (q(0.1), q(0.5), q(0.9))
    }

    #[test]
    fn open_sky_spawns_are_not_enclosed() {
        for terrain in [TerrainType::MengerCathedral, TerrainType::SandstoneCanyon, TerrainType::GyroidCavern] {
            let f = field(terrain);
            let spawn = find_safe_spawn(Vec3::new(0.0, 10.0, 0.0), -50.0, 50.0, f.iterations, terrain);
            let ball = spawn - Vec3::new(0.0, 0.85, 0.0); // spawn is 1.35 above ground, ball radius 0.5
            let up_free = f.raycast_voxel(ball, Vec3::new(0.0, 1.0, 0.0), 128.0).is_none();
            let (e, r) = measure(&f, ball);
            eprintln!("{terrain:?} spawn: enclosure {e:.2} room {r:.2}");
            assert!(up_free, "{terrain:?}: test spawn is not under open sky");
            assert!(e < 0.25, "{terrain:?}: enclosure {e} at an open-sky spawn");
        }
    }

    /// Real terrain: roofed spots in the Gyroid Cavern and inside the Menger sponge read as
    /// enclosed, open-sky spots in the Gyroid Cavern read as open, and the two never overlap.
    #[test]
    fn caves_and_menger_interior_are_enclosed() {
        let gyroid = field(TerrainType::GyroidCavern);
        let caves = spots(&gyroid, &[20.0, 0.0, -20.0, -40.0, -60.0, -90.0], true);
        let sky = spots(&gyroid, &[60.0, 30.0, 10.0, -10.0], false);
        let menger = field(TerrainType::MengerCathedral);
        let inside = spots(&menger, &[-20.0, -50.0, -80.0, -110.0], true);
        assert!(caves.len() > 100 && sky.len() > 100 && inside.len() > 100);

        let (c10, c50, c90) = enclosure_stats(&gyroid, &caves);
        let (s10, s50, s90) = enclosure_stats(&gyroid, &sky);
        let (m10, m50, m90) = enclosure_stats(&menger, &inside);
        eprintln!("gyroid caves  n {:4}: q10 {c10:.2} median {c50:.2} q90 {c90:.2}", caves.len());
        eprintln!("gyroid sky    n {:4}: q10 {s10:.2} median {s50:.2} q90 {s90:.2}", sky.len());
        eprintln!("menger inside n {:4}: q10 {m10:.2} median {m50:.2} q90 {m90:.2}", inside.len());
        assert!(c50 > 0.65, "gyroid caves median {c50}");
        assert!(m50 > 0.65 && m10 > 0.5, "menger interior {m10} / {m50}");
        assert!(s50 < 0.25, "gyroid open sky median {s50}");
        assert!(c10 > s90, "cave and sky distributions overlap: cave q10 {c10}, sky q90 {s90}");

        // room size: the only thing telling a tight Menger tunnel from a big hall
        for (name, f, set) in [("gyroid caves", &gyroid, &caves), ("menger inside", &menger, &inside)] {
            let mut v: Vec<f32> = set.iter().map(|&b| measure(f, b).1).collect();
            v.sort_by(f32::total_cmp);
            let q = |k: f32| v[((v.len() - 1) as f32 * k) as usize];
            eprintln!("{name:13} room size: q10 {:.2} median {:.2} q90 {:.2}", q(0.1), q(0.5), q(0.9));
            assert!(q(0.9) - q(0.1) > 0.2, "{name}: room size does not vary ({:.2}..{:.2})", q(0.1), q(0.9));
        }
    }

    #[test]
    fn smoothing_converges_and_reset_snaps() {
        let f = field(TerrainType::GyroidCavern);
        let cave = spots(&f, &[0.0], true)
            .into_iter()
            .max_by(|a, b| measure(&f, *a).0.total_cmp(&measure(&f, *b).0))
            .expect("cave");
        let open = find_safe_spawn(Vec3::new(0.0, 10.0, 0.0), -50.0, 50.0, 4, TerrainType::GyroidCavern)
            - Vec3::new(0.0, 0.85, 0.0);
        let mut p = AcousticProbe::new();
        p.update(&f, open, 0.016);
        let e_open = p.enclosure;
        // walk into the cave: all rays refreshed after 5 frames, ~3 time constants later settled
        for _ in 0..90 {
            p.update(&f, cave, 1.0 / 60.0);
        }
        let (e_cave, _) = p.raw();
        assert!((p.enclosure - e_cave).abs() < 0.06, "{} vs {e_cave}", p.enclosure);
        assert!(p.enclosure > e_open + 0.5, "open {e_open} -> cave {}", p.enclosure);
        p.reset();
        p.update(&f, open, 0.016);
        assert_eq!(p.enclosure, e_open, "reset must re-measure all rays at once");
        assert!(p.enclosure.is_finite() && p.room_size.is_finite());
    }

    /// The probe's raycasts agree with a brute-force voxel march over the full 96 m range
    /// (`raycast_voxel` gives up after 64 sphere-trace steps; a skimming ray must not read
    /// as open sky).
    #[test]
    fn probe_matches_brute_force() {
        let f = field(TerrainType::GyroidCavern);
        let caves = spots(&f, &[20.0, 0.0, -20.0, -40.0], true);
        let (mut rays, mut false_open, mut off) = (0, 0, 0);
        for &ball in caves.iter().step_by((caves.len() / 50).max(1)) {
            let mut p = AcousticProbe::new();
            p.update(&f, ball, 0.016);
            let o = ball + Vec3::new(0.0, ORIGIN_LIFT, 0.0);
            for i in 0..RAY_COUNT {
                let mut brute = MAX_PROBE_DIST;
                let mut t = 0.0;
                while t < MAX_PROBE_DIST {
                    if f.is_voxel_solid(f.cell_of(o + p.dirs[i] * t)) {
                        brute = t;
                        break;
                    }
                    t += 0.05;
                }
                rays += 1;
                if p.dist[i] >= MAX_PROBE_DIST && brute < MAX_PROBE_DIST {
                    false_open += 1;
                } else if (p.dist[i] - brute).abs() > 0.5 {
                    off += 1;
                }
            }
        }
        eprintln!("brute-force check: {rays} rays, {false_open} false open, {off} off by > 0.5 m");
        assert!(rays >= 500);
        assert!(false_open * 100 <= rays, "{false_open} of {rays} rays missed a wall");
        assert!(off * 50 <= rays, "{off} of {rays} rays off by more than 0.5 m");
    }

    #[test]
    fn evaluate_edge_cases() {
        assert_eq!(evaluate(&[MAX_PROBE_DIST; RAY_COUNT]), (0.0, 0.5)); // nothing anywhere
        let (e, r) = evaluate(&[0.5; RAY_COUNT]); // closet
        assert!(e > 0.99 && r == 0.0);
        let (e, r) = evaluate(&[35.0; RAY_COUNT]); // big hall
        assert!(e > 0.6 && r > 0.8, "{e} {r}");
    }

    /// Cost of the per-frame work and of a full 14-ray refresh (printed; release build).
    #[test]
    fn probe_cost() {
        let f = field(TerrainType::GyroidCavern);
        let mut p = AcousticProbe::new();
        let mut worst = 0.0f64;
        let n = 300;
        let t0 = std::time::Instant::now();
        for i in 0..n {
            let pos = Vec3::new(i as f32 * 3.7 - 300.0, -60.0 + (i % 23) as f32 * 4.0, i as f32 * 1.3);
            let t = std::time::Instant::now();
            p.reset();
            p.update(&f, pos, 0.016);
            worst = worst.max(t.elapsed().as_secs_f64());
        }
        let avg_ray_us = t0.elapsed().as_secs_f64() * 1e6 / (n * RAY_COUNT) as f64;
        eprintln!(
            "probe: avg {avg_ray_us:.1} us/ray, ~{:.1} us/frame ({RAYS_PER_FRAME} rays), worst full refresh {:.3} ms",
            avg_ray_us * RAYS_PER_FRAME as f64,
            worst * 1e3
        );
    }
}
