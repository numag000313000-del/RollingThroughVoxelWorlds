//! Orbit follow camera around the ball.
//! Based on Cinemachine OrbitalFollow (Sphere, radius 5) + PlayerController dynamic FOV +
//! `FractalCameraCollision`, adjusted after play-testing:
//! - the orbit pivot follows the ball instantly in X / Z (no 1 s Cinemachine lag), so the
//!   player can look sideways / backwards at any speed; speed is conveyed by FOV and a slight
//!   pull-back. Its height filters out the ball's bounce on the 0.25 m voxel steps.
//! - wall avoidance: a sphere cast against the continuous SDF (metric distance), so the
//!   camera glides along slopes instead of stepping with the voxels; the spring arm snaps in
//!   immediately and eases back out
//! - near the floor the camera is lifted and slid outward instead of collapsing into the ball

use crate::input::FrameInput;
use crate::math::{Mat4, Vec3};
use crate::sdf::{Field, TerrainType};

pub(crate) const ORBIT_RADIUS: f32 = 5.0;
/// Extra orbit distance at high speed: log curve 25 -> 1000 m/s gives 5.0 m -> 7.5 m
pub(crate) const SPEED_EXTRA_RADIUS: f32 = 2.5;
const SPEED_EXTRA_FROM: f32 = 25.0;
const SPEED_EXTRA_TO: f32 = 1000.0;
const SPEED_EXTRA_SCALE: f32 = 60.0;
const RADIUS_SMOOTH_S: f32 = 0.4;
/// Look-up limit (negative pitch = camera below the pivot, looking up)
pub(crate) const PITCH_MIN_DEG: f32 = -50.0;
const PITCH_MAX_DEG: f32 = 75.0;
const PITCH_DEFAULT_DEG: f32 = 17.5;
/// Pivot = ball centre + this height. X / Z are locked to the (render-interpolated) ball:
/// even 0.02 s of lag would trail 1.2 m behind at 60 m/s.
pub(crate) const PIVOT_HEIGHT: f32 = 0.35;
/// Pivot height filter against the ball's bounce on the voxel stair steps (a few cm, at
/// ~10-20 Hz on a slope): this time constant (s) for small gaps, tightened as the gap grows
/// (tau / (1 + (gap / PIVOT_Y_GAP)^2)), so jumps, falls and fast slopes trail by ~0.1 m at most
const PIVOT_Y_TAU: f32 = 0.03;
const PIVOT_Y_GAP: f32 = 0.05;
/// Ground reference (r23): on a voxelised slope the ball goes down a 0.25 m staircase - it
/// rolls along a tread, rising above the continuous slope, then drops a step - and the arm,
/// grazing the slope behind it, turned that into a ~0.5 m in-out saw of the camera. The
/// pivot height drops the stair-step part of the ball's offset from the continuous surface:
/// the offset minus its running mean (time constant MEAN_S; the ball rides the stair noses,
/// on average ~0.15 m above the continuous slope, and the pivot keeps that mean - its
/// framing and clearance stay what they were). Switched on and off in time, never by place
/// (a place-based switch stepped the pivot's velocity at a take-off / landing): a weight
/// ramps (time constant RAMP_S) toward 1 while the ball is on the ground of a floor / slope
/// (normal y from NORMAL_FROM, full at NORMAL_FULL), toward 0 in the air (the normal and the
/// mean hold there). Exact over the stair range (KNEE either side), saturating smoothly
/// beyond it (at most LIMIT). Smooth worlds only: World 1's Menger floors are flat, the
/// voxels add no stairs there.
const GROUND_REF_NORMAL_FROM: f32 = 0.55;
const GROUND_REF_NORMAL_FULL: f32 = 0.75;
const GROUND_REF_RAMP_S: f32 = 0.1;
const GROUND_REF_MEAN_S: f32 = 0.6;
const GROUND_REF_KNEE: f32 = 0.15;
const GROUND_REF_LIMIT: f32 = 0.25;

// FOV (vertical). PlayerController went linear 60 -> 100 and was pinned at 100 from 50 m/s;
// now two log segments keep widening up to 1000 m/s.
const DEFAULT_FOV: f32 = 60.0;
const FOV_AT_100: f32 = 98.0;
const MAX_FOV: f32 = 122.0;
const SPEED_THRESHOLD: f32 = 25.0;
const FOV_SMOOTH_SPEED: f32 = 5.0;

/// Target FOV for a speed: 60 deg up to 25 m/s, log to 98 deg at 100 m/s, log to 122 deg at 1000 m/s.
pub fn fov_for_speed(speed: f32) -> f32 {
    if speed <= SPEED_THRESHOLD {
        DEFAULT_FOV
    } else if speed <= 100.0 {
        let t = (1.0 + (speed - SPEED_THRESHOLD) / 35.0).ln() / (1.0f32 + 75.0 / 35.0).ln();
        DEFAULT_FOV + (FOV_AT_100 - DEFAULT_FOV) * t
    } else {
        let t = (1.0 + (speed - 100.0) / 150.0).ln() / (1.0f32 + 900.0 / 150.0).ln();
        (FOV_AT_100 + (MAX_FOV - FOV_AT_100) * t).min(MAX_FOV)
    }
}

// First-person view (exp/fpv-elytra, F once all the Shards are in)
/// The eye over the ball's centre (lower where the near plane would reach geometry: the ball
/// itself is not drawn in first person)
pub const FPV_EYE_HEIGHT: f32 = 0.25;
const FPV_EYE_CLEARANCE: f32 = NEAR_CLIP + 0.05;
const FPV_PITCH_LIMIT_DEG: f32 = 85.0;
/// FOV: DEFAULT_FOV up to SPEED_THRESHOLD, then saturating toward FPV_FOV_MAX (79 deg at
/// 60 m/s, 92 at 100, 105 at 220)
pub const FPV_FOV_MAX: f32 = 108.0;
const FPV_FOV_SCALE: f32 = 70.0;
/// Bank: a quarter of a coordinated turn's (atan(BANK_GAIN x speed x yaw rate / g)), eased
/// into BANK_MAX_DEG (tanh, no hard stop), then followed with BANK_SMOOTH_S both ways
pub const BANK_MAX_DEG: f32 = 18.0;
const BANK_GAIN: f32 = 0.25;
const BANK_SMOOTH_S: f32 = 0.35;
/// The yaw rate (deg / s) behind the bank, filtered (raw mouse deltas come in bursts; a
/// single flick of the mouse barely tilts the view)
const YAW_RATE_SMOOTH_S: f32 = 0.2;
const G: f32 = 9.81;

/// First-person FOV for a speed: no wider than FPV_FOV_MAX at any speed
pub fn fpv_fov_for_speed(speed: f32) -> f32 {
    if speed <= SPEED_THRESHOLD {
        DEFAULT_FOV
    } else {
        DEFAULT_FOV + (FPV_FOV_MAX - DEFAULT_FOV) * (1.0 - (-(speed - SPEED_THRESHOLD) / FPV_FOV_SCALE).exp())
    }
}

/// Bank (deg, + = right side down) of a coordinated turn at `yaw_rate` (deg / s, + = right)
/// and `speed` (m/s), within +-BANK_MAX_DEG
pub fn bank_for_turn(speed: f32, yaw_rate: f32) -> f32 {
    let bank = (BANK_GAIN * speed * yaw_rate.to_radians() / G).atan().to_degrees();
    BANK_MAX_DEG * (bank / BANK_MAX_DEG).tanh()
}

/// The first-person eye for the ball centre `ball`: FPV_EYE_HEIGHT up, or lower (down to the
/// centre) where that has less than the near plane's clearance (a low ceiling)
pub fn fpv_eye(field: &Field, ball: Vec3) -> Vec3 {
    for h in [FPV_EYE_HEIGHT, FPV_EYE_HEIGHT * 0.5] {
        let eye = ball + Vec3::new(0.0, h, 0.0);
        if field.metric_sdf(eye) >= FPV_EYE_CLEARANCE {
            return eye;
        }
    }
    ball
}

/// Extra orbit distance for a speed (log curve, 0 .. SPEED_EXTRA_RADIUS).
fn extra_radius_for_speed(speed: f32) -> f32 {
    let s = (speed - SPEED_EXTRA_FROM).max(0.0);
    let t = (1.0 + s / SPEED_EXTRA_SCALE).ln()
        / (1.0 + (SPEED_EXTRA_TO - SPEED_EXTRA_FROM) / SPEED_EXTRA_SCALE).ln();
    SPEED_EXTRA_RADIUS * t.min(1.0)
}

// Collision (r23): a sphere cast against the continuous SDF in metric distance. It replaced
// a voxel ray (hit distance on the 0.25 m grid) plus pull-ins of 0.125 m against the raw
// field (0.26 x height in World 2): a stepped target distance that, snapped in and eased
// out, sawed the camera back and forth along the World 2 stair slopes.
/// Camera protection radius (metric): the near plane (0.3 m) plus the corner of a 0.25 m
/// voxel sticking out of the continuous surface (up to sqrt(3) / 2 x 0.25 = 0.217 m)
pub const CAMERA_RADIUS: f32 = 0.45;
const MIN_DISTANCE_FROM_PIVOT: f32 = 0.05;
/// The pivot -> camera path is cast with this radius (the camera's own clearance is checked
/// separately), or with this share of the pivot's clearance where that is less
const PATH_RADIUS: f32 = 0.1;
const START_CLEARANCE_SHARE: f32 = 0.8;
/// Spring arm: shrinks at once (never left inside geometry), extends at this rate
/// (1 - exp(-rate dt) per frame: ~80 % of the way back after 0.3 s)
const ARM_EXTEND_RATE: f32 = 6.0;
/// While obstructed, extensions smaller than this are ignored (no shimmer along a slope at
/// low speed or at rest); the free orbit radius is always reached exactly
const ARM_DEADZONE: f32 = 0.025;
pub const BALL_RADIUS: f32 = 0.5;
/// Main.unity Lens NearClipPlane
pub const NEAR_CLIP: f32 = 0.3;
/// Keep the camera at least this far from the ball centre (ball + near clip + margin)
pub const MIN_CAMERA_DIST: f32 = BALL_RADIUS + NEAR_CLIP + 0.35;
/// Camera height above a floor it has been lifted onto (>= CAMERA_RADIUS)
const FLOOR_MARGIN: f32 = 0.5;
/// Narrow places where no point of the arm has CAMERA_RADIUS of clearance: the near plane
/// plus a margin
const CAMERA_RADIUS_MIN: f32 = NEAR_CLIP + 0.05;
/// Every near-plane corner (up to 0.46 m from the eye at 60 deg, further than
/// CAMERA_RADIUS) keeps this metric distance from the continuous surface: more than a
/// voxel's protrusion (0.217 m), so it is never inside a voxel the renderer draws
const CORNER_CLEARANCE: f32 = 0.23;
/// Window aspect for the near plane until the renderer sets it
const DEFAULT_ASPECT: f32 = 16.0 / 9.0;
/// Backward clearance search: steps (m), their budget, bisections of the last one
const BACK_MIN_STEP: f32 = 0.04;
const BACK_MAX_STEP: f32 = 0.5;
const BACK_MAX_STEPS: u32 = 192;
const BACK_BISECTIONS: u32 = 8;

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The stair-range offset: identity up to +-KNEE, then a smooth (C1) saturation toward
/// +-LIMIT, so the pivot never moves against the ball
fn soft_clamp(e: f32) -> f32 {
    let over = e.abs() - GROUND_REF_KNEE;
    if over <= 0.0 {
        return e;
    }
    let room = GROUND_REF_LIMIT - GROUND_REF_KNEE;
    e.signum() * (GROUND_REF_KNEE + room * (over / room).tanh())
}

/// The pivot's ground reference (see GROUND_REF_*): the stair-step part of the ball's
/// vertical offset from the continuous surface (its metric clearance beyond its radius,
/// minus the running mean of that, over the ground normal's y), weighted in time. Positive
/// on a voxel tread rising above the slope.
#[derive(Clone, Copy, Debug)]
struct GroundRef {
    weight: f32,
    /// Ground normal y (held while airborne; < 0: unset)
    ny: f32,
    /// Running mean of the clearance offset (held while airborne)
    mean: f32,
}

impl GroundRef {
    const fn new() -> Self {
        GroundRef { weight: 0.0, ny: -1.0, mean: 0.0 }
    }

    fn offset(&mut self, field: &Field, ball: Vec3, grounded: bool, dt: f32) -> f32 {
        if field.terrain == TerrainType::MengerCathedral {
            return 0.0;
        }
        let e = field.metric_sdf(ball) - BALL_RADIUS;
        // (after a reset: everything at once)
        let fresh = self.ny < 0.0;
        if grounded || fresh {
            self.ny = field.surface_normal(ball).y;
            self.mean = if fresh { e } else { self.mean + (e - self.mean) * exp_blend(dt, GROUND_REF_MEAN_S) };
        }
        let target = if grounded { smoothstep(GROUND_REF_NORMAL_FROM, GROUND_REF_NORMAL_FULL, self.ny) } else { 0.0 };
        self.weight = if fresh { target } else { self.weight + (target - self.weight) * exp_blend(dt, GROUND_REF_RAMP_S) };
        if self.weight < 1e-3 {
            return 0.0;
        }
        self.weight * soft_clamp(e - self.mean) / self.ny.max(GROUND_REF_NORMAL_FROM)
    }
}

fn exp_blend(dt: f32, time_constant: f32) -> f32 {
    if time_constant <= 0.0 {
        1.0
    } else {
        1.0 - (-dt.max(0.0) / time_constant).exp()
    }
}

/// Corners of the near plane of a camera at `pos` looking along `forward`; `view`: vertical
/// FOV (deg) and aspect
fn near_plane_corners(pos: Vec3, forward: Vec3, view: (f32, f32)) -> [Vec3; 4] {
    let r = Vec3::UP.cross(forward);
    let right = if r.length() > 1e-4 { r.normalize() } else { Vec3::new(1.0, 0.0, 0.0) };
    let up = forward.cross(right);
    let hh = NEAR_CLIP * (view.0 * 0.5).to_radians().tan();
    let (x, y) = (right * (hh * view.1), up * hh);
    let c = pos + forward * NEAR_CLIP;
    [c + x + y, c - x + y, c + x - y, c - x - y]
}

/// Back from `from + dir * t_end` toward `from`: the largest t in [0, t_end] where
/// `deficit` (the clearance missing there, <= 0: clear) is satisfied, bisected to ~2 mm;
/// None if nowhere. Steps back by the missing clearance (a metric distance changes by at
/// most the step), so no clear stretch is skipped.
fn last_clear(from: Vec3, dir: Vec3, t_end: f32, deficit: impl Fn(Vec3) -> f32) -> Option<f32> {
    let mut t = t_end.max(0.0);
    let mut d = deficit(from + dir * t);
    if d <= 0.0 {
        return Some(t);
    }
    for _ in 0..BACK_MAX_STEPS {
        if t <= 0.0 {
            return None;
        }
        let prev = (t - d.clamp(BACK_MIN_STEP, BACK_MAX_STEP)).max(0.0);
        let d_prev = deficit(from + dir * prev);
        if d_prev <= 0.0 {
            // clear at prev, not at t
            let (mut lo, mut hi) = (prev, t);
            for _ in 0..BACK_BISECTIONS {
                let mid = 0.5 * (lo + hi);
                if deficit(from + dir * mid) <= 0.0 {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return Some(lo);
        }
        t = prev;
        d = d_prev;
    }
    None
}

/// The camera's distance from the pivot: snaps in at once (a shorter free distance is taken
/// as it is, also while paused, so the camera is never left inside geometry), eases back out
/// frame-rate independently. Unset after a reset: the next target is taken as it is.
#[derive(Clone, Copy, Debug)]
pub struct SpringArm {
    dist: f32,
}

impl SpringArm {
    pub const fn new() -> Self {
        SpringArm { dist: -1.0 }
    }

    pub fn reset(&mut self) {
        self.dist = -1.0;
    }

    #[cfg(test)]
    pub fn dist(&self) -> f32 {
        self.dist
    }

    /// `target`: this frame's free distance; `obstructed`: geometry limits it (the dead zone
    /// applies only then). `dt` 0 (paused): no easing out.
    pub fn update(&mut self, target: f32, obstructed: bool, dt: f32) -> f32 {
        if self.dist < 0.0 || target <= self.dist {
            self.dist = target;
        } else {
            let gap = target - self.dist;
            if !obstructed || gap >= ARM_DEADZONE {
                self.dist += gap * (1.0 - (-ARM_EXTEND_RATE * dt.max(0.0)).exp());
            }
        }
        self.dist
    }
}

pub struct OrbitCamera {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// Degrees per raw mouse count
    pub sensitivity: f32,
    pub fov_deg: f32,
    /// Window aspect (width / height) for the near-plane clearance; the main loop sets it
    pub aspect: f32,
    pivot: Vec3,
    /// The pivot height's reference to the continuous ground
    ground: GroundRef,
    /// Take the next update's pivot as it is (after new / reset)
    snap: bool,
    radius: f32,
    arm: SpringArm,
    pub pos: Vec3,
    pub forward: Vec3,
    /// true when the last update had to pull the camera in front of geometry
    pub obstructed: bool,
    /// true when the camera was lifted above the floor (look-up case)
    pub floor_lifted: bool,
    /// First person: the bank (deg, + = right side down; 0 in the orbit view)
    pub roll_deg: f32,
    /// First person: the filtered yaw rate (deg / s) the bank follows
    yaw_rate: f32,
}

impl OrbitCamera {
    pub fn new(ball: Vec3) -> Self {
        let pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        let mut c = OrbitCamera {
            yaw_deg: 0.0,
            pitch_deg: PITCH_DEFAULT_DEG,
            sensitivity: 0.15,
            fov_deg: DEFAULT_FOV,
            aspect: DEFAULT_ASPECT,
            pivot,
            ground: GroundRef::new(),
            snap: true,
            radius: ORBIT_RADIUS,
            arm: SpringArm::new(),
            pos: pivot,
            forward: Vec3::new(0.0, 0.0, 1.0),
            obstructed: false,
            floor_lifted: false,
            roll_deg: 0.0,
            yaw_rate: 0.0,
        };
        c.pos = pivot + c.orbit_dir() * ORBIT_RADIUS;
        c.forward = (pivot - c.pos).normalize();
        c
    }

    /// Unit vector from the pivot toward the camera.
    fn orbit_dir(&self) -> Vec3 {
        let (sp, cp) = self.pitch_deg.to_radians().sin_cos();
        let (sy, cy) = self.yaw_deg.to_radians().sin_cos();
        Vec3::new(-cp * sy, sp, -cp * cy)
    }

    /// Horizontal forward of the orbit (for camera-relative movement).
    pub fn flat_forward(&self) -> Vec3 {
        let (sy, cy) = self.yaw_deg.to_radians().sin_cos();
        Vec3::new(sy, 0.0, cy)
    }

    /// Floating-origin shift: move everything by `delta` (the smoothing state carries on).
    pub fn warp(&mut self, delta: Vec3) {
        self.pivot = self.pivot + delta;
        self.pos = self.pos + delta;
    }

    /// Snap to the ball (start, world switch, respawn, development warps): the pivot height
    /// and the spring arm take their targets as they are on the next update.
    pub fn reset(&mut self, ball: Vec3) {
        self.pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        self.ground = GroundRef::new();
        self.snap = true;
        self.arm.reset();
    }

    /// The ball would be clipped by the near plane: the renderer hides it instead.
    pub fn ball_visible(&self, ball: Vec3) -> bool {
        (self.pos - ball).length() >= BALL_RADIUS + NEAR_CLIP + 0.10
    }

    /// Free distance from `from` along `dir` (up to `max`) for the camera looking at
    /// `look_at`, and the surface normal at the camera if geometry limits it. Two parts
    /// (continuous surface, metric):
    ///  - the path: a thin sphere cast (PATH_RADIUS, less where `from` itself has less
    ///    clearance) - the camera never ends up behind a wall;
    ///  - the camera: back from the end of that path, the furthest point with CAMERA_RADIUS
    ///    of clearance and every near-plane corner (`view`: FOV, aspect) more than a voxel's
    ///    protrusion from the surface (where there is none: CAMERA_RADIUS_MIN with the corners,
    ///    without them, then the path radius).
    ///
    /// A single CAMERA_RADIUS-wide cast stopped next to the pivot whenever the ball rolled
    /// close to a wall or riser the arm runs along, collapsing the camera onto the ball.
    fn free_distance(field: &Field, from: Vec3, dir: Vec3, max: f32, look_at: Vec3, view: (f32, f32)) -> (f32, Option<Vec3>) {
        let path_radius = PATH_RADIUS.min(field.metric_sdf(from) * START_CLEARANCE_SHARE);
        let path_hit = field.sphere_cast_surface(from, dir, max, path_radius);
        let end = path_hit.unwrap_or(max);
        // clearance missing at camera position c (<= 0: clear) for a sphere of `radius` and
        // the near-plane corners at FOV `fov` (0: none)
        let deficit = |c: Vec3, radius: f32, fov: f32| {
            let mut d = radius - field.metric_sdf(c);
            if fov > 0.0 && d <= 0.0 {
                let to = look_at - c;
                let forward = if to.length() > 1e-4 { to.normalize() } else { -dir };
                for p in near_plane_corners(c, forward, (fov, view.1)) {
                    d = d.max(CORNER_CLEARANCE - field.metric_sdf(p));
                }
            }
            d
        };
        // where the wide near plane of a high speed fits nowhere: at least its centre (the
        // DEFAULT_FOV part; the speed effects blur the outer screen)
        let core = view.0.min(DEFAULT_FOV);
        let tiers = [
            (CAMERA_RADIUS, view.0),
            (CAMERA_RADIUS_MIN, view.0),
            (CAMERA_RADIUS_MIN, core),
            (CAMERA_RADIUS_MIN, 0.0),
            (path_radius, 0.0),
        ];
        let t = tiers
            .iter()
            .find_map(|&(r, fov)| last_clear(from, dir, end, |c| deficit(c, r, fov)))
            .unwrap_or(0.0);
        if path_hit.is_none() && t >= max {
            (max, None)
        } else {
            (t.max(MIN_DISTANCE_FROM_PIVOT), Some(field.surface_normal(from + dir * t)))
        }
    }

    /// One frame: `ball` render position, `speed` (FOV / pull-back), `grounded`: the ball is in
    /// contact with the ground (the pivot's ground reference), `dt` the simulation step (0
    /// while paused: no smoothing moves).
    pub fn update(&mut self, input: &FrameInput, ball: Vec3, speed: f32, grounded: bool, field: &Field, dt: f32) {
        // Pure free orbit: only the mouse rotates the camera (no auto-centring)
        if input.look_active {
            // Look Orbit X gain +1, Look Orbit Y gain -1 (mouse up -> camera lower, view tilts up)
            self.yaw_deg += input.mouse_dx as f32 * self.sensitivity;
            self.pitch_deg += input.mouse_dy as f32 * self.sensitivity;
            self.yaw_deg = (self.yaw_deg + 180.0).rem_euclid(360.0) - 180.0;
        }
        self.pitch_deg = self.pitch_deg.clamp(PITCH_MIN_DEG, PITCH_MAX_DEG);

        // Pivot follows the ball: X / Z locked, the height referenced to the continuous ground
        // (not the voxel stairs) and through the bounce filter
        let pivot_target = ball + Vec3::new(0.0, PIVOT_HEIGHT - self.ground.offset(field, ball, grounded, dt), 0.0);
        if self.snap {
            self.pivot = pivot_target;
        } else {
            let gap = pivot_target.y - self.pivot.y;
            let tau = PIVOT_Y_TAU / (1.0 + (gap / PIVOT_Y_GAP) * (gap / PIVOT_Y_GAP));
            self.pivot = Vec3::new(pivot_target.x, self.pivot.y + gap * exp_blend(dt, tau), pivot_target.z);
        }
        self.snap = false;
        let pivot = self.pivot;

        // Speed: dynamic FOV + slight pull-back of the orbit (both log curves)
        let target_fov = fov_for_speed(speed);
        self.fov_deg += (target_fov - self.fov_deg) * (dt * FOV_SMOOTH_SPEED).min(1.0);
        let target_radius = ORBIT_RADIUS + extra_radius_for_speed(speed);
        self.radius += (target_radius - self.radius) * exp_blend(dt, RADIUS_SMOOTH_S);

        // Ideal orbit position, then collision
        let dir = self.orbit_dir();
        let view = (self.fov_deg, self.aspect);
        let (allowed, hit_normal) = Self::free_distance(field, pivot, dir, self.radius, pivot, view);
        let mut target_pos = pivot + dir * allowed;
        self.obstructed = hit_normal.is_some();
        self.floor_lifted = false;

        let hit_floor = hit_normal.is_some_and(|n| n.y > 0.5);
        if self.obstructed && (hit_floor || (target_pos - ball).length() < MIN_CAMERA_DIST) && dir.y < 0.25 {
            // Floor clearance: lift above the floor and slide outward horizontally,
            // so the camera looks up at the ball from outside instead of collapsing into it
            // (the floor point below the stopped sphere: its centre minus the radius along n)
            let floor_y = match hit_normal {
                Some(n) if hit_floor => target_pos.y - CAMERA_RADIUS * n.y,
                _ => target_pos.y,
            };
            let cam_y = (floor_y + FLOOR_MARGIN).max(target_pos.y);
            let flat = Vec3::new(dir.x, 0.0, dir.z);
            let h = if flat.length() > 1e-3 { flat.normalize() } else { -self.flat_forward() };
            let dy = cam_y - ball.y;
            let needed = (MIN_CAMERA_DIST * MIN_CAMERA_DIST - dy * dy).max(0.0).sqrt();
            let natural = (self.radius * self.pitch_deg.to_radians().cos()).max(needed);
            let slide_from = Vec3::new(pivot.x, cam_y, pivot.z);
            if field.sdf(slide_from) > 0.0 {
                let (h_allowed, _) = Self::free_distance(field, slide_from, h, natural, pivot, view);
                let slid = slide_from + h * h_allowed;
                // (only a slid position with the narrow-place clearance: where the slide found
                // none, its start can hug the floor)
                if field.metric_sdf(slid) >= CAMERA_RADIUS_MIN - 0.002 && (slid - ball).length() > (target_pos - ball).length() {
                    target_pos = slid;
                    self.floor_lifted = true;
                }
            }
        }

        // Spring arm: snap in, ease back out
        let to = target_pos - pivot;
        let target_dist = to.length().max(MIN_DISTANCE_FROM_PIVOT);
        let dir_now = if to.length() > 1e-4 { to.normalize() } else { dir };
        let dist = self.arm.update(target_dist, self.obstructed, dt);
        self.pos = pivot + dir_now * dist;

        // Aim: at the pivot normally. When lifted for a look-up, tilt the view up toward the
        // requested pitch while keeping the ball inside the lower part of the frame.
        let look = pivot - self.pos;
        let aim = if look.length() > 1e-4 { look.normalize() } else { -dir };
        self.forward = if self.floor_lifted {
            let aim_elev = aim.y.clamp(-1.0, 1.0).asin();
            let wanted_elev = (-self.pitch_deg).to_radians();
            let max_elev = aim_elev + (self.fov_deg * 0.5).to_radians() * 0.7;
            let elev = wanted_elev.min(max_elev).max(aim_elev);
            let flat_aim = Vec3::new(aim.x, 0.0, aim.z).normalize();
            let (se, ce) = elev.sin_cos();
            (flat_aim * ce + Vec3::UP * se).normalize()
        } else {
            aim
        };
    }

    /// Switching between the orbit and the first-person view: no bank either way; back in the
    /// orbit, the pivot and the arm snap to the ball (the view direction carries over)
    pub fn set_fpv(&mut self, on: bool, ball: Vec3) {
        self.roll_deg = 0.0;
        self.yaw_rate = 0.0;
        if !on {
            self.reset(ball);
        }
    }

    /// One first-person frame: the eye at the ball (`fpv_eye`), the view along yaw / pitch
    /// (the ball's spin never reaches it), the FOV by `speed`, the bank by the turn while
    /// `flying` (level otherwise, eased back to 0). `dt` 0 (paused): the mouse still looks
    /// round, nothing eases.
    pub fn update_fpv(&mut self, input: &FrameInput, ball: Vec3, speed: f32, flying: bool, field: &Field, dt: f32) {
        let yaw_before = self.yaw_deg;
        if input.look_active {
            self.yaw_deg += input.mouse_dx as f32 * self.sensitivity;
            self.pitch_deg += input.mouse_dy as f32 * self.sensitivity;
            self.yaw_deg = (self.yaw_deg + 180.0).rem_euclid(360.0) - 180.0;
        }
        self.pitch_deg = self.pitch_deg.clamp(-FPV_PITCH_LIMIT_DEG, FPV_PITCH_LIMIT_DEG);
        if dt > 0.0 {
            let turned = (self.yaw_deg - yaw_before + 180.0).rem_euclid(360.0) - 180.0;
            self.yaw_rate += (turned / dt - self.yaw_rate) * exp_blend(dt, YAW_RATE_SMOOTH_S);
            let target = if flying { bank_for_turn(speed, self.yaw_rate) } else { 0.0 };
            self.roll_deg += (target - self.roll_deg) * exp_blend(dt, BANK_SMOOTH_S);
            self.fov_deg += (fpv_fov_for_speed(speed) - self.fov_deg) * (dt * FOV_SMOOTH_SPEED).min(1.0);
        }
        self.pos = fpv_eye(field, ball);
        self.forward = -self.orbit_dir();
        // (the orbit's pivot follows, for the switch back)
        self.pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        self.obstructed = false;
        self.floor_lifted = false;
    }

    /// The view's up vector: world up, turned about the view direction by the bank
    pub fn up(&self) -> Vec3 {
        let r = Vec3::UP.cross(self.forward);
        if self.roll_deg.abs() < 1e-4 || r.length() < 1e-4 {
            return Vec3::UP;
        }
        let right = r.normalize();
        let up = self.forward.cross(right);
        let (s, c) = self.roll_deg.to_radians().sin_cos();
        up * c + right * s
    }

    pub fn view(&self) -> Mat4 {
        Mat4::look_to_lh(self.pos, self.forward, self.up())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::{find_safe_spawn, TerrainType};

    fn input_none() -> FrameInput {
        FrameInput {
            keys: [false; 256],
            pressed: [false; 256],
            released: [false; 256],
            mouse_dx: 0,
            mouse_dy: 0,
            look_active: false,
        }
    }

    fn input_mouse(dx: i32, dy: i32) -> FrameInput {
        FrameInput { mouse_dx: dx, mouse_dy: dy, look_active: true, ..input_none() }
    }

    fn ball_on_floor(terrain: TerrainType) -> (Field, Vec3) {
        let field = Field { terrain, iterations: 4, voxel_size: 0.25 };
        let spawn = find_safe_spawn(Vec3::new(0.0, 10.0, 0.0), -50.0, 50.0, 4, terrain);
        let (t, _) = field.raycast_voxel(spawn, Vec3::new(0.0, -1.0, 0.0), 10.0).unwrap();
        (field, spawn - Vec3::new(0.0, t - BALL_RADIUS, 0.0))
    }

    /// At 60 m/s the pivot stays on the ball and the camera can look sideways / backwards.
    #[test]
    fn free_look_at_high_speed() {
        let field = Field { terrain: TerrainType::MengerCathedral, iterations: 4, voxel_size: 0.25 };
        let dt = 1.0 / 60.0;
        let mut ball = Vec3::new(0.0, 60.0, 0.0); // open air above the Menger roofs
        let mut cam = OrbitCamera::new(ball);
        for target_yaw in [90.0f32, 180.0] {
            // turn the mouse until the requested yaw (0.15 deg/count)
            let counts = ((target_yaw - cam.yaw_deg) / cam.sensitivity).round() as i32;
            cam.update(&input_mouse(counts, 0), ball, 60.0, false, &field, dt);
            for _ in 0..90 {
                ball = ball + Vec3::new(0.0, 0.0, 60.0 * dt); // flying along +Z
                cam.update(&input_none(), ball, 60.0, false, &field, dt);
            }
            let pivot_err = (cam.pivot - (ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0))).length();
            assert!(pivot_err < 0.05, "pivot lags {pivot_err} m at yaw {target_yaw}");
            let (sy, cy) = target_yaw.to_radians().sin_cos();
            let flat = Vec3::new(cam.forward.x, 0.0, cam.forward.z).normalize();
            assert!(flat.dot(Vec3::new(sy, 0.0, cy)) > 0.99, "looking {flat:?}, wanted yaw {target_yaw}");
            let dist = (cam.pos - ball).length();
            assert!(dist > ORBIT_RADIUS && dist < ORBIT_RADIUS + extra_radius_for_speed(60.0) + 0.5, "dist {dist}");
        }
    }

    /// Ball resting on the floor, maximum look-up: the camera stays outside the ball
    /// (>= radius + near clip) and outside solid voxels, in every world.
    #[test]
    fn look_up_on_floor_keeps_camera_out_of_ball() {
        let mut lifted = 0;
        for terrain in [TerrainType::MengerCathedral, TerrainType::SandstoneCanyon, TerrainType::GyroidCavern] {
            let (field, ball) = ball_on_floor(terrain);
            for yaw in [0.0f32, 90.0, 180.0, 270.0] {
                let mut cam = OrbitCamera::new(ball);
                cam.yaw_deg = yaw;
                cam.pitch_deg = -90.0; // clamped to the limit
                for _ in 0..60 {
                    cam.update(&input_none(), ball, 0.0, true, &field, 1.0 / 60.0);
                }
                assert_eq!(cam.pitch_deg, PITCH_MIN_DEG);
                let dist = (cam.pos - ball).length();
                assert!(dist >= BALL_RADIUS + NEAR_CLIP, "{terrain:?} yaw {yaw}: camera {dist} m from ball");
                assert!(field.sdf(cam.pos) > 0.0, "{terrain:?} yaw {yaw}: camera inside geometry");
                assert!(!field.is_voxel_solid(field.cell_of(cam.pos)), "{terrain:?} yaw {yaw}: in a solid voxel");
                assert!(cam.ball_visible(ball), "{terrain:?} yaw {yaw}: ball would be hidden");
                lifted += cam.floor_lifted as u32;
            }
        }
        assert!(lifted > 0, "floor clearance never engaged");
    }

    #[test]
    fn speed_curves_keep_growing() {
        assert_eq!(fov_for_speed(10.0), 60.0);
        assert!((fov_for_speed(100.0) - 98.0).abs() < 0.01);
        assert!((fov_for_speed(1000.0) - 122.0).abs() < 0.01);
        let (f300, f500, f800) = (fov_for_speed(300.0), fov_for_speed(500.0), fov_for_speed(800.0));
        assert!(f300 > 98.0 + 3.0 && f500 > f300 + 2.0 && f800 > f500 + 2.0, "{f300} {f500} {f800}");
        assert!((extra_radius_for_speed(1000.0) - SPEED_EXTRA_RADIUS).abs() < 1e-3);
        assert!(extra_radius_for_speed(500.0) > extra_radius_for_speed(200.0));
    }

    // ---- r23: continuous-SDF collision, spring arm, ground-referenced pivot ----

    /// The r22 collision (kept as the baseline): a voxel ray (0.25 m grid hit distance), then
    /// pull-ins of at least 0.125 m while the raw field (0.26 x height in World 2) < 0.22
    fn legacy_free_distance(field: &Field, from: Vec3, dir: Vec3, max: f32) -> f32 {
        const R: f32 = 0.22;
        let mut dist = max;
        if let Some((hit, _)) = field.raycast_voxel(from, dir, max + R) {
            dist = (hit - R).clamp(MIN_DISTANCE_FROM_PIVOT, max);
        }
        for _ in 0..6 {
            let d = field.sdf(from + dir * dist);
            if d >= R {
                break;
            }
            dist = (dist - (R - d).max(field.voxel_size * 0.5)).max(MIN_DISTANCE_FROM_PIVOT);
        }
        dist
    }

    fn xorshift(seed: u32) -> impl FnMut() -> f32 {
        let mut s = seed;
        move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 8) as f32 / 16_777_216.0
        }
    }

    /// Height of the continuous surface below (x, 60, z)
    fn surface_y(field: &Field, x: f32, z: f32) -> Option<f32> {
        let mut y = 60.0f32;
        while y > -120.0 {
            if field.sdf(Vec3::new(x, y, z)) <= 0.0 {
                let (mut lo, mut hi) = (y, y + 0.5);
                for _ in 0..12 {
                    let m = 0.5 * (lo + hi);
                    if field.sdf(Vec3::new(x, m, z)) <= 0.0 { lo = m } else { hi = m }
                }
                return Some(hi);
            }
            y -= 0.5;
        }
        None
    }

    /// Slopes of 18-32 deg that hold for 8 m downhill: (ball resting there, downhill direction)
    fn slope_spots(field: &Field, count: usize) -> Vec<(Vec3, Vec3)> {
        let mut rnd = xorshift(0x9E37_79B9);
        let mut out = Vec::new();
        for _ in 0..20_000 {
            if out.len() == count {
                break;
            }
            let (x, z) = (rnd() * 256.0, rnd() * 256.0);
            let h = |dx: f32, dz: f32| surface_y(field, x + dx, z + dz);
            let (Some(c), Some(px), Some(nx), Some(pz), Some(nz)) = (h(0.0, 0.0), h(1.0, 0.0), h(-1.0, 0.0), h(0.0, 1.0), h(0.0, -1.0)) else {
                continue;
            };
            let g = Vec3::new((px - nx) * 0.5, 0.0, (pz - nz) * 0.5);
            if !(18.0..=32.0).contains(&g.length().atan().to_degrees()) || c < -100.0 {
                continue;
            }
            let down = g.normalize() * -1.0;
            let steady = (1..=8).all(|k| {
                let kf = k as f32;
                h(down.x * kf, down.z * kf).is_some_and(|y| (c - y) / kf > 0.2 && (c - y) / kf < 0.8)
            });
            if steady {
                out.push((Vec3::new(x, c + 1.35, z), down));
            }
        }
        out
    }

    /// Part 4 (1): on World 2 slopes, the pivot moved downhill in 0.05 m steps (0.85 m above
    /// the continuous slope), the arm behind it at the default pitch grazing the slope uphill.
    /// The target distance follows the slope smoothly: far smaller second differences and no
    /// zigzag, where the voxel ray + 0.125 m pull-ins stepped (the old camera's saw).
    #[test]
    fn slope_sweep_target_distance_is_smooth() {
        let field = Field { terrain: TerrainType::SandstoneCanyon, iterations: 4, voxel_size: 0.25 };
        let spots = slope_spots(&field, 8);
        assert_eq!(spots.len(), 8);
        let (mut new_s, mut old_s) = (Vec::new(), Vec::new());
        for &(start, down) in &spots {
            let (sp, cp) = PITCH_DEFAULT_DEG.to_radians().sin_cos();
            let dir = Vec3::new(-cp * down.x, sp, -cp * down.z);
            let (mut a, mut b) = (Vec::new(), Vec::new());
            for k in 0..160 {
                let (x, z) = (start.x + down.x * k as f32 * 0.05, start.z + down.z * k as f32 * 0.05);
                let Some(y) = surface_y(&field, x, z) else { continue };
                let pivot = Vec3::new(x, y, z) + field.surface_normal(Vec3::new(x, y + 0.3, z)) * 0.85;
                a.push(OrbitCamera::free_distance(&field, pivot, dir, ORBIT_RADIUS, pivot, (DEFAULT_FOV, DEFAULT_ASPECT)).0);
                b.push(legacy_free_distance(&field, pivot, dir, ORBIT_RADIUS));
            }
            new_s.push(a);
            old_s.push(b);
        }
        // (mean |first difference|, mean |second difference|, zigzags, first differences > 0.1 m)
        let stats = |series: &[Vec<f32>]| {
            let (mut d1, mut d2, mut zig, mut big, mut n1, mut n2) = (0.0f32, 0.0f32, 0u32, 0u32, 0u32, 0u32);
            for s in series {
                for k in 1..s.len() {
                    let b = s[k] - s[k - 1];
                    d1 += b.abs();
                    n1 += 1;
                    big += (b.abs() > 0.1) as u32;
                    if k >= 2 {
                        let a = s[k - 1] - s[k - 2];
                        d2 += (b - a).abs();
                        n2 += 1;
                        zig += (a.abs() > 0.005 && b.abs() > 0.005 && a.signum() != b.signum()) as u32;
                    }
                }
            }
            (d1 / n1 as f32, d2 / n2 as f32, zig, big)
        };
        let (n1, n2, nz, nb) = stats(&new_s);
        let (o1, o2, oz, ob) = stats(&old_s);
        eprintln!(
            "0.05 m sweep: |d| mean new {:.1} / old {:.1} mm, |d2| mean new {:.1} / old {:.1} mm, zigzags new {nz} / old {oz}, steps > 0.1 m new {nb} / old {ob}",
            n1 * 1000.0, o1 * 1000.0, n2 * 1000.0, o2 * 1000.0
        );
        assert!(oz >= 20, "baseline did not saw ({oz} zigzags): the sweep misses the slopes");
        assert!(nz * 10 <= oz, "zigzags: new {nz}, old {oz}");
        assert!(n2 < o2 * 0.4, "second differences: new {n2}, old {o2}");
        assert!(n1 < o1 && nb < ob, "first differences: new {n1} ({nb} > 0.1 m), old {o1} ({ob})");
    }

    /// Ball spots on the ground all over a world (any floor: tops, halls, caves, under arches)
    fn ground_spots(field: &Field, count: usize, seed: u32) -> Vec<Vec3> {
        let mut rnd = xorshift(seed);
        let mut out = Vec::new();
        let mut cs = Vec::new();
        while out.len() < count {
            let (x, z) = (rnd() * 256.0, rnd() * 256.0);
            let mut y = 40.0 - rnd() * 140.0;
            if field.sdf(Vec3::new(x, y, z)) <= 0.0 {
                continue;
            }
            while y > -125.0 && field.sdf(Vec3::new(x, y, z)) > 0.0 {
                y -= 0.25;
            }
            let ball = Vec3::new(x, y + 0.8, z);
            field.sphere_contacts(ball, BALL_RADIUS * 0.9, &mut cs);
            if y > -125.0 && field.sdf(ball) > 0.0 && cs.is_empty() {
                out.push(ball);
            }
        }
        out
    }

    /// Near-plane sample points (corners, edge midpoints, centre) at a 16:9 aspect
    fn near_plane_points(pos: Vec3, forward: Vec3, fov_deg: f32) -> Vec<Vec3> {
        let right = Vec3::UP.cross(forward).normalize();
        let up = forward.cross(right);
        let hh = NEAR_CLIP * (fov_deg * 0.5).to_radians().tan();
        let hw = hh * 16.0 / 9.0;
        let c = pos + forward * NEAR_CLIP;
        let mut v = Vec::new();
        for sy in [-1.0f32, 0.0, 1.0] {
            for sx in [-1.0f32, 0.0, 1.0] {
                v.push(c + right * (sx * hw) + up * (sy * hh));
            }
        }
        v
    }

    /// Part 4 (2): cameras aimed every way from balls all over each world - on floors, in
    /// halls / caves / under arches, and pushed against the nearest wall. The camera keeps
    /// CAMERA_RADIUS_MIN (near clip + 5 cm) of metric clearance wherever the pivot itself has
    /// that, is never in a solid voxel, and no point of its near plane is either.
    #[test]
    fn camera_stays_clear_of_voxels_and_surfaces() {
        for (terrain, seed) in [(TerrainType::MengerCathedral, 11u32), (TerrainType::SandstoneCanyon, 22), (TerrainType::GyroidCavern, 33)] {
            let field = Field { terrain, iterations: 4, voxel_size: 0.25 };
            let mut balls = ground_spots(&field, 30, seed);
            // the same balls rolled up against the nearest wall (clearance ~0.55 m)
            for i in 0..balls.len() {
                let b = balls[i];
                let n = field.surface_normal(b);
                let flat = Vec3::new(-n.x, 0.0, -n.z);
                if flat.length() < 0.2 {
                    continue;
                }
                let step = flat.normalize() * 0.1;
                let mut p = b;
                for _ in 0..60 {
                    if field.metric_sdf(p + step) < 0.55 {
                        balls.push(p);
                        break;
                    }
                    p = p + step;
                }
            }
            let (mut checked, mut obstructed) = (0u32, 0u32);
            for &ball in &balls {
                for yaw in (0..8).map(|k| k as f32 * 45.0) {
                    for pitch in [-40.0f32, -10.0, 17.5, 60.0] {
                        let mut cam = OrbitCamera::new(ball);
                        cam.yaw_deg = yaw;
                        cam.pitch_deg = pitch;
                        cam.update(&input_none(), ball, 0.0, true, &field, 1.0 / 60.0);
                        cam.update(&input_none(), ball, 0.0, true, &field, 1.0 / 60.0);
                        checked += 1;
                        obstructed += cam.obstructed as u32;
                        let at = format!("{terrain:?} ball {ball:?} yaw {yaw} pitch {pitch}");
                        if field.metric_sdf(cam.pivot) >= CAMERA_RADIUS_MIN {
                            let clear = field.metric_sdf(cam.pos);
                            assert!(clear >= CAMERA_RADIUS_MIN - 0.003, "{at}: clearance {clear}");
                        }
                        assert!(!field.is_voxel_solid(field.cell_of(cam.pos)), "{at}: camera in a voxel");
                        for p in near_plane_points(cam.pos, cam.forward, cam.fov_deg) {
                            assert!(!field.is_voxel_solid(field.cell_of(p)), "{at}: near plane at {p:?} in a voxel");
                        }
                    }
                }
            }
            eprintln!("{terrain:?}: {checked} cameras, {obstructed} obstructed, from {} balls", balls.len());
            assert!(obstructed * 5 > checked, "{terrain:?}: only {obstructed} of {checked} obstructed");
        }
    }

    /// The floating origin moves everything by whole periods of the fields (256 m): the
    /// collision gives the same distance there
    #[test]
    fn collision_is_the_same_across_world_periods() {
        for (terrain, seed) in [(TerrainType::MengerCathedral, 5u32), (TerrainType::SandstoneCanyon, 6), (TerrainType::GyroidCavern, 7)] {
            let field = Field { terrain, iterations: 4, voxel_size: 0.25 };
            let mut rnd = xorshift(seed);
            for ball in ground_spots(&field, 12, seed) {
                let a = rnd() * std::f32::consts::TAU;
                let dir = Vec3::new(a.cos() * 0.9, 0.3, a.sin() * 0.9).normalize();
                let pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
                let view = (DEFAULT_FOV, DEFAULT_ASPECT);
                let here = OrbitCamera::free_distance(&field, pivot, dir, ORBIT_RADIUS, pivot, view).0;
                for shift in [Vec3::new(256.0, 0.0, 0.0), Vec3::new(-512.0, 0.0, 256.0)] {
                    let there = OrbitCamera::free_distance(&field, pivot + shift, dir, ORBIT_RADIUS, pivot + shift, view).0;
                    assert!((here - there).abs() < 0.01, "{terrain:?} {pivot:?} + {shift:?}: {here} vs {there}");
                }
            }
        }
    }

    /// Part 4 (3): the spring arm snaps in, eases out (~80 % after 0.3 s), frame-rate
    /// independent, ignores tiny extensions only while obstructed, takes the target as it is
    /// after a reset, and does not ease out while paused (dt 0; it still snaps in)
    #[test]
    fn spring_arm_is_asymmetric_and_frame_rate_independent() {
        let mut arm = SpringArm::new();
        assert_eq!(arm.update(5.0, false, 1.0 / 60.0), 5.0, "first target taken as it is");
        assert_eq!(arm.update(2.0, true, 1.0 / 60.0), 2.0, "shrink: at once");
        let ease = |fps: f32, seconds: f32| {
            let mut a = SpringArm::new();
            a.update(2.0, true, 0.0);
            for _ in 0..(seconds * fps).round() as usize {
                a.update(5.0, false, 1.0 / fps);
            }
            a.dist()
        };
        let d03 = ease(60.0, 0.3);
        assert!(d03 > 2.0 + 3.0 * 0.78 && d03 < 2.0 + 3.0 * 0.86, "after 0.3 s: {d03}");
        assert!((ease(60.0, 0.3) - ease(120.0, 0.3)).abs() < 1e-4, "60 vs 120 FPS: {} / {}", ease(60.0, 0.3), ease(120.0, 0.3));
        assert!((ease(30.0, 0.5) - ease(144.0, 0.5)).abs() < 0.02, "30 vs 144 FPS");
        assert!((ease(60.0, 3.0) - 5.0).abs() < 1e-3, "converges to the free radius");
        // dead zone: only while obstructed
        let mut a = SpringArm::new();
        a.update(3.0, true, 0.0);
        assert_eq!(a.update(3.02, true, 1.0 / 60.0), 3.0, "obstructed: 2 cm ignored");
        assert!(a.update(3.02, false, 1.0 / 60.0) > 3.0, "free: no dead zone");
        // paused: no easing out, still snapping in
        let mut a = SpringArm::new();
        a.update(2.0, true, 0.0);
        assert_eq!(a.update(5.0, false, 0.0), 2.0, "dt 0: unchanged");
        assert_eq!(a.update(1.5, true, 0.0), 1.5, "dt 0: still snaps in");
        // reset: the next target as it is
        a.reset();
        assert_eq!(a.update(4.5, false, 1.0 / 60.0), 4.5);
    }

    /// Camera level: a reset takes the free distance at once; paused (dt 0) with nothing
    /// moving leaves the camera where it is
    #[test]
    fn camera_reset_is_immediate_and_pause_holds() {
        let (field, ball) = ball_on_floor(TerrainType::SandstoneCanyon);
        let mut cam = OrbitCamera::new(ball);
        cam.update(&input_none(), ball, 0.0, true, &field, 1.0 / 60.0);
        let free = OrbitCamera::free_distance(&field, cam.pivot, cam.orbit_dir(), cam.radius, cam.pivot, (cam.fov_deg, cam.aspect)).0;
        assert!((cam.arm.dist() - free).abs() < 1e-4, "first frame: arm {} free {free}", cam.arm.dist());
        // pull the arm in (a wall moved in front), then reset: back to the free distance at once
        cam.arm.update(0.5, true, 1.0 / 60.0);
        cam.reset(ball);
        cam.update(&input_none(), ball, 0.0, true, &field, 1.0 / 60.0);
        assert!((cam.arm.dist() - free).abs() < 1e-4, "after reset: arm {} free {free}", cam.arm.dist());
        let (pos, pivot) = (cam.pos, cam.pivot);
        for _ in 0..10 {
            cam.update(&input_none(), ball, 0.0, true, &field, 0.0);
        }
        assert!((cam.pos - pos).length() < 1e-5 && (cam.pivot - pivot).length() < 1e-5, "paused camera moved");
    }

    /// Part 3: a ball rolling down World 2 slopes on its own (the voxel staircase: along a
    /// tread, then a 0.25 m drop): the pivot height jitters (against its 0.3 s mean) far less
    /// than the ball's, which the old camera followed 1:1
    #[test]
    fn pivot_rides_the_continuous_slope() {
        use crate::physics::FixedClock;
        use crate::player::{ControlInput, Player};
        let field = Field { terrain: TerrainType::SandstoneCanyon, iterations: 4, voxel_size: 0.25 };
        let (mut ball_hp, mut pivot_hp) = (0.0f32, 0.0f32);
        let mut frames = 0u32;
        for (start, down) in slope_spots(&field, 4) {
            let mut player = Player::new(start);
            let mut cam = OrbitCamera::new(start);
            cam.yaw_deg = down.x.atan2(down.z).to_degrees();
            let mut clock = FixedClock::new();
            let mut cs = Vec::new();
            let dt = 1.0 / 60.0;
            let mut rows = Vec::new();
            for _ in 0..180 {
                player.set_input(ControlInput::default());
                for _ in 0..clock.advance(dt) {
                    player.fixed_step(down, &field, &mut cs);
                }
                let ball = player.render_pos(clock.alpha());
                cam.update(&input_none(), ball, player.speed(), player.effectively_grounded, &field, dt);
                rows.push((player.effectively_grounded, ball.y, cam.pivot.y));
            }
            const W: usize = 9;
            for i in 30 + W..rows.len() - W {
                let win = &rows[i - W..=i + W];
                if !win.iter().all(|r| r.0) {
                    continue;
                }
                let k = win.len() as f32;
                let (mb, mp) = (win.iter().map(|r| r.1).sum::<f32>() / k, win.iter().map(|r| r.2).sum::<f32>() / k);
                ball_hp += (rows[i].1 - mb).powi(2);
                pivot_hp += (rows[i].2 - mp).powi(2);
                frames += 1;
            }
        }
        let (b, p) = ((ball_hp / frames as f32).sqrt(), (pivot_hp / frames as f32).sqrt());
        eprintln!("height jitter vs 0.3 s mean over {frames} frames: ball {:.1} mm, pivot {:.1} mm", b * 1000.0, p * 1000.0);
        assert!(frames > 300 && b > 0.01, "the ball did not roll the stairs ({frames} frames, {b} m)");
        assert!(p < b * 0.6, "pivot {p} vs ball {b}");
    }

    // ---- exp/fpv-elytra: the first-person view ----

    /// FOV: 60 up to 25 m/s, wider with speed, never past FPV_FOV_MAX (104..108 at 220 m/s)
    #[test]
    fn fpv_fov_grows_with_speed_but_stays_capped() {
        assert_eq!(fpv_fov_for_speed(0.0), DEFAULT_FOV);
        assert_eq!(fpv_fov_for_speed(SPEED_THRESHOLD), DEFAULT_FOV);
        let (f60, f120, f220) = (fpv_fov_for_speed(60.0), fpv_fov_for_speed(120.0), fpv_fov_for_speed(220.0));
        eprintln!("FPV FOV: 60 m/s {f60:.1}, 120 m/s {f120:.1}, 220 m/s {f220:.1}");
        assert!(f60 > 70.0 && f120 > f60 + 10.0 && f220 > f120 + 5.0, "{f60} {f120} {f220}");
        assert!((104.0..=FPV_FOV_MAX).contains(&f220), "220 m/s: {f220}");
        assert!(fpv_fov_for_speed(1e6) <= FPV_FOV_MAX);
    }

    /// The bank: a right turn in flight leans the view right (clamped to BANK_MAX_DEG), eases
    /// back to level when the mouse stops, and never happens on the ground; the eye sits above
    /// the ball centre and the pitch stops at the limit
    #[test]
    fn fpv_bank_follows_the_turn_in_flight_only() {
        assert!((bank_for_turn(220.0, 90.0) - BANK_MAX_DEG).abs() < 0.05);
        assert!((bank_for_turn(220.0, -90.0) + BANK_MAX_DEG).abs() < 0.05);
        assert!(bank_for_turn(0.0, 90.0).abs() < 1e-4 && bank_for_turn(220.0, 0.0).abs() < 1e-4);
        for (speed, rate) in [(40.0, 5.0), (60.0, 10.0), (220.0, 10.0), (1e4, 1e4)] {
            let b = bank_for_turn(speed, rate);
            assert!(b > 0.0 && b <= BANK_MAX_DEG, "{speed} m/s {rate} deg/s: {b}");
        }
        // a quarter of the old sensitivity: a gentle turn (60 m/s, 10 deg/s) leans ~12 deg,
        // not the old clamp (28); the bank grows with the turn
        let gentle = bank_for_turn(60.0, 10.0);
        eprintln!("bank: 60 m/s 10 deg/s {gentle:.1}, 40 m/s 5 deg/s {:.1}", bank_for_turn(40.0, 5.0));
        assert!(gentle > 8.0 && gentle < 14.0 && bank_for_turn(60.0, 20.0) > gentle + 2.0);

        let field = Field { terrain: TerrainType::MengerCathedral, iterations: 4, voxel_size: 0.25 };
        let ball = Vec3::new(0.0, 60.0, 0.0); // open air above the Menger roofs
        let dt = 1.0 / 60.0;
        let mut cam = OrbitCamera::new(ball);
        cam.set_fpv(true, ball);
        // a single flick of the mouse (1.5 deg) at 60 m/s: a slight lean, back by itself
        let mut peak = 0.0f32;
        cam.update_fpv(&input_mouse(10, 0), ball, 60.0, true, &field, dt);
        for _ in 0..90 {
            peak = peak.max(cam.roll_deg);
            cam.update_fpv(&input_none(), ball, 60.0, true, &field, dt);
        }
        eprintln!("one 1.5 deg flick at 60 m/s: peak bank {peak:.2} deg, after 1.5 s {:.2}", cam.roll_deg);
        assert!(peak > 0.2 && peak < 4.0 && cam.roll_deg < 0.3 * peak, "flick {peak} -> {}", cam.roll_deg);
        // 2 s turning right at 90 deg/s (10 counts a frame), 220 m/s
        for _ in 0..120 {
            cam.update_fpv(&input_mouse(10, 0), ball, 220.0, true, &field, dt);
        }
        assert!((cam.roll_deg - BANK_MAX_DEG).abs() < 0.5, "bank {}", cam.roll_deg);
        let right = Vec3::UP.cross(cam.forward).normalize();
        let up = cam.up();
        assert!((up.dot(right) - cam.roll_deg.to_radians().sin()).abs() < 1e-3 && up.dot(right) > 0.29, "up {up:?} should lean right");
        assert!((up.length() - 1.0).abs() < 1e-4 && up.dot(cam.forward).abs() < 1e-4);
        // turning left banks the other way (2.5 s: a 36 deg swing)
        for _ in 0..150 {
            cam.update_fpv(&input_mouse(-10, 0), ball, 220.0, true, &field, dt);
        }
        assert!((cam.roll_deg + BANK_MAX_DEG).abs() < 0.5, "left bank {}", cam.roll_deg);
        // the mouse stops: level again
        for _ in 0..180 {
            cam.update_fpv(&input_none(), ball, 220.0, true, &field, dt);
        }
        assert!(cam.roll_deg.abs() < 0.5, "unbanked {}", cam.roll_deg);
        // turning on the ground: no bank
        for _ in 0..60 {
            cam.update_fpv(&input_mouse(10, 0), ball, 60.0, false, &field, dt);
        }
        let right = Vec3::UP.cross(cam.forward).normalize();
        assert!(cam.roll_deg.abs() < 0.05 && cam.up().dot(right).abs() < 1e-3, "ground roll {}", cam.roll_deg);
        // FOV eased to the 60 m/s value, the eye above the ball centre, the pitch limited
        assert!((cam.fov_deg - fpv_fov_for_speed(60.0)).abs() < 0.5, "fov {}", cam.fov_deg);
        assert!((cam.pos - (ball + Vec3::new(0.0, FPV_EYE_HEIGHT, 0.0))).length() < 1e-4, "eye {:?}", cam.pos);
        cam.update_fpv(&input_mouse(0, 100_000), ball, 0.0, false, &field, dt);
        assert_eq!(cam.pitch_deg, FPV_PITCH_LIMIT_DEG);
        assert!(cam.forward.y < -0.99, "looking down {:?}", cam.forward);
        // a mid-flight switch back to the orbit levels the view
        cam.roll_deg = 20.0;
        cam.set_fpv(false, ball);
        assert_eq!(cam.roll_deg, 0.0);
    }
}
