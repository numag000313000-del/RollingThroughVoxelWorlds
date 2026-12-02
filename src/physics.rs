//! Rigid sphere vs voxel-AABB solver (replaces Unity PhysX for the player ball).
//! Translational + angular velocity, Coulomb friction at the contact point, automatic
//! sub-stepping against tunnelling. Parameters mirror the Unity Rigidbody / PhysicMaterial.

use crate::math::{Quat, Vec3};
use crate::sdf::{Contact, Field};

pub const GRAVITY: f32 = -9.81; // DynamicsManager.asset
/// Fixed simulation step (Unity used 0.02; 1/120 gives steadier voxel contacts)
pub const FIXED_DT: f32 = 1.0 / 120.0;
/// Clamp for the real frame dt fed into the accumulator
pub const MAX_FRAME_DT: f32 = 0.05;
const MAX_SUBSTEPS: i32 = 16;
const SOLVER_ITERATIONS: usize = 8;
const PENETRATION_SLOP: f32 = 1e-4;
/// Below this approach speed no restitution is applied (PhysX bounceThreshold = 2)
const BOUNCE_THRESHOLD: f32 = 2.0;
/// Height above a step-face contact that must be free for the face to count as a step
const STEP_RELIEF_HEIGHT: f32 = 0.80;
/// Fraction of the normal impulse applied against a climbable step face
const STEP_RELIEF_NORMAL_FACTOR: f32 = 0.35;

pub struct SphereBody {
    pub pos: Vec3,
    pub vel: Vec3,
    pub rot: Quat,
    pub ang_vel: Vec3,
    pub radius: f32,
    pub mass: f32,
    /// Solid sphere: 2/5 m r^2
    pub inertia: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    pub max_angular_velocity: f32,
    /// Coulomb friction on floors / slopes (contact normal.y >= wall_normal_y).
    /// Unity's combined value was 0.3; raised so torque bites on voxel stairs (no spinning in place).
    pub friction_ground: f32,
    /// Coulomb friction on walls / steep faces: low, so scraping a wall does not brake the ball.
    pub friction_wall: f32,
    pub wall_normal_y: f32,
    pub bounciness: f32,

    /// Set by the controller while (effectively) grounded: a near-vertical voxel face whose
    /// column is free 0.8 m above the contact is a climbable step, not a wall, and only
    /// absorbs a fraction of the horizontal speed.
    pub step_relief: bool,
    /// Largest contact approach speed (m/s) since the last `take_impact` (landing / wall hit SFX).
    pub max_impact: f32,

    /// Contacts with normal.y >= `ground_normal_min_y` seen during the last step
    /// (Unity OnCollisionStay ground contact buffer).
    pub ground_contact: bool,
    pub ground_normal_sum: Vec3,
    pub ground_contact_count: u32,
    pub ground_normal_min_y: f32,
}

impl SphereBody {
    /// Unity: Rigidbody mass 65, damping 0.01 / 0.01, SphereCollider r 0.5,
    /// bounciness 0 (Unity friction was average(0.6, 0.0) = 0.3; now split floor / wall).
    pub fn player(pos: Vec3) -> Self {
        let radius = 0.5;
        let mass = 65.0;
        SphereBody {
            pos,
            vel: Vec3::ZERO,
            rot: Quat::IDENTITY,
            ang_vel: Vec3::ZERO,
            radius,
            mass,
            inertia: 0.4 * mass * radius * radius,
            linear_damping: 0.01,
            angular_damping: 0.01,
            max_angular_velocity: 50.0,
            friction_ground: 0.75,
            friction_wall: 0.15,
            wall_normal_y: 0.35,
            bounciness: 0.0,
            step_relief: false,
            max_impact: 0.0,
            ground_contact: false,
            ground_normal_sum: Vec3::ZERO,
            ground_contact_count: 0,
            ground_normal_min_y: 0.35,
        }
    }

    pub fn reset_motion(&mut self) {
        self.vel = Vec3::ZERO;
        self.ang_vel = Vec3::ZERO;
    }

    /// ForceMode.Impulse
    pub fn add_impulse(&mut self, j: Vec3) {
        self.vel = self.vel + j * (1.0 / self.mass);
    }

    /// ForceMode.Acceleration (linear) for one step
    pub fn add_acceleration(&mut self, a: Vec3, dt: f32) {
        self.vel = self.vel + a * dt;
    }

    /// AddTorque(..., ForceMode.Acceleration): angular acceleration, inertia ignored
    pub fn add_angular_acceleration(&mut self, alpha: Vec3, dt: f32) {
        self.ang_vel = self.ang_vel + alpha * dt;
    }

    /// Largest approach speed since the last call (then reset).
    pub fn take_impact(&mut self) -> f32 {
        std::mem::take(&mut self.max_impact)
    }

    /// Take and clear the ground-contact buffer gathered during the last step.
    pub fn take_ground_contacts(&mut self) -> Option<Vec3> {
        let r = if self.ground_contact && self.ground_contact_count > 0 {
            Some((self.ground_normal_sum * (1.0 / self.ground_contact_count as f32)).normalize())
        } else {
            None
        };
        self.ground_contact = false;
        self.ground_normal_sum = Vec3::ZERO;
        self.ground_contact_count = 0;
        r
    }

    /// One fixed step: gravity, damping, sub-stepped integration with contact resolution.
    pub fn step(&mut self, field: &Field, dt: f32, contacts: &mut Vec<Contact>) {
        self.vel.y += GRAVITY * dt;
        // PhysX-style damping
        self.vel = self.vel * (1.0 - dt * self.linear_damping).max(0.0);
        self.ang_vel = self.ang_vel * (1.0 - dt * self.angular_damping).max(0.0);
        self.clamp_angular();

        // Sub-step so one sub-step never moves more than 0.4 r
        let travel = self.vel.length() * dt;
        let n = ((travel / (self.radius * 0.4)).ceil() as i32).clamp(1, MAX_SUBSTEPS);
        let h = dt / n as f32;
        for _ in 0..n {
            self.pos = self.pos + self.vel * h;
            self.resolve_contacts(field, contacts);
            self.integrate_rotation(h);
        }
    }

    fn clamp_angular(&mut self) {
        let w = self.ang_vel.length();
        if w > self.max_angular_velocity {
            self.ang_vel = self.ang_vel * (self.max_angular_velocity / w);
        }
    }

    fn integrate_rotation(&mut self, h: f32) {
        // dq/dt = 0.5 * (w, 0) * q
        let w = Quat { x: self.ang_vel.x, y: self.ang_vel.y, z: self.ang_vel.z, w: 0.0 };
        let dq = w * self.rot;
        self.rot = Quat {
            x: self.rot.x + 0.5 * h * dq.x,
            y: self.rot.y + 0.5 * h * dq.y,
            z: self.rot.z + 0.5 * h * dq.z,
            w: self.rot.w + 0.5 * h * dq.w,
        }
        .normalize();
    }

    fn resolve_contacts(&mut self, field: &Field, contacts: &mut Vec<Contact>) {
        let inv_m = 1.0 / self.mass;
        let k_t = inv_m + self.radius * self.radius / self.inertia; // = 7 / (2 m) for a solid sphere
        for _ in 0..SOLVER_ITERATIONS {
            field.sphere_contacts(self.pos, self.radius, contacts);
            let Some(c) = contacts.iter().copied().max_by(|a, b| a.depth.total_cmp(&b.depth)) else {
                break;
            };
            for g in contacts.iter() {
                if g.normal.y >= self.ground_normal_min_y {
                    self.ground_contact = true;
                    self.ground_normal_sum = self.ground_normal_sum + g.normal;
                    self.ground_contact_count += 1;
                }
            }
            let n = c.normal;

            // 1. Position projection (deepest contact first)
            if c.depth > PENETRATION_SLOP {
                self.pos = self.pos + n * (c.depth - PENETRATION_SLOP);
            }

            // 2. Contact-point velocity
            let r_arm = n * -self.radius;
            let vc = self.vel + self.ang_vel.cross(r_arm);
            let vn = vc.dot(n);
            if vn >= 0.0 {
                continue; // separating: position fix only
            }

            self.max_impact = self.max_impact.max(-vn);

            // Climbable voxel step (near-vertical face whose column is free 0.8 m above the
            // ball's foot, i.e. the step is at most 0.8 m high):
            // absorb only 35 % of the approach speed and give a small upward kick
            let is_wall = n.y < self.wall_normal_y;
            let climbable_step = self.step_relief && n.y.abs() < 0.2 && {
                let foot_y = self.pos.y - self.radius;
                let above = Vec3::new(c.point.x, foot_y + STEP_RELIEF_HEIGHT, c.point.z) - n * (field.voxel_size * 0.5);
                !field.is_voxel_solid(field.cell_of(above))
            };

            // 3. Normal impulse (no restitution for slow impacts)
            let e = if -vn > BOUNCE_THRESHOLD { self.bounciness } else { 0.0 };
            let mut jn = -(1.0 + e) * vn / inv_m;
            if climbable_step {
                jn *= STEP_RELIEF_NORMAL_FACTOR;
                let kick = (-vn * 0.6).min(4.0);
                if self.vel.y < kick {
                    self.vel.y = kick;
                }
            }
            self.vel = self.vel + n * (jn * inv_m);

            // 4. Coulomb friction at the contact point (couples translation and spin)
            let vt = vc - n * vn;
            let vt_len = vt.length();
            if vt_len > 1e-6 {
                let mut jt = vt * (-1.0 / k_t);
                let mu = if is_wall { self.friction_wall } else { self.friction_ground };
                let max_jt = mu * jn;
                let jt_len = jt.length();
                if jt_len > max_jt {
                    jt = jt * (max_jt / jt_len);
                }
                self.vel = self.vel + jt * inv_m;
                self.ang_vel = self.ang_vel + r_arm.cross(jt) * (1.0 / self.inertia);
                self.clamp_angular();
            }
        }
    }
}

/// Fixed-step accumulator with render interpolation.
pub struct FixedClock {
    accumulator: f32,
}

impl FixedClock {
    pub fn new() -> Self {
        FixedClock { accumulator: 0.0 }
    }

    /// Returns the number of fixed steps to run this frame.
    pub fn advance(&mut self, frame_dt: f32) -> u32 {
        self.accumulator += frame_dt.min(MAX_FRAME_DT);
        let mut n = 0;
        while self.accumulator >= FIXED_DT {
            self.accumulator -= FIXED_DT;
            n += 1;
        }
        n
    }

    /// Interpolation factor between the previous and current fixed state.
    pub fn alpha(&self) -> f32 {
        (self.accumulator / FIXED_DT).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::{find_safe_spawn, TerrainType};

    fn menger() -> (Field, Vec3) {
        let f = Field { terrain: TerrainType::MengerCathedral, iterations: 4, voxel_size: 0.25 };
        let spawn = find_safe_spawn(Vec3::new(0.0, 4.0, 0.0), -20.0, 20.0, 4, f.terrain);
        (f, spawn)
    }

    fn floor_y(f: &Field, above: Vec3) -> f32 {
        let (t, _) = f.raycast_voxel(above, Vec3::new(0.0, -1.0, 0.0), 20.0).unwrap();
        above.y - t
    }

    #[test]
    fn falls_and_settles_on_floor() {
        let (f, spawn) = menger();
        let fy = floor_y(&f, spawn);
        let mut b = SphereBody::player(spawn + Vec3::new(0.0, 3.0, 0.0));
        let mut cs = Vec::new();
        let mut max_up_speed_after_land = 0.0f32;
        let mut landed = false;
        for _ in 0..(4.0 / FIXED_DT) as i32 {
            b.step(&f, FIXED_DT, &mut cs);
            if b.take_ground_contacts().is_some() {
                landed = true;
            }
            if landed {
                max_up_speed_after_land = max_up_speed_after_land.max(b.vel.y);
            }
        }
        assert!(landed);
        let rest = b.pos.y - fy;
        assert!((rest - 0.5).abs() < 0.01, "rest height {rest}");
        assert!(b.vel.length() < 0.05, "still moving {:?}", b.vel);
        assert!(max_up_speed_after_land < 0.5, "bounced {max_up_speed_after_land}");
    }

    #[test]
    fn torque_rolls_forward_via_friction() {
        let (f, spawn) = menger();
        let fy = floor_y(&f, spawn);
        let mut b = SphereBody::player(Vec3::new(spawn.x, fy + 0.5, spawn.z));
        b.max_angular_velocity = 1250.0;
        let mut cs = Vec::new();
        // settle
        for _ in 0..60 {
            b.step(&f, FIXED_DT, &mut cs);
        }
        let dir = Vec3::new(1.0, 0.0, 0.0);
        let start = b.pos;
        // Unity: AddTorque(cross(up, dir) * 200, Acceleration) only (no assist force here)
        for _ in 0..30 {
            b.add_angular_acceleration(Vec3::UP.cross(dir) * 200.0, FIXED_DT);
            b.step(&f, FIXED_DT, &mut cs);
        }
        let moved = b.pos - start;
        assert!(moved.dot(dir) > 0.05, "did not move forward: {moved:?}");
        assert!(b.vel.dot(dir) > 0.5, "vel {:?}", b.vel);
        // friction-limited: linear accel <= mu g (+ tolerance)
        assert!(b.vel.dot(dir) <= b.friction_ground * 9.81 * 0.25 + 0.2, "too fast {:?}", b.vel);
        // spin direction consistent with rolling forward (top of ball moves along dir)
        let top_vel = b.ang_vel.cross(Vec3::new(0.0, b.radius, 0.0));
        assert!(top_vel.dot(dir) > 0.0);

        // Short torque burst, then friction must drive the ball to pure rolling (v = w x r).
        // Slip decays at mu*g*(1 + m r^2 / I) = 3.5 mu g (~26 m/s^2 with mu 0.75): 5 m/s slip is gone in ~0.2 s.
        let mut b = SphereBody::player(Vec3::new(spawn.x, fy + 0.5, spawn.z));
        b.max_angular_velocity = 1250.0;
        for _ in 0..60 {
            b.step(&f, FIXED_DT, &mut cs);
        }
        for _ in 0..6 {
            b.add_angular_acceleration(Vec3::UP.cross(dir) * 200.0, FIXED_DT);
            b.step(&f, FIXED_DT, &mut cs);
        }
        let slip0 = (b.vel + b.ang_vel.cross(Vec3::new(0.0, -b.radius, 0.0))).length();
        for _ in 0..36 {
            b.step(&f, FIXED_DT, &mut cs);
        }
        assert!(slip0 > 1.0, "expected initial slip, got {slip0}");
        // pure rolling: v = (2/7) * initial surface speed, direction +dir
        assert!(b.vel.dot(dir) > 0.5, "not rolling forward {:?}", b.vel);
        let contact_vel = b.vel + b.ang_vel.cross(Vec3::new(0.0, -b.radius, 0.0));
        assert!(contact_vel.length() < 0.05, "still slipping {contact_vel:?}");
    }

    #[test]
    fn fast_ball_does_not_tunnel_through_walls() {
        let (f, spawn) = menger();
        let fy = floor_y(&f, spawn);
        let start = Vec3::new(spawn.x, fy + 0.5, spawn.z);
        let mut cs = Vec::new();
        for (i, dir) in [
            Vec3::new(1.0, 0.0, 0.0),
            Vec3::new(-1.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 1.0),
            Vec3::new(0.0, 0.0, -1.0),
            Vec3::new(0.0, -1.0, 0.0),
        ]
        .iter()
        .enumerate()
        {
            for speed in [80.0f32, 120.0] {
                // First solid voxel along the path (ray from the ball centre)
                let Some((wall_t, _)) = f.raycast_voxel(start, *dir, 200.0) else { continue };
                let mut b = SphereBody::player(start);
                b.vel = *dir * speed;
                let mut min_sdf = f32::MAX;
                for _ in 0..120 {
                    b.step(&f, FIXED_DT, &mut cs);
                    min_sdf = min_sdf.min(f.sdf(b.pos));
                    // never inside a solid voxel
                    assert!(!f.is_voxel_solid(f.cell_of(b.pos)), "case {i} @ {speed}: centre in solid voxel");
                }
                let travelled = (b.pos - start).dot(*dir);
                assert!(
                    travelled <= wall_t - b.radius + 0.3,
                    "case {i} @ {speed}: passed the wall (travelled {travelled}, wall at {wall_t})"
                );
            }
        }
    }
}
