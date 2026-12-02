//! Orbit follow camera around the ball.
//! Based on Cinemachine OrbitalFollow (Sphere, radius 5) + PlayerController dynamic FOV +
//! `FractalCameraCollision`, adjusted after play-testing:
//! - the orbit pivot follows the ball instantly (no 1 s Cinemachine lag), so the player can
//!   look sideways / backwards at any speed; speed is conveyed by FOV and a slight pull-back
//! - wall avoidance snaps in immediately and recovers smoothly
//! - near the floor the camera is lifted and slid outward instead of collapsing into the ball

use crate::input::FrameInput;
use crate::math::{Mat4, Vec3};
use crate::sdf::Field;

const ORBIT_RADIUS: f32 = 5.0;
/// Extra orbit distance at high speed: log curve 25 -> 1000 m/s gives 5.0 m -> 7.5 m
const SPEED_EXTRA_RADIUS: f32 = 2.5;
const SPEED_EXTRA_FROM: f32 = 25.0;
const SPEED_EXTRA_TO: f32 = 1000.0;
const SPEED_EXTRA_SCALE: f32 = 60.0;
const RADIUS_SMOOTH_S: f32 = 0.4;
/// Look-up limit (negative pitch = camera below the pivot, looking up)
const PITCH_MIN_DEG: f32 = -50.0;
const PITCH_MAX_DEG: f32 = 75.0;
const PITCH_DEFAULT_DEG: f32 = 17.5;
/// Pivot = ball centre + this height
const PIVOT_HEIGHT: f32 = 0.35;
/// Pivot smoothing time constant. 0 = locked to the (already render-interpolated) ball;
/// even 0.02 s would trail 1.2 m behind at 60 m/s.
const PIVOT_SMOOTH_S: f32 = 0.0;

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

/// Extra orbit distance for a speed (log curve, 0 .. SPEED_EXTRA_RADIUS).
fn extra_radius_for_speed(speed: f32) -> f32 {
    let s = (speed - SPEED_EXTRA_FROM).max(0.0);
    let t = (1.0 + s / SPEED_EXTRA_SCALE).ln()
        / (1.0 + (SPEED_EXTRA_TO - SPEED_EXTRA_FROM) / SPEED_EXTRA_SCALE).ln();
    SPEED_EXTRA_RADIUS * t.min(1.0)
}

// Collision
const CAMERA_RADIUS: f32 = 0.22;
const MIN_DISTANCE_FROM_PIVOT: f32 = 0.05;
const RECOVER_SMOOTH_TIME: f32 = 0.15;
pub const BALL_RADIUS: f32 = 0.5;
/// Main.unity Lens NearClipPlane
pub const NEAR_CLIP: f32 = 0.3;
/// Keep the camera at least this far from the ball centre (ball + near clip + margin)
pub const MIN_CAMERA_DIST: f32 = BALL_RADIUS + NEAR_CLIP + 0.35;
/// Camera height above a floor it has been lifted onto
const FLOOR_MARGIN: f32 = 0.35;

/// Unity `Mathf.SmoothDamp` (maxSpeed = infinity).
pub fn smooth_damp(current: f32, target: f32, velocity: &mut f32, smooth_time: f32, dt: f32) -> f32 {
    let st = smooth_time.max(0.0001);
    let omega = 2.0 / st;
    let x = omega * dt;
    let exp = 1.0 / (1.0 + x + 0.48 * x * x + 0.235 * x * x * x);
    let change = current - target;
    let temp = (*velocity + omega * change) * dt;
    *velocity = (*velocity - omega * temp) * exp;
    let mut out = target + (change + temp) * exp;
    if (target - current > 0.0) == (out > target) {
        out = target;
        *velocity = if dt > 0.0 { (out - target) / dt } else { 0.0 };
    }
    out
}

fn exp_blend(dt: f32, time_constant: f32) -> f32 {
    if time_constant <= 0.0 {
        1.0
    } else {
        1.0 - (-dt / time_constant).exp()
    }
}

pub struct OrbitCamera {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    /// Degrees per raw mouse count
    pub sensitivity: f32,
    pub fov_deg: f32,
    pivot: Vec3,
    radius: f32,
    current_dist: f32,
    dist_velocity: f32,
    pub pos: Vec3,
    pub forward: Vec3,
    /// true when the last update had to pull the camera in front of geometry
    pub obstructed: bool,
    /// true when the camera was lifted above the floor (look-up case)
    pub floor_lifted: bool,
}

impl OrbitCamera {
    pub fn new(ball: Vec3) -> Self {
        let pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        let mut c = OrbitCamera {
            yaw_deg: 0.0,
            pitch_deg: PITCH_DEFAULT_DEG,
            sensitivity: 0.15,
            fov_deg: DEFAULT_FOV,
            pivot,
            radius: ORBIT_RADIUS,
            current_dist: -1.0,
            dist_velocity: 0.0,
            pos: pivot,
            forward: Vec3::new(0.0, 0.0, 1.0),
            obstructed: false,
            floor_lifted: false,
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

    /// Teleport / floating-origin shift: move everything by `delta`.
    pub fn warp(&mut self, delta: Vec3) {
        self.pivot = self.pivot + delta;
        self.pos = self.pos + delta;
    }

    /// Snap to the ball (world switch / respawn).
    pub fn reset(&mut self, ball: Vec3) {
        self.pivot = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        self.current_dist = -1.0;
        self.dist_velocity = 0.0;
    }

    /// The ball would be clipped by the near plane: the renderer hides it instead.
    pub fn ball_visible(&self, ball: Vec3) -> bool {
        (self.pos - ball).length() >= BALL_RADIUS + NEAR_CLIP + 0.10
    }

    /// FractalCameraCollision: free distance from `from` along `dir` (up to `max`),
    /// returning (distance, hit normal if the voxel ray hit something).
    fn free_distance(field: &Field, from: Vec3, dir: Vec3, max: f32) -> (f32, Option<Vec3>) {
        let mut dist = max;
        let mut normal = None;
        if let Some((hit, n)) = field.raycast_voxel(from, dir, max + CAMERA_RADIUS) {
            dist = (hit - CAMERA_RADIUS).clamp(MIN_DISTANCE_FROM_PIVOT, max);
            normal = Some(n);
        }
        let mut test = from + dir * dist;
        for _ in 0..6 {
            let d = field.sdf(test);
            if d >= CAMERA_RADIUS {
                break;
            }
            let pull = (CAMERA_RADIUS - d).max(field.voxel_size * 0.5);
            dist = (dist - pull).max(MIN_DISTANCE_FROM_PIVOT);
            test = from + dir * dist;
            normal.get_or_insert(Vec3::UP);
        }
        (dist, normal)
    }

    pub fn update(&mut self, input: &FrameInput, ball: Vec3, speed: f32, field: &Field, dt: f32) {
        // Pure free orbit: only the mouse rotates the camera (no auto-centring)
        if input.look_active {
            // Look Orbit X gain +1, Look Orbit Y gain -1 (mouse up -> camera lower, view tilts up)
            self.yaw_deg += input.mouse_dx as f32 * self.sensitivity;
            self.pitch_deg += input.mouse_dy as f32 * self.sensitivity;
            self.yaw_deg = (self.yaw_deg + 180.0).rem_euclid(360.0) - 180.0;
        }
        self.pitch_deg = self.pitch_deg.clamp(PITCH_MIN_DEG, PITCH_MAX_DEG);

        // Pivot follows the ball (practically instantly)
        let pivot_target = ball + Vec3::new(0.0, PIVOT_HEIGHT, 0.0);
        self.pivot = self.pivot + (pivot_target - self.pivot) * exp_blend(dt, PIVOT_SMOOTH_S);
        let pivot = self.pivot;

        // Speed: dynamic FOV + slight pull-back of the orbit (both log curves)
        let target_fov = fov_for_speed(speed);
        self.fov_deg += (target_fov - self.fov_deg) * (dt * FOV_SMOOTH_SPEED).min(1.0);
        let target_radius = ORBIT_RADIUS + extra_radius_for_speed(speed);
        self.radius += (target_radius - self.radius) * exp_blend(dt, RADIUS_SMOOTH_S);

        // Ideal orbit position, then collision
        let dir = self.orbit_dir();
        let (allowed, hit_normal) = Self::free_distance(field, pivot, dir, self.radius);
        let mut target_pos = pivot + dir * allowed;
        self.obstructed = hit_normal.is_some();
        self.floor_lifted = false;

        let hit_floor = hit_normal.is_some_and(|n| n.y > 0.5);
        if self.obstructed && (hit_floor || (target_pos - ball).length() < MIN_CAMERA_DIST) && dir.y < 0.25 {
            // Floor clearance: lift above the floor and slide outward horizontally,
            // so the camera looks up at the ball from outside instead of collapsing into it
            let floor_y = if hit_floor { target_pos.y - CAMERA_RADIUS * dir.y.abs() } else { target_pos.y };
            let cam_y = (floor_y + FLOOR_MARGIN).max(target_pos.y);
            let flat = Vec3::new(dir.x, 0.0, dir.z);
            let h = if flat.length() > 1e-3 { flat.normalize() } else { -self.flat_forward() };
            let dy = cam_y - ball.y;
            let needed = (MIN_CAMERA_DIST * MIN_CAMERA_DIST - dy * dy).max(0.0).sqrt();
            let natural = (self.radius * self.pitch_deg.to_radians().cos()).max(needed);
            let slide_from = Vec3::new(pivot.x, cam_y, pivot.z);
            if field.sdf(slide_from) > 0.0 {
                let (h_allowed, _) = Self::free_distance(field, slide_from, h, natural);
                let slid = slide_from + h * h_allowed;
                if (slid - ball).length() > (target_pos - ball).length() {
                    target_pos = slid;
                    self.floor_lifted = true;
                }
            }
        }

        // Asymmetric smoothing of the distance: snap in, ease back out
        let to = target_pos - pivot;
        let target_dist = to.length().max(MIN_DISTANCE_FROM_PIVOT);
        let dir_now = if to.length() > 1e-4 { to.normalize() } else { dir };
        if self.current_dist < 0.0 || dt <= 0.0 || target_dist < self.current_dist {
            self.current_dist = target_dist;
            self.dist_velocity = 0.0;
        } else {
            self.current_dist =
                smooth_damp(self.current_dist, target_dist, &mut self.dist_velocity, RECOVER_SMOOTH_TIME, dt);
        }
        self.pos = pivot + dir_now * self.current_dist;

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

    pub fn view(&self) -> Mat4 {
        Mat4::look_to_lh(self.pos, self.forward, Vec3::UP)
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
            cam.update(&input_mouse(counts, 0), ball, 60.0, &field, dt);
            for _ in 0..90 {
                ball = ball + Vec3::new(0.0, 0.0, 60.0 * dt); // flying along +Z
                cam.update(&input_none(), ball, 60.0, &field, dt);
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
                    cam.update(&input_none(), ball, 0.0, &field, 1.0 / 60.0);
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

    #[test]
    fn smooth_damp_converges() {
        let (mut x, mut v) = (0.0f32, 0.0f32);
        for _ in 0..120 {
            x = smooth_damp(x, 5.0, &mut v, 0.12, 1.0 / 60.0);
        }
        assert!((x - 5.0).abs() < 1e-3);
    }
}
