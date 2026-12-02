//! CPU mirror of the irradiance-volume maths in shaders/fractal_voxel.hlsl
//! (CSUpdateIrradiance projection, IrradianceFromSH evaluation, the multi-bounce
//! iteration and the NaN / Inf guard), checked for exactness, non-negativity and stability.

use crate::math::Vec3;

const SH_Y0: f32 = 0.282_095;
const SH_Y1: f32 = 0.488_603;
const PI: f32 = std::f32::consts::PI;
/// IRR_MULTI_BOUNCE in the shader
const MULTI_BOUNCE: f32 = 0.84;
// below 1: every bounce carries less than the one before (energy conserving, albedo <= 1)
const _: () = assert!(MULTI_BOUNCE < 1.0);

/// The constant above is the one the shader uses, and it keeps every bounce below the one
/// before it (energy conserving for any albedo <= 1)
#[test]
fn multi_bounce_matches_shader_and_conserves_energy() {
    let src = include_str!("../shaders/fractal_voxel.hlsl");
    let line = src.lines().find(|l| l.contains("float  IRR_MULTI_BOUNCE =")).expect("IRR_MULTI_BOUNCE in the shader");
    let v: f32 = line.split('=').nth(1).unwrap().trim().trim_start_matches(|c: char| c.is_whitespace())
        .split(';').next().unwrap().trim().parse().expect("number");
    assert_eq!(v, MULTI_BOUNCE, "shader IRR_MULTI_BOUNCE {v} vs test {MULTI_BOUNCE}");
}

/// The shader's ray set (IrrRayDir): a Fibonacci hemisphere plus the exact opposite of every
/// ray (the set sums to zero). `update` turns it about Y; the shader turns it per probe by a
/// random rotation (probe_rotation below)
fn ray_dirs(rays: usize, update: u32) -> Vec<Vec3> {
    let rot = (update as f32 * 0.618_034).fract() * 2.0 * PI;
    let half = rays / 2;
    (0..rays)
        .map(|i| {
            let k = i / 2;
            let y = 1.0 - (k as f32 + 0.5) / half as f32;
            let r = (1.0 - y * y).max(0.0).sqrt();
            let phi = k as f32 * 2.399_963_2 + rot;
            let d = Vec3::new(phi.cos() * r, y, phi.sin() * r);
            if i % 2 == 1 { d * -1.0 } else { d }
        })
        .collect()
}

/// L1 SH projection of a scalar radiance function (CSUpdateIrradiance, one channel)
fn project(rays: usize, update: u32, radiance: impl Fn(Vec3) -> f32) -> [f32; 4] {
    let mut c = [0.0f32; 4];
    for d in ray_dirs(rays, update) {
        let l = radiance(d);
        c[0] += SH_Y0 * l;
        c[1] += SH_Y1 * d.x * l;
        c[2] += SH_Y1 * d.y * l;
        c[3] += SH_Y1 * d.z * l;
    }
    let w = 4.0 * PI / rays as f32;
    let c = c.map(|v| v * w);
    // the shader's guard: a non-finite probe is written as zero
    if c.iter().any(|v| !v.is_finite()) {
        [0.0; 4]
    } else {
        c
    }
}

/// IrradianceFromSH (one channel): Lambert-convolved, clamped at 0, divided by pi
fn irradiance(c: [f32; 4], n: Vec3) -> f32 {
    (0.886_227 * c[0] + 1.023_327 * (c[1] * n.x + c[2] * n.y + c[3] * n.z)).max(0.0) / PI
}

fn normals() -> Vec<Vec3> {
    ray_dirs(64, 7)
}

/// Average over many turned ray sets, like the smoothing over neighbouring probes (each with
/// its own rotation)
fn project_avg(radiance: impl Fn(Vec3) -> f32 + Copy) -> [f32; 4] {
    let mut acc = [0.0f32; 4];
    let n = 64;
    for u in 0..n {
        let c = project(8, u, radiance);
        for k in 0..4 {
            acc[k] += c[k] / n as f32;
        }
    }
    acc
}

/// IRR_RAYS_DENSE in the shader: the final pass's ray count
const RAYS_DENSE: usize = 64;

fn shader_int(name: &str) -> usize {
    let src = include_str!("../shaders/fractal_voxel.hlsl");
    let line = src.lines().find(|l| l.contains(name) && l.contains('=')).unwrap_or_else(|| panic!("{name} in the shader"));
    line.split('=').nth(1).unwrap().split(';').next().unwrap().trim().parse().expect("integer")
}

/// The dense final pass: the shader's count, made of opposite pairs (even), and the set sums
/// to zero for every rotation (no bias in the directional coefficients)
#[test]
fn dense_ray_set_matches_shader_and_is_pair_symmetric() {
    assert_eq!(shader_int("int    IRR_RAYS_DENSE"), RAYS_DENSE);
    assert_eq!(shader_int("int    IRR_RAYS_BAKE"), 16);
    assert_eq!(RAYS_DENSE % 2, 0);
    for update in [0, 5, 13] {
        let s = ray_dirs(RAYS_DENSE, update).into_iter().fold(Vec3::new(0.0, 0.0, 0.0), |a, d| a + d);
        assert!(s.length() < 1e-4, "update {update}: the 64 rays sum to {s:?}");
    }
}

/// What the dense pass is for: a probe whose rays may or may not slip through a small hole
/// (a narrow bright cone: sky / sunlit wall behind a Menger hole, everything else dark).
/// Over many hole positions the probe-to-probe spread of the result (the blotches) falls
/// to ~1/2 the standard deviation (1/4 the variance) with 64 rays instead of 16.
#[test]
fn dense_rays_cut_the_hole_variance() {
    let spread = |rays: usize| {
        let mut seed = 0x9e37_79b9u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) as f32 / 16_777_216.0
        };
        let n = 400;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            let axis = Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5).normalize();
            // a hole of ~25 deg half angle, 8x brighter than the dark walls
            let c = project(rays, 0, |d| if d.dot(axis) > 0.906 { 8.0 } else { 0.0 });
            v.push(irradiance(c, Vec3::new(0.0, 1.0, 0.0)) + irradiance(c, Vec3::new(0.0, -1.0, 0.0)));
        }
        let mean = v.iter().sum::<f32>() / n as f32;
        (v.iter().map(|x| (x - mean) * (x - mean)).sum::<f32>() / n as f32).sqrt() / mean
    };
    let (s16, s64) = (spread(16), spread(RAYS_DENSE));
    eprintln!("hole spread: 16 rays {s16:.3}, 64 rays {s64:.3}");
    assert!(s64 < 0.6 * s16, "64 rays {s64} vs 16 rays {s16}");
}

/// A uniform sky of radiance L lights every surface with exactly L (engine convention
/// albedo * irradiance / pi), for every normal.
#[test]
fn uniform_sky_is_exact() {
    for rays in [16, RAYS_DENSE] {
        let c = project(rays, 3, |_| 1.0);
        for n in normals() {
            let e = irradiance(c, n);
            assert!((e - 1.0).abs() < 0.02, "{rays} rays: uniform sky gives {e} for {n:?}");
        }
    }
}

/// Light from the upper hemisphere only: an up-facing surface gets all of it, a
/// down-facing one none (L1 is exact for this case), a wall half.
#[test]
fn half_sky_is_directional() {
    let c = project_avg(|d| if d.y > 0.0 { 1.0 } else { 0.0 });
    let up = irradiance(c, Vec3::new(0.0, 1.0, 0.0));
    let down = irradiance(c, Vec3::new(0.0, -1.0, 0.0));
    let wall = irradiance(c, Vec3::new(1.0, 0.0, 0.0));
    eprintln!("half sky: up {up:.3}, wall {wall:.3}, down {down:.3}");
    assert!((up - 1.0).abs() < 0.08 && down < 0.08 && (wall - 0.5).abs() < 0.08);
}

/// L1 rings below zero for strongly directional light; the clamp keeps every evaluation
/// non-negative and finite (sun-like spots, narrow cave openings, random fields).
#[test]
fn evaluation_is_never_negative() {
    let mut seed = 0x2545_f491u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as f32 / 16_777_216.0
    };
    for case in 0..200 {
        let axis = Vec3::new(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5).normalize();
        let power = 1.0 + rnd() * 400.0;
        let sharp = 1.0 + rnd() * 60.0;
        for rays in [16, RAYS_DENSE] {
            let c = project(rays, case, |d| power * d.dot(axis).max(0.0).powf(sharp));
            for n in normals() {
                let e = irradiance(c, n);
                assert!(e.is_finite() && e >= 0.0, "case {case}, {rays} rays: {e}");
            }
            // without the clamp the opposite side would go negative: the clamp is load-bearing
            let raw = 0.886_227 * c[0] - 1.023_327 * (c[1] * axis.x + c[2] * axis.y + c[3] * axis.z);
            assert!(raw <= 0.886_227 * c[0] + 1e-3);
        }
    }
}

/// The multi-bounce iteration: probe irradiance E = sky + sun bounce + albedo x k x E
/// (previous pass, k = IRR_MULTI_BOUNCE). With albedo <= 1 the gain per bounce is <= k < 1,
/// so the iteration converges to (sky + sun) / (1 - k x albedo) and never runs away, even
/// when every direction sees a lit wall (closed white box).
#[test]
fn multi_bounce_converges() {
    for (albedo, rays) in [(0.3f32, 16), (0.8, 16), (1.0, 16), (0.85, RAYS_DENSE), (1.0, RAYS_DENSE)] {
        let direct = 2.0; // sky + sun light arriving at the probe
        let mut e = 0.0f32;
        let mut prev_step = f32::MAX;
        for pass in 0..200 {
            // a closed box: every probe ray hits a wall lit by the previous pass
            let c = project(rays, pass, |_| direct + albedo * MULTI_BOUNCE * e);
            let next = irradiance(c, Vec3::new(0.0, 1.0, 0.0));
            let step = (next - e).abs();
            assert!(step <= prev_step + 1e-3, "albedo {albedo}: not contracting at pass {pass}");
            prev_step = step;
            e = next;
        }
        let limit = direct / (1.0 - albedo * MULTI_BOUNCE);
        eprintln!("albedo {albedo}: converged to {e:.3} (limit {limit:.3})");
        assert!((e - limit).abs() < 0.05 * limit, "albedo {albedo}: {e} vs {limit}");
        assert!(e.is_finite() && e <= 1.05 * direct / (1.0 - MULTI_BOUNCE));
    }
}

/// A NaN / Inf ray result (a broken hit shader, an overflow) must not poison the volume:
/// the probe is written as zero and evaluates to zero.
#[test]
fn non_finite_probes_are_zeroed() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let c = project(16, 1, |d| if d.y > 0.9 { bad } else { 1.0 });
        assert_eq!(c, [0.0; 4]);
        assert_eq!(irradiance(c, Vec3::new(0.0, 1.0, 0.0)), 0.0);
    }
    // extreme but finite radiance stays finite
    let c = project(16, 2, |_| 6.0e4); // R16_FLOAT max is 65504
    assert!(c.iter().all(|v| v.is_finite()));
}

/// IRR_RAY_TURN in the shader: the largest per-probe turn of the ray set (rad)
const RAY_TURN: f32 = 0.44;

/// IrrProbeRotation in the shader (World 1): a random axis and a random angle up to
/// RAY_TURN, from a hash of the probe index
fn probe_rotation(id: [u32; 3]) -> ([[f32; 3]; 3], f32) {
    let mut h = id[0].wrapping_mul(73_856_093) ^ id[1].wrapping_mul(19_349_663) ^ id[2].wrapping_mul(83_492_791);
    h = h.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let h2 = h.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let h3 = h2.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    let u = |v: u32| (v >> 8) as f32 / 16_777_216.0;
    let (u1, u2, u3) = (u(h), u(h2), u(h3));
    let cz = 1.0 - 2.0 * u2;
    let sz = (1.0 - cz * cz).max(0.0).sqrt();
    let axis = Vec3::new(sz * (2.0 * PI * u3).cos(), cz, sz * (2.0 * PI * u3).sin());
    let half = 0.5 * RAY_TURN * u1;
    let (x, y, z, w) = (axis.x * half.sin(), axis.y * half.sin(), axis.z * half.sin(), half.cos());
    let m = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ];
    (m, 2.0 * half)
}

fn rotate(m: &[[f32; 3]; 3], d: Vec3) -> Vec3 {
    Vec3::new(
        m[0][0] * d.x + m[0][1] * d.y + m[0][2] * d.z,
        m[1][0] * d.x + m[1][1] * d.y + m[1][2] * d.z,
        m[2][0] * d.x + m[2][1] * d.y + m[2][2] * d.z,
    )
}

/// The per-probe turn (the cure for the shared-ray-set blotches of World 1) keeps everything
/// the projection relies on: a proper rotation (orthonormal, det +1), the turned set still
/// sums to zero and a uniform sky still lights every normal with exactly L. The turns stay
/// within IRR_RAY_TURN and spread over it (neighbouring probes really do differ).
#[test]
fn probe_rotation_keeps_the_set_exact_and_differs_per_probe() {
    let src = include_str!("../shaders/fractal_voxel.hlsl");
    assert!(src.contains("mul(rotation, IrrRayDir(ray, rays))"), "the chunk kernel turns the rays per probe");
    assert!(src.contains("float3 dir = mul(rotation, IrrRayDir(i, rays));"), "so does the world-load bake kernel");
    assert!(src.contains(&format!("static const float IRR_RAY_TURN = {RAY_TURN};")));
    let mut angles = Vec::new();
    for x in 0..8u32 {
        for z in 0..8u32 {
            let id = [x, 40 + (x + z) % 3, z];
            let (m, angle) = probe_rotation(id);
            angles.push(angle);
            let (c0, c1, c2) = (Vec3::new(m[0][0], m[1][0], m[2][0]), Vec3::new(m[0][1], m[1][1], m[2][1]), Vec3::new(m[0][2], m[1][2], m[2][2]));
            for (a, b, want) in [(c0, c0, 1.0), (c1, c1, 1.0), (c2, c2, 1.0), (c0, c1, 0.0), (c1, c2, 0.0), (c0, c2, 0.0)] {
                assert!((a.dot(b) - want).abs() < 1e-4, "{id:?}: not orthonormal");
            }
            assert!((c0.cross(c1).dot(c2) - 1.0).abs() < 1e-4, "{id:?}: not a proper rotation");
            // the turn angle from the trace: 1 + 2 cos(angle)
            let trace = m[0][0] + m[1][1] + m[2][2];
            assert!((((trace - 1.0) / 2.0).clamp(-1.0, 1.0).acos() - angle).abs() < 1e-3);
            for rays in [16, RAYS_DENSE] {
                let set: Vec<Vec3> = ray_dirs(rays, 0).into_iter().map(|d| rotate(&m, d)).collect();
                let s = set.iter().fold(Vec3::new(0.0, 0.0, 0.0), |a, d| a + *d);
                assert!(s.length() < 1e-4, "{id:?}, {rays} rays: sum {s:?}");
                let mut c = [0.0f32; 4];
                for d in &set {
                    c[0] += SH_Y0;
                    c[1] += SH_Y1 * d.x;
                    c[2] += SH_Y1 * d.y;
                    c[3] += SH_Y1 * d.z;
                }
                let c = c.map(|v| v * 4.0 * PI / rays as f32);
                for n in normals() {
                    assert!((irradiance(c, n) - 1.0).abs() < 0.02, "{id:?}: uniform sky");
                }
            }
        }
    }
    let mean = angles.iter().sum::<f32>() / angles.len() as f32;
    assert!(angles.iter().all(|&a| (0.0..=RAY_TURN + 1e-5).contains(&a)));
    assert!((mean - RAY_TURN / 2.0).abs() < 0.06, "turns spread over 0..{RAY_TURN}: mean {mean}");
    assert!(angles.iter().filter(|&&a| a > 0.1).count() > angles.len() / 2);
}