//! Dynamic point lights (experimental branch exp/point-lights): additive light on top of the
//! sun / sky / irradiance lighting, which they never change. Up to MAX_LIGHTS on existing game
//! elements: every uncollected Shard crystal, and the ball while the right button charges.
//!
//! CSResolve adds albedo x colour x a windowed inverse-square falloff x (N.L + wrap) to the
//! terrain. No shadows: the baked distance volume is not metric in Worlds 2 / 3, a plain step
//! march would cast false ones.

use crate::d3d12::FrameParams;
use crate::math::{Mat4, Vec3};
use crate::world::Shard;

pub const MAX_LIGHTS: usize = 8;

/// Shard: radius (m), colour (the crystal's emission (2.4, 2.0, 1.1), normalised), intensity
const SHARD_RADIUS: f32 = 16.0;
const SHARD_COLOR: [f32; 3] = [1.0, 0.833, 0.458];
const SHARD_INTENSITY: f32 = 3.5;
/// The ball while charging: radius from no to full charge (m), the colour of its own charge
/// glow (ShadeBall in the shader), the intensity at full charge - kept low, the ball sits in the
/// auto exposure's centre weight (the change must stay inside its +-1 EV dead zone)
const CHARGE_RADIUS: [f32; 2] = [8.0, 14.0];
const CHARGE_COLOR: [f32; 3] = [1.0, 0.55, 0.15];
const CHARGE_INTENSITY: f32 = 1.5;
const CHARGE_MIN: f32 = 0.01;
/// Lights whose sphere starts farther than this from the camera are left out (m)
const LIGHT_VIEW_DIST: f32 = 120.0;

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

/// A light before culling
#[derive(Clone, Copy, Debug)]
struct LightCand {
    pos: Vec3,
    radius: f32,
    /// linear colour x intensity
    color: [f32; 3],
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

/// Ascending by `key`, stable: an insertion sort (a handful of lights) instead of std's sort,
/// whose instantiation costs kilobytes of exe
fn sort_small<T>(v: &mut [T], key: impl Fn(&T) -> f32) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && key(&v[j - 1]) > key(&v[j]) {
            v.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// Pack this frame's lights into `params` (the count says how many, the slots past it stay
/// zero). Shards are single objects drawn at their own position (the terrain repeats, they do
/// not), so their light stays there unwrapped; the ball is next to the camera.
pub fn fill(params: &mut FrameParams, eye: Vec3, view_proj: &Mat4, shards: &[Shard], time: f32, ball: Vec3, charge: f32) {
    params.dyn_light_pos_rad = [[0.0; 4]; MAX_LIGHTS];
    params.dyn_light_color = [[0.0; 4]; MAX_LIGHTS];

    let scale = |c: [f32; 3], k: f32| [c[0] * k, c[1] * k, c[2] * k];
    let mut cands: Vec<LightCand> = shards
        .iter()
        .filter(|s| s.active)
        .map(|s| LightCand { pos: s.crystal_center(time), radius: SHARD_RADIUS, color: scale(SHARD_COLOR, SHARD_INTENSITY) })
        .collect();
    if charge > CHARGE_MIN {
        let c = charge.min(1.0);
        let radius = CHARGE_RADIUS[0] + (CHARGE_RADIUS[1] - CHARGE_RADIUS[0]) * c;
        cands.push(LightCand { pos: ball, radius, color: scale(CHARGE_COLOR, CHARGE_INTENSITY * c) });
    }
    let lights = select_lights(cands, eye, &Frustum::new(view_proj));
    for (i, l) in lights.iter().enumerate() {
        params.dyn_light_pos_rad[i] = l.pos.to4(l.radius);
        params.dyn_light_color[i] = [l.color[0], l.color[1], l.color[2], 0.0];
    }
    params.dyn_light_count = lights.len() as u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_proj(eye: Vec3, forward: Vec3) -> Mat4 {
        Mat4::perspective_lh(60f32.to_radians(), 16.0 / 9.0, 0.3, 3000.0) * Mat4::look_to_lh(eye, forward, Vec3::UP)
    }

    fn shard(base: Vec3, active: bool) -> Shard {
        Shard { base, phase_offset: 0.0, angle_deg: 0.0, active }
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
    fn culling_caps_and_sorts() {
        let eye = Vec3::new(0.0, 5.0, 0.0);
        let fwd = Vec3::new(0.0, 0.0, 1.0);
        let fr = Frustum::new(&view_proj(eye, fwd));
        // frustum: ahead in, behind out, a light behind but its sphere reaching the near plane in
        assert!(fr.sphere_visible(eye + fwd * 20.0, 0.1));
        assert!(!fr.sphere_visible(eye - fwd * 20.0, 5.0));
        assert!(fr.sphere_visible(eye - fwd * 4.0, 5.0));

        // 12 visible lights: the 8 most important (nearest here) are kept, in that order
        let cands: Vec<LightCand> = (0..12).map(|i| LightCand { pos: eye + fwd * (5.0 + i as f32 * 3.0), radius: 10.0, color: [1.0, 1.0, 1.0] }).collect();
        let sel = select_lights(cands, eye, &fr);
        assert_eq!(sel.len(), MAX_LIGHTS);
        assert!(sel.windows(2).all(|w| (w[0].pos - eye).length() <= (w[1].pos - eye).length()));
        assert!((sel[0].pos - (eye + fwd * 5.0)).length() < 1e-4);
        // the small sort: ascending and stable
        let mut v: Vec<(f32, usize)> = [3.0, 1.0, 2.0, 1.0, 0.5, 3.0].iter().copied().zip(0..).collect();
        sort_small(&mut v, |x| x.0);
        assert_eq!(v, [(0.5, 4), (1.0, 1), (1.0, 3), (2.0, 2), (3.0, 0), (3.0, 5)]);
        // a light beyond the view distance (its sphere starting past 120 m) is left out
        let far = LightCand { pos: eye + fwd * (LIGHT_VIEW_DIST + 17.0), radius: 16.0, color: [1.0; 3] };
        assert!(select_lights(vec![far], eye, &fr).is_empty());
    }

    #[test]
    fn shards_and_charge() {
        let eye = Vec3::new(0.0, 5.0, 0.0);
        let fwd = Vec3::new(0.0, 0.0, 1.0);
        let vp = view_proj(eye, fwd);
        let ball = eye + fwd * 5.0;
        let mut params = FrameParams::default();
        let count = |p: &mut FrameParams, shards: &[Shard], charge: f32| {
            fill(p, eye, &vp, shards, 0.0, ball, charge);
            p.dyn_light_count
        };

        // uncollected Shards are lit, collected ones dark; nothing past the count is uploaded
        let four = |first: bool| [shard(Vec3::new(-10.0, 0.0, 30.0), first), shard(Vec3::new(0.0, 0.0, 30.0), false), shard(Vec3::new(10.0, 0.0, 30.0), true), shard(Vec3::new(20.0, 0.0, 30.0), true)];
        let shards = four(true);
        assert_eq!(count(&mut params, &shards, 0.0), 3);
        assert_eq!(params.dyn_light_count, 3);
        let shard_rgb = [SHARD_COLOR[0] * SHARD_INTENSITY, SHARD_COLOR[1] * SHARD_INTENSITY, SHARD_COLOR[2] * SHARD_INTENSITY, 0.0];
        assert!(params.dyn_light_color[..3].iter().all(|c| *c == shard_rgb));
        assert!(params.dyn_light_pos_rad[..3].iter().all(|p| p[3] == SHARD_RADIUS && p[2] > 29.0));
        assert!(params.dyn_light_pos_rad[3..].iter().chain(&params.dyn_light_color[3..]).all(|v| *v == [0.0; 4]));
        // a Shard collected in this frame goes dark at once
        assert_eq!(count(&mut params, &four(false), 0.0), 2);
        assert!(params.dyn_light_pos_rad[2..].iter().all(|v| *v == [0.0; 4]));

        // the charge light: none below CHARGE_MIN, then colour and radius follow the charge
        let charge_light = |p: &FrameParams| (0..p.dyn_light_count as usize).find(|&i| (Vec3::new(p.dyn_light_pos_rad[i][0], p.dyn_light_pos_rad[i][1], p.dyn_light_pos_rad[i][2]) - ball).length() < 1e-4);
        assert_eq!(count(&mut params, &[], CHARGE_MIN * 0.5), 0);
        assert_eq!(count(&mut params, &[], 0.5), 1);
        let half = params.dyn_light_color[0];
        assert!((params.dyn_light_pos_rad[0][3] - (CHARGE_RADIUS[0] + CHARGE_RADIUS[1]) * 0.5).abs() < 1e-5);
        assert_eq!(count(&mut params, &shards, 1.0), 4);
        let i = charge_light(&params).expect("no charge light at full charge");
        assert_eq!(params.dyn_light_pos_rad[i][3], CHARGE_RADIUS[1]);
        for k in 0..3 {
            assert!((params.dyn_light_color[i][k] - CHARGE_COLOR[k] * CHARGE_INTENSITY).abs() < 1e-5);
            assert!((half[k] * 2.0 - params.dyn_light_color[i][k]).abs() < 1e-5);
        }
        // past full (never expected) it stays at full
        count(&mut params, &[], 1.7);
        assert_eq!(params.dyn_light_pos_rad[0][3], CHARGE_RADIUS[1]);

        // no charge, every Shard far away or behind the camera: nothing uploaded at all
        let away = [shard(Vec3::new(0.0, 0.0, 200.0), true), shard(Vec3::new(0.0, 0.0, -60.0), true)];
        params = FrameParams { dyn_light_count: 7, dyn_light_pos_rad: [[1.0; 4]; 8], dyn_light_color: [[1.0; 4]; 8], ..FrameParams::default() };
        assert_eq!(count(&mut params, &away, 0.0), 0);
        assert_eq!(params.dyn_light_count, 0);
        assert!(params.dyn_light_pos_rad.iter().chain(&params.dyn_light_color).all(|v| *v == [0.0; 4]));

        // more Shards than slots: capped at MAX_LIGHTS, the charge light kept (it is the nearest)
        let many: Vec<Shard> = (0..12).map(|k| shard(Vec3::new(k as f32 * 4.0 - 22.0, 0.0, 40.0), true)).collect();
        assert_eq!(count(&mut params, &many, 1.0), MAX_LIGHTS as u32);
        assert!(charge_light(&params).is_some());
    }

    /// The charge light has the colour of the ball's own charge glow
    #[test]
    fn charge_light_matches_the_ball_glow() {
        let hlsl = include_str!("../shaders/fractal_voxel.hlsl");
        assert!(hlsl.contains("float3 glow = float3(1.0, 0.55, 0.15) * (_PlayerState.x"), "ShadeBall's charge glow colour changed");
        assert_eq!(CHARGE_COLOR, [1.0, 0.55, 0.15]);
    }
}
