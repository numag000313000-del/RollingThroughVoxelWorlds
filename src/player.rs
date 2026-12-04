//! Port of Unity `PlayerController` (FixedUpdate logic), driving `physics::SphereBody`.
//! Constants are the values serialized in Main.unity (they override the script defaults).

use crate::flight::{Flight, FlightInput};
use crate::math::{Quat, Vec3};
use crate::physics::{SphereBody, FIXED_DT};
use crate::sdf::{Contact, Field};

// 通常移動
const MOVE_SPEED: f32 = 200.0; // AddTorque(cross(up, dir) * moveSpeed, Acceleration)
const GROUND_ASSIST_FORCE: f32 = 18.0;
const AIR_CONTROL_ACCELERATION: f32 = 12.0;
// 段差踏破アシスト
const ENABLE_STEP_UP: bool = true;
// (Unity: 0.55 / 0.44 / 15; strengthened for the voxel slopes of World 2 / 3)
const MAX_STEP_HEIGHT: f32 = 0.80;
const STEP_PROBE_DISTANCE: f32 = 0.58;
const STEP_CLIMB_SPEED: f32 = 24.0;
const STEP_FORWARD_BOOST: f32 = 6.0;
// 斜面アシスト: drive along the macro slope, cancel part of gravity when going uphill.
// Slopes steeper than ~63 deg (normal.y < 0.45) get no help, so cliffs stay unclimbable.
const SLOPE_ASSIST_MIN_NORMAL_Y: f32 = 0.45;
const SLOPE_GRAVITY_COMPENSATION: f32 = 0.7;
const SLOPE_ASSIST_MAX_ACCEL: f32 = 18.0;
/// SDF gradient footprint for the macro slope normal (several voxels wide)
const SLOPE_NORMAL_EPS: f32 = 0.75;
// チャージ・ブレーキ
const CHARGE_RATE: f32 = 150.0;
pub const MAX_STORED_POWER: f32 = 200.0;
const BOOST_FORCE_MULTIPLIER: f32 = 25.0;
const MIN_GROUND_BOOST_UP_Y: f32 = 0.15;
// Right-click brake (applied directly to the velocity; the Unity original lost it, see below).
// Ground: velocity along the ground and the spin (otherwise friction spins the ball back up).
const BRAKE_GROUND_DAMPING: f32 = 4.0; // 1/s
// Air: horizontal and rising velocity; falling is only damped lightly
const BRAKE_AIR_DAMPING: f32 = 2.6; // 1/s
const BRAKE_AIR_FALL_FACTOR: f32 = 0.3;
// Coasting: rolling resistance once the move button is released (grounded, no brake)
const COAST_DELAY_S: f32 = 0.15;
/// Resistance ramps 0 -> 1 over this long after the delay (0.15 s -> 0.75 s)
const COAST_RAMP_S: f32 = 0.6;
const COAST_DAMPING: f32 = 1.4; // 1/s
const COAST_DECEL: f32 = 1.8; // m/s^2, stops the slow endless roll
/// Above this (dash slides) the resistance is scaled by COAST_FAST_FACTOR
const COAST_FAST_SPEED: f32 = 25.0;
const COAST_FAST_FACTOR: f32 = 0.4;
/// Below this the ball is parked (velocity along the ground and spin zeroed) on flat ground
const COAST_STOP_SPEED: f32 = 0.08;
/// Full resistance and parking only where the macro slope is flatter than ~10 deg ...
const COAST_STOP_MIN_NORMAL_Y: f32 = 0.985;
/// ... fading to none at ~20 deg: the voxel steps already eat most of gravity's pull, so
/// coasting resistance on top would park the ball on slopes it should roll down
const COAST_SLOPE_FADE_NORMAL_Y: f32 = 0.94;
// エネルギー
// First person on the ground with LMB and RMB up (looking round): the ball holds still,
// slopes included - gravity's pull along the ground cancelled, the motion along it damped
// hard and parked (spin too) once slow. LMB lets go at once; the third person never holds.
const FPV_HOLD_RAMP_S: f32 = 0.12; // eased in after the release
const FPV_HOLD_DAMPING: f32 = 3.5; // 1/s
const FPV_HOLD_DECEL: f32 = 4.0; // m/s^2
const FPV_HOLD_STOP_SPEED: f32 = 0.6; // m/s

pub const MAX_ENERGY: f32 = 200.0;
const IDLE_ENERGY_GAIN_RATE: f32 = 25.0;
const GROUND_ENERGY_GAIN_RATE: f32 = 35.0;
const BRAKE_ENERGY_GAIN_RATE: f32 = 120.0;
const MIN_BRAKE_REGEN_SPEED: f32 = 1.5;
// 動的最高速度
const BASE_MAX_SPEED: f32 = 25.0;
pub const ABSOLUTE_MAX_SPEED: f32 = 500.0;
const MAX_SPEED_GROWTH_RATE: f32 = 4.0;
const MAX_SPEED_DECAY_RATE: f32 = 12.0;
const GROWTH_SPEED_RATIO: f32 = 0.75;
const SPEED_DECELERATION: f32 = 20.0;
const BOOST_GRACE_DURATION: f32 = 1.0;
// ジャンプ
const JUMP_POWER: f32 = 500.0;
// 接地判定
const MIN_GROUND_NORMAL_Y: f32 = 0.35;
const GROUND_CHECK_MARGIN: f32 = 0.08;
const COYOTE_TIME: f32 = 0.15;
// Note: Unity's PlayerController reset the Rigidbody damping in the `else` of its
// energy-depleted check (line ~341), so the brake damping never reached the physics.
// This port applies the brake explicitly instead (see `apply_brake`); the Rigidbody keeps
// its default damping (0.01 / 0.01, physics.rs).

/// First-person flight: a ground contact this floor-like (~53 deg) is a landing. (A face-on
/// wall hit at 200+ m/s also touches the voxel edges beside the face: averaged, a ground
/// normal of y ~0.46, which is no landing.)
const LANDING_MIN_NORMAL_Y: f32 = 0.6;

/// Below this the ball is considered out of the world and respawned.
const FALL_OUT_Y: f32 = -200.0;

/// One-shot gameplay events for audio, accumulated over fixed steps until taken.
#[derive(Default, Clone, Copy, Debug)]
pub struct PlayerEvents {
    pub jumped: bool,
    /// Dash released this frame: charge ratio 0..1
    pub dash: Option<f32>,
    /// Largest contact approach speed (m/s)
    pub impact: f32,
    /// LMB pressed in flight (the tap's sound; the boost's own plays on `flight.boosting`)
    pub flight_tap: bool,
}

/// Per-frame input sampled by the main loop (Update); edges are latched until a fixed step.
#[derive(Default, Clone, Copy)]
pub struct ControlInput {
    pub move_held: bool,
    /// LMB pressed this frame (first-person flight: the boost's tap)
    pub move_pressed: bool,
    pub charge_held: bool,
    pub release_boost: bool,
    pub jump: bool,
}

pub struct Player {
    pub body: SphereBody,
    pub prev_pos: Vec3,
    pub prev_rot: Quat,

    pub stored_power: f32,
    pub energy: f32,
    pub current_max_speed: f32,
    boost_grace_timer: f32,
    coyote_timer: f32,
    /// Time since the move button was released (coasting resistance)
    no_input_time: f32,

    move_held: bool,
    charge_held: bool,
    release_boost_requested: bool,
    jump_requested: bool,

    pub is_grounded: bool,
    pub effectively_grounded: bool,
    pub ground_normal: Vec3,
    pub status: &'static str,
    events: PlayerEvents,
    /// Teleported (respawn) since the last take_teleported: the water contact snaps to the new
    /// place instead of firing a splash
    teleported: bool,
    /// First-person view (unlocked by all the Shards; F): Space in the air spreads the wings
    pub fpv: bool,
    /// The elytra flight (src/flight.rs)
    pub flight: Flight,
    move_pressed: bool,
}

impl Player {
    pub fn new(spawn: Vec3) -> Self {
        let mut body = SphereBody::player(spawn);
        // Start(): maxAngularVelocity = max(50, absoluteMaxSpeed / r * 1.25)
        body.max_angular_velocity = (ABSOLUTE_MAX_SPEED / body.radius * 1.25).max(50.0);
        Player {
            body,
            prev_pos: spawn,
            prev_rot: Quat::IDENTITY,
            stored_power: 0.0,
            energy: MAX_ENERGY,
            current_max_speed: BASE_MAX_SPEED,
            boost_grace_timer: 0.0,
            coyote_timer: 0.0,
            no_input_time: 0.0,
            move_held: false,
            charge_held: false,
            release_boost_requested: false,
            jump_requested: false,
            is_grounded: false,
            effectively_grounded: false,
            ground_normal: Vec3::UP,
            status: "READY",
            events: PlayerEvents::default(),
            teleported: true,
            fpv: false,
            flight: Flight::new(),
            move_pressed: false,
        }
    }

    /// First person on / off (F, once unlocked): leaving it folds the wings - the ball falls
    /// on as a plain ball in the air
    pub fn set_fpv(&mut self, on: bool) {
        self.fpv = on;
        if !on {
            self.flight.end();
        }
    }

    /// The top speed the HUD shows: the flight's while the wings are out
    pub fn shown_max_speed(&self) -> f32 {
        if self.flight.active { self.flight.max_speed } else { self.current_max_speed }
    }

    /// Respawn: teleport and reset velocity, spin, charge and energy.
    pub fn respawn(&mut self, pos: Vec3) {
        self.body.pos = pos;
        self.body.reset_motion();
        self.prev_pos = pos;
        self.prev_rot = self.body.rot;
        self.stored_power = 0.0;
        self.energy = MAX_ENERGY;
        self.current_max_speed = BASE_MAX_SPEED;
        self.boost_grace_timer = 0.0;
        self.coyote_timer = 0.0;
        self.no_input_time = 0.0;
        self.release_boost_requested = false;
        self.jump_requested = false;
        self.move_pressed = false;
        self.flight.end();
        self.body.take_ground_contacts();
        self.teleported = true;
    }

    /// Whether the ball was teleported since the last call
    pub fn take_teleported(&mut self) -> bool {
        std::mem::take(&mut self.teleported)
    }

    /// Floating-origin shift: move position only, keep velocity / spin / rotation.
    pub fn shift(&mut self, delta: Vec3) {
        self.body.pos = self.body.pos + delta;
        self.prev_pos = self.prev_pos + delta;
    }

    /// Update(): sample input (edges latch until consumed by a fixed step).
    pub fn set_input(&mut self, input: ControlInput) {
        self.move_held = input.move_held;
        self.charge_held = input.charge_held;
        if input.move_pressed {
            self.move_pressed = true;
        }
        if input.release_boost {
            self.release_boost_requested = true;
        }
        if input.jump {
            self.jump_requested = true;
        }
    }

    /// LightShardManager.CollectShard -> PlayerController.RefillEnergy
    pub fn refill_energy(&mut self) {
        self.energy = MAX_ENERGY;
    }

    /// Events since the last call (audio triggers).
    pub fn take_events(&mut self) -> PlayerEvents {
        std::mem::take(&mut self.events)
    }

    pub fn speed(&self) -> f32 {
        self.body.vel.length()
    }

    pub fn charge_ratio(&self) -> f32 {
        self.stored_power / MAX_STORED_POWER
    }

    /// Render-interpolated position / rotation (Rigidbody interpolation).
    pub fn render_pos(&self, alpha: f32) -> Vec3 {
        self.prev_pos + (self.body.pos - self.prev_pos) * alpha
    }

    pub fn render_rot(&self, alpha: f32) -> Quat {
        let (a, mut b) = (self.prev_rot, self.body.rot);
        if a.x * b.x + a.y * b.y + a.z * b.z + a.w * b.w < 0.0 {
            b = Quat { x: -b.x, y: -b.y, z: -b.z, w: -b.w };
        }
        Quat {
            x: a.x + (b.x - a.x) * alpha,
            y: a.y + (b.y - a.y) * alpha,
            z: a.z + (b.z - a.z) * alpha,
            w: a.w + (b.w - a.w) * alpha,
        }
        .normalize()
    }

    /// One FixedUpdate + physics step. `cam_forward` = camera forward (world).
    /// Returns true if the ball fell out of the world (caller respawns).
    pub fn fixed_step(&mut self, cam_forward: Vec3, field: &Field, contacts: &mut Vec<Contact>) -> bool {
        let dt = FIXED_DT;
        self.prev_pos = self.body.pos;
        self.prev_rot = self.body.rot;

        self.update_ground_state(field);

        // First-person flight: a landing on the ground (not a wall or a ceiling) folds the
        // wings and resets the flight's top speed; while they are out the flight replaces the
        // rolling controls (LMB boost, RMB air brake; no Energy regen, no charge)
        let landed = self.is_grounded && self.ground_normal.y >= LANDING_MIN_NORMAL_Y;
        if self.flight.active && (landed || !self.fpv) {
            self.flight.end();
        }
        if self.flight.active {
            let input = FlightInput {
                boost_pressed: std::mem::take(&mut self.move_pressed),
                boost_held: self.move_held,
                brake_held: self.charge_held,
            };
            self.jump_requested = false;
            self.release_boost_requested = false;
            self.body.vel = self.flight.step(self.body.vel, cam_forward, input, &mut self.energy, dt);
            self.events.flight_tap |= self.flight.tapped;
            self.status = if self.flight.boosting {
                "BOOST (-ENERGY)"
            } else if self.charge_held {
                "AIR BRAKE"
            } else if self.flight.cruising {
                "CRUISE (NO ENERGY)"
            } else if self.move_held && self.energy <= 0.0 {
                "NO ENERGY (LAND TO REGEN)"
            } else {
                "GLIDE"
            };
            self.body.step_relief = false;
            self.body.step(field, dt, contacts);
            self.events.impact = self.events.impact.max(self.body.take_impact());
            return self.body.pos.y < FALL_OUT_Y;
        }
        self.move_pressed = false;

        if self.boost_grace_timer > 0.0 {
            self.boost_grace_timer -= dt;
        }

        let v = self.body.vel;
        let mut horizontal = Vec3::new(v.x, 0.0, v.z);
        let mut horiz_speed = horizontal.length();

        let flat = Vec3::new(cam_forward.x, 0.0, cam_forward.z);
        let move_dir = if flat.dot(flat) > 0.0001 { flat.normalize() } else { Vec3::ZERO };
        let has_dir = move_dir.dot(move_dir) > 0.0001;

        // 1. Movement: torque + ground assist (along the macro slope), or air control.
        //    effectively_grounded includes coyote time, so a brief hop off a step keeps the drive.
        if self.move_held && has_dir {
            if self.effectively_grounded {
                self.body.add_angular_acceleration(Vec3::UP.cross(move_dir) * MOVE_SPEED, dt);
                let slope_n = self.macro_slope_normal(field);
                if slope_n.y >= SLOPE_ASSIST_MIN_NORMAL_Y {
                    // move_dir projected onto the slope's tangent plane
                    let slope_dir = (move_dir - slope_n * move_dir.dot(slope_n)).normalize();
                    self.body.add_acceleration(slope_dir * GROUND_ASSIST_FORCE, dt);
                    if slope_dir.y > 0.05 {
                        // cancel 70 % of gravity's downhill component along the travel direction
                        let climb = (-crate::physics::GRAVITY * slope_dir.y * SLOPE_GRAVITY_COMPENSATION)
                            .min(SLOPE_ASSIST_MAX_ACCEL);
                        self.body.add_acceleration(slope_dir * climb, dt);
                    }
                } else {
                    // cliff: plain horizontal assist, no climbing help
                    self.body.add_acceleration(move_dir * GROUND_ASSIST_FORCE, dt);
                }
            } else {
                self.body.add_acceleration(move_dir * AIR_CONTROL_ACCELERATION, dt);
            }
        }

        // 2. Voxel step-up assist
        if ENABLE_STEP_UP && self.effectively_grounded && !self.charge_held {
            let probe = if self.move_held && has_dir {
                Some(move_dir)
            } else if horiz_speed > 1.5 {
                Some(horizontal * (1.0 / horiz_speed))
            } else {
                None
            };
            if let Some(dir) = probe {
                self.apply_voxel_step_up(dir, horiz_speed, field);
                let v = self.body.vel;
                horizontal = Vec3::new(v.x, 0.0, v.z);
                horiz_speed = horizontal.length();
            }
        }

        // 3. Dynamic max speed
        let rolling_fast = self.effectively_grounded
            && self.move_held
            && !self.charge_held
            && horiz_speed >= self.current_max_speed * GROWTH_SPEED_RATIO;
        if rolling_fast {
            self.current_max_speed = (self.current_max_speed + MAX_SPEED_GROWTH_RATE * dt).min(ABSOLUTE_MAX_SPEED);
        } else if self.effectively_grounded {
            let cap = horiz_speed.clamp(BASE_MAX_SPEED, ABSOLUTE_MAX_SPEED);
            if self.current_max_speed > cap {
                self.current_max_speed = move_towards(self.current_max_speed, cap, MAX_SPEED_DECAY_RATE * dt);
            }
        }

        // 4. Ground energy regen
        self.status = if self.effectively_grounded { "GROUND" } else { "AIR" };
        if self.effectively_grounded && self.energy < MAX_ENERGY {
            let ratio = (horiz_speed / BASE_MAX_SPEED).clamp(0.0, 1.0);
            let gain = IDLE_ENERGY_GAIN_RATE + GROUND_ENERGY_GAIN_RATE * ratio;
            self.energy = (self.energy + gain * dt).min(MAX_ENERGY);
            self.status = if ratio > 0.1 { "ROLL REGEN" } else { "IDLE REGEN" };
        }

        // 5. Charge / brake (the brake works whatever the charge or energy state)
        if self.charge_held {
            self.apply_brake(dt);
            if self.effectively_grounded {
                self.stored_power = (self.stored_power + CHARGE_RATE * dt).min(MAX_STORED_POWER);
                if horiz_speed > MIN_BRAKE_REGEN_SPEED {
                    self.energy = (self.energy + BRAKE_ENERGY_GAIN_RATE * dt).min(MAX_ENERGY);
                    self.status = "BRAKE CHARGE + REGEN";
                } else {
                    self.status = "BRAKE CHARGE";
                }
            } else if self.stored_power >= MAX_STORED_POWER {
                self.status = "CHARGE MAX";
            } else if self.energy > 0.0 {
                let needed = MAX_STORED_POWER - self.stored_power;
                let transfer = (CHARGE_RATE * dt).min(self.energy).min(needed);
                self.stored_power += transfer;
                self.energy -= transfer;
                self.status = "AIR CHARGE (-ENERGY)";
            } else {
                self.status = "NO ENERGY (LAND TO REGEN)";
            }
        }

        // 5b. Coasting: rolling resistance after the move button is released
        if self.move_held {
            self.no_input_time = 0.0;
        } else {
            self.no_input_time += dt;
            if self.is_grounded && !self.charge_held && self.boost_grace_timer <= 0.0 {
                if self.fpv {
                    self.apply_fpv_hold(dt);
                } else {
                    self.apply_coast(field, dt);
                }
            }
        }

        // 6. Boost release
        if self.release_boost_requested {
            self.release_boost_requested = false;
            if self.stored_power > 0.0 {
                let mut dir = cam_forward;
                if self.effectively_grounded {
                    dir.y = dir.y.max(MIN_GROUND_BOOST_UP_Y);
                }
                let dir = dir.normalize();
                if dir.y > 0.05 && self.body.vel.y < 0.0 {
                    self.body.vel.y = 0.0;
                }
                self.body.add_impulse(dir * (self.stored_power * BOOST_FORCE_MULTIPLIER));
                self.events.dash = Some(self.stored_power / MAX_STORED_POWER);
                self.stored_power = 0.0;
                self.boost_grace_timer = BOOST_GRACE_DURATION;
                self.coyote_timer = 0.0;
                self.effectively_grounded = false;
            }
        }

        // 7. Jump; first person in the air: spread the wings (a press made in the air - the
        //    jump's own press, made on the ground, never does)
        if self.jump_requested {
            self.jump_requested = false;
            if self.effectively_grounded {
                self.body.add_impulse(Vec3::UP * JUMP_POWER);
                self.events.jumped = true;
                self.coyote_timer = 0.0;
                self.effectively_grounded = false;
            } else if self.fpv {
                self.flight.deploy();
            }
        }

        // 8. Speed limiting (not while rolling downhill or during boost grace)
        let v = self.body.vel;
        let downhill = self.is_grounded && v.y < -0.1 && self.ground_normal.y < 0.99;
        if self.is_grounded && !downhill && self.boost_grace_timer <= 0.0 && horiz_speed > self.current_max_speed {
            let controlled = move_towards(horiz_speed, self.current_max_speed, SPEED_DECELERATION * dt);
            let h = horizontal.normalize() * controlled;
            self.body.vel = Vec3::new(h.x, v.y, h.z);
        }

        // Physics simulation step (voxel steps soften the hit while grounded / in coyote time)
        self.body.step_relief = self.effectively_grounded;
        self.body.step(field, dt, contacts);
        self.events.impact = self.events.impact.max(self.body.take_impact());

        self.body.pos.y < FALL_OUT_Y
    }

    /// Right-click brake. Ground: exponential damping of the velocity along the ground and
    /// of the spin. Air: horizontal and rising velocity, falling only lightly.
    fn apply_brake(&mut self, dt: f32) {
        let v = self.body.vel;
        if self.effectively_grounded {
            let k = (-BRAKE_GROUND_DAMPING * dt).exp();
            let n = self.ground_normal;
            let along_n = n * v.dot(n);
            self.body.vel = along_n + (v - along_n) * k;
            self.body.ang_vel = self.body.ang_vel * k;
        } else {
            let k = (-BRAKE_AIR_DAMPING * dt).exp();
            let k_fall = (-BRAKE_AIR_DAMPING * BRAKE_AIR_FALL_FACTOR * dt).exp();
            let vy = if v.y > 0.0 { v.y * k } else { v.y * k_fall };
            self.body.vel = Vec3::new(v.x * k, vy, v.z * k);
            self.body.ang_vel = self.body.ang_vel * k;
        }
    }

    /// Rolling resistance while coasting on the ground: ramps in after COAST_DELAY_S,
    /// exponential + constant deceleration (gentler above COAST_FAST_SPEED), velocity along
    /// the ground and spin scaled together; parks the ball when slow on flat ground.
    fn apply_coast(&mut self, field: &Field, dt: f32) {
        let ramp = smoothstep01((self.no_input_time - COAST_DELAY_S) / COAST_RAMP_S);
        if ramp <= 0.0 {
            return;
        }
        let slope_y = self.macro_slope_normal(field).y;
        let flatness =
            smoothstep01((slope_y - COAST_SLOPE_FADE_NORMAL_Y) / (COAST_STOP_MIN_NORMAL_Y - COAST_SLOPE_FADE_NORMAL_Y));
        let ramp = ramp * flatness;
        if ramp <= 0.0 {
            return;
        }
        let v = self.body.vel;
        let n = self.ground_normal;
        let along_n = n * v.dot(n);
        let tangent = v - along_n;
        let speed = tangent.length();
        if speed < COAST_STOP_SPEED {
            if ramp >= 1.0 && slope_y >= COAST_STOP_MIN_NORMAL_Y {
                self.body.vel = along_n;
                self.body.ang_vel = Vec3::ZERO;
            }
            return;
        }
        let fast = if speed > COAST_FAST_SPEED { COAST_FAST_FACTOR } else { 1.0 };
        let drop = (speed * COAST_DAMPING + COAST_DECEL) * fast * ramp * dt;
        let scale = (speed - drop).max(0.0) / speed;
        self.body.vel = along_n + tangent * scale;
        self.body.ang_vel = self.body.ang_vel * scale;
    }

    /// First person, on the ground, no LMB / RMB (after a dash's grace): stand still. The
    /// motion along the ground is damped and parked when slow, then gravity's pull along the
    /// ground normal is cancelled for the coming step (the contact carries the rest), so the
    /// ball rests on a slope as on a floor.
    fn apply_fpv_hold(&mut self, dt: f32) {
        let ramp = smoothstep01(self.no_input_time / FPV_HOLD_RAMP_S);
        if ramp <= 0.0 {
            return;
        }
        let n = self.ground_normal;
        let v = self.body.vel;
        let along_n = n * v.dot(n);
        let tangent = v - along_n;
        let speed = tangent.length();
        if speed < FPV_HOLD_STOP_SPEED && ramp >= 1.0 {
            self.body.vel = along_n;
            self.body.ang_vel = Vec3::ZERO;
        } else if speed > 0.0 {
            let drop = (speed * FPV_HOLD_DAMPING + FPV_HOLD_DECEL) * ramp * dt;
            let scale = (speed - drop).max(0.0) / speed;
            self.body.vel = along_n + tangent * scale;
            self.body.ang_vel = self.body.ang_vel * scale;
        }
        let g = Vec3::new(0.0, crate::physics::GRAVITY, 0.0);
        let pull = g - n * g.dot(n);
        self.body.add_acceleration(pull * -ramp, dt);
    }

    /// Macro slope normal under the ball: smooth SDF gradient in the natural worlds,
    /// the contact ground normal in the Menger world (its SDF is axis-aligned anyway).
    fn macro_slope_normal(&self, field: &Field) -> Vec3 {
        if field.terrain == crate::sdf::TerrainType::MengerCathedral {
            return self.ground_normal;
        }
        let below = self.body.pos - Vec3::new(0.0, self.body.radius, 0.0);
        let n = field.macro_normal(below, SLOPE_NORMAL_EPS);
        if n.y > 0.0 { n } else { self.ground_normal }
    }

    fn update_ground_state(&mut self, field: &Field) {
        if let Some(n) = self.body.take_ground_contacts() {
            self.is_grounded = true;
            self.ground_normal = n;
        } else {
            let r = self.body.radius;
            let cast_radius = r * 0.85;
            let cast_distance = (r - cast_radius) + GROUND_CHECK_MARGIN;
            match field.sphere_cast(self.body.pos, cast_radius, Vec3::new(0.0, -1.0, 0.0), cast_distance) {
                Some((_, n)) if n.y >= MIN_GROUND_NORMAL_Y => {
                    self.is_grounded = true;
                    self.ground_normal = n;
                }
                _ => {
                    self.is_grounded = false;
                    self.ground_normal = Vec3::UP;
                }
            }
        }
        if self.is_grounded {
            self.coyote_timer = COYOTE_TIME;
        } else if self.coyote_timer > 0.0 {
            self.coyote_timer -= FIXED_DT;
        }
        self.effectively_grounded = self.is_grounded || self.coyote_timer > 0.0;
    }

    fn apply_voxel_step_up(&mut self, probe_dir: Vec3, horiz_speed: f32, field: &Field) {
        let r = self.body.radius;
        let pos = self.body.pos;
        let foot_y = pos.y - r;
        let reach = r + STEP_PROBE_DISTANCE + (horiz_speed * FIXED_DT * 1.2).clamp(0.0, 0.55);
        let probe = Vec3::new(pos.x + probe_dir.x * reach, foot_y, pos.z + probe_dir.z * reach);

        if field.sdf(probe + Vec3::new(0.0, 0.14, 0.0)) > 0.06 {
            return;
        }
        let mut step_top = -1.0f32;
        let mut h = 0.25f32;
        while h <= MAX_STEP_HEIGHT + 0.05 {
            if field.sdf(probe + Vec3::new(0.0, h, 0.0)) > 0.06 {
                step_top = h;
                break;
            }
            h += 0.125;
        }
        if step_top < 0.0 {
            return;
        }
        let landing = probe + Vec3::new(0.0, step_top + r, 0.0);
        if field.sdf(landing) < r * 0.72 {
            return;
        }
        if field.sdf(pos + Vec3::new(0.0, step_top + r * 0.5, 0.0)) < r * 0.7 {
            return;
        }

        let lift = (step_top + 0.03).min(STEP_CLIMB_SPEED * FIXED_DT);
        self.body.pos.y += lift;

        let mut vel = self.body.vel;
        if vel.y < 0.25 {
            vel.y = 0.25;
        }
        let forward = Vec3::new(vel.x, 0.0, vel.z).dot(probe_dir);
        if self.move_held && forward < STEP_FORWARD_BOOST {
            vel = vel + probe_dir * ((STEP_FORWARD_BOOST - forward) * 0.5);
        }
        self.body.vel = vel;
    }
}

fn smoothstep01(x: f32) -> f32 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn move_towards(current: f32, target: f32, max_delta: f32) -> f32 {
    if (target - current).abs() <= max_delta {
        target
    } else {
        current + (target - current).signum() * max_delta
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sdf::{find_safe_spawn, TerrainType};

    fn steps(p: &mut Player, n: usize, input: ControlInput, cam: Vec3, f: &Field, cs: &mut Vec<Contact>) {
        for _ in 0..n {
            p.set_input(input);
            p.fixed_step(cam, f, cs);
        }
    }

    #[test]
    fn move_jump_and_charge_dash() {
        let f = Field { terrain: TerrainType::MengerCathedral, iterations: 4, voxel_size: 0.25 };
        let spawn = find_safe_spawn(Vec3::new(0.0, 4.0, 0.0), -20.0, 20.0, 4, f.terrain);
        let mut p = Player::new(spawn);
        let mut cs = Vec::new();
        let cam = Vec3::new(0.0, -0.3, 1.0).normalize();
        let idle = ControlInput::default();

        steps(&mut p, 180, idle, cam, &f, &mut cs); // drop and settle
        assert!(p.effectively_grounded, "not grounded after settling");

        // Left click (move) for 0.5 s: torque + ground assist push the ball along camera forward
        let start = p.body.pos;
        steps(&mut p, 60, ControlInput { move_held: true, ..idle }, cam, &f, &mut cs);
        let moved = p.body.pos - start;
        assert!(moved.z > 0.5 && p.body.vel.z > 3.0, "move: {moved:?} vel {:?}", p.body.vel);
        let top = p.body.ang_vel.cross(Vec3::new(0.0, p.body.radius, 0.0));
        assert!(top.z > 0.0, "spin does not match the rolling direction");

        // Brake to a stop, then jump: impulse 500 / 65 kg = 7.7 m/s up
        steps(&mut p, 240, ControlInput { charge_held: true, ..idle }, cam, &f, &mut cs);
        p.stored_power = 0.0;
        steps(&mut p, 1, ControlInput { jump: true, ..idle }, cam, &f, &mut cs);
        assert!(p.body.vel.y > 6.0, "jump vy {}", p.body.vel.y);
        steps(&mut p, 240, idle, cam, &f, &mut cs);

        // Charge on the ground (150/s -> full 200 in 1.33 s), release: impulse 200 * 25 = 5000 N s
        steps(&mut p, 170, ControlInput { charge_held: true, ..idle }, cam, &f, &mut cs);
        assert!((p.stored_power - MAX_STORED_POWER).abs() < 0.01, "charge {}", p.stored_power);
        // aim the camera upward so the dash does not hit a nearby wall in the test arena
        let up_cam = Vec3::new(0.0, 1.0, 0.02).normalize();
        steps(&mut p, 1, ControlInput { release_boost: true, ..idle }, up_cam, &f, &mut cs);
        assert!(p.speed() > 70.0, "boost speed {} vel {:?} pos {:?} grounded {} charge_left {}", p.speed(), p.body.vel, p.body.pos, p.effectively_grounded, p.stored_power);
        assert_eq!(p.stored_power, 0.0);
    }
}

#[cfg(test)]
mod slope_tests {
    use super::*;
    use crate::sdf::TerrainType;

    /// Hold "move uphill" on a voxelized incline for `seconds`; returns (height gain, max height gain).
    fn climb(angle_deg: i32, seconds: f32) -> (f32, f32) {
        let f = Field { terrain: TerrainType::TestRamp, iterations: angle_deg, voxel_size: 0.25 };
        let above = Vec3::new(0.3, 6.0, 0.1);
        let (t, _) = f.raycast_voxel(above, Vec3::new(0.0, -1.0, 0.0), 30.0).expect("ramp below");
        let start = Vec3::new(above.x, above.y - t + 0.52, above.z);
        let mut p = Player::new(start);
        let mut cs = Vec::new();
        let input = ControlInput { move_held: true, ..ControlInput::default() };
        let uphill = Vec3::new(0.0, -0.2, 1.0).normalize(); // camera looking up the slope (+Z)
        let mut max_gain = f32::MIN;
        for _ in 0..(seconds / FIXED_DT) as i32 {
            p.set_input(input);
            p.fixed_step(uphill, &f, &mut cs);
            max_gain = max_gain.max(p.body.pos.y - start.y);
            assert!(!f.is_voxel_solid(f.cell_of(p.body.pos)), "{angle_deg} deg: ball centre inside the ramp");
        }
        (p.body.pos.y - start.y, max_gain)
    }

    #[test]
    fn climbs_35_and_45_degree_voxel_slopes() {
        for angle in [35, 40, 45] {
            let (gain, _) = climb(angle, 4.0);
            eprintln!("slope {angle} deg: +{gain:.1} m in 4 s");
            assert!(gain > 6.0, "{angle} deg: only climbed {gain:.2} m in 4 s");
        }
    }

    #[test]
    fn cannot_climb_near_vertical_walls() {
        for angle in [75, 80, 85] {
            let (_, max_gain) = climb(angle, 4.0);
            eprintln!("wall {angle} deg: max +{max_gain:.2} m in 4 s");
            assert!(max_gain < 1.5, "{angle} deg: climbed {max_gain:.2} m up a near-vertical wall");
        }
    }
}

#[cfg(test)]
mod brake_coast_tests {
    use super::*;
    use crate::sdf::TerrainType;

    /// Infinite flat voxel floor (TestRamp at 0 deg: plane y = 0)
    fn flat() -> Field {
        Field { terrain: TerrainType::TestRamp, iterations: 0, voxel_size: 0.25 }
    }

    const FORWARD: Vec3 = Vec3 { x: 0.0, y: -0.2, z: 1.0 };

    fn run(p: &mut Player, f: &Field, input: ControlInput, seconds: f32) {
        let mut cs = Vec::new();
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            p.set_input(input);
            p.fixed_step(FORWARD.normalize(), f, &mut cs);
        }
    }

    fn horiz(p: &Player) -> f32 {
        Vec3::new(p.body.vel.x, 0.0, p.body.vel.z).length()
    }

    /// Settled on the floor, then rolled with the move button until `speed`
    fn rolling_at(speed: f32) -> (Player, Field) {
        let f = flat();
        let mut p = Player::new(Vec3::new(0.1, 0.6, 0.1));
        run(&mut p, &f, ControlInput::default(), 0.5);
        let mv = ControlInput { move_held: true, ..ControlInput::default() };
        let mut cs = Vec::new();
        for _ in 0..2400 {
            if horiz(&p) >= speed {
                break;
            }
            p.set_input(mv);
            p.fixed_step(FORWARD.normalize(), &f, &mut cs);
        }
        assert!(horiz(&p) >= speed && p.is_grounded, "could not reach {speed} m/s");
        (p, f)
    }

    /// Released at ~3 m/s on flat ground: keeps rolling briefly (grace), then stops by itself.
    #[test]
    fn coasting_ball_comes_to_rest() {
        let (mut p, f) = rolling_at(3.0);
        let v0 = horiz(&p);
        run(&mut p, &f, ControlInput::default(), 0.15);
        let after_grace = horiz(&p);
        assert!(after_grace > v0 * 0.9, "stopped too abruptly: {v0} -> {after_grace}");
        let mut stop_time = None;
        let mut cs = Vec::new();
        for i in 0..(4.0 / FIXED_DT) as usize {
            p.set_input(ControlInput::default());
            p.fixed_step(FORWARD.normalize(), &f, &mut cs);
            if stop_time.is_none() && horiz(&p) < 1e-3 && p.body.ang_vel.length() < 1e-3 {
                stop_time = Some(0.15 + i as f32 * FIXED_DT);
            }
        }
        let t = stop_time.unwrap_or_else(|| panic!("still rolling after 4 s: {} m/s", horiz(&p)));
        eprintln!("coast: {v0:.2} m/s -> rest after {t:.2} s");
        assert!(t < 2.5, "took {t} s to stop");
        assert!(horiz(&p) == 0.0 && p.body.ang_vel.length() == 0.0, "not parked");
    }

    /// Right click on the ground brakes far harder than letting go.
    #[test]
    fn ground_brake_beats_coasting() {
        // the simulation is deterministic: two identical runs give identical starting states
        let (mut coast, f) = rolling_at(12.0);
        let (mut brake, _) = rolling_at(12.0);
        let v0 = horiz(&coast);
        run(&mut coast, &f, ControlInput::default(), 0.6);
        run(&mut brake, &f, ControlInput { charge_held: true, ..ControlInput::default() }, 0.6);
        let (vc, vb) = (horiz(&coast), horiz(&brake));
        eprintln!("ground 0.6 s from {v0:.1}: coast {vc:.2}, brake {vb:.2} m/s (spin {:.2})", brake.body.ang_vel.length());
        assert!(vb < vc * 0.4, "brake {vb} vs coast {vc}");
        assert!(brake.body.ang_vel.length() < 0.2 * v0 / brake.body.radius, "spin not braked");
        assert!(brake.stored_power > 0.0, "brake must still charge");
    }

    /// Right click in the air: horizontal and rising speed drop, falling only a little.
    #[test]
    fn air_brake_slows_horizontal_and_rising() {
        let f = flat();
        let mk = || {
            let mut p = Player::new(Vec3::new(0.0, 60.0, 0.0));
            p.body.vel = Vec3::new(18.0, 6.0, 0.0);
            p
        };
        let (mut free, mut brake) = (mk(), mk());
        run(&mut free, &f, ControlInput::default(), 0.5);
        run(&mut brake, &f, ControlInput { charge_held: true, ..ControlInput::default() }, 0.5);
        assert!(!brake.is_grounded && !free.is_grounded);
        eprintln!(
            "air 0.5 s: free h {:.2} vy {:.2} | brake h {:.2} vy {:.2}",
            horiz(&free), free.body.vel.y, horiz(&brake), brake.body.vel.y
        );
        assert!(horiz(&brake) < horiz(&free) * 0.4, "air brake too weak");
        // rising phase damped harder -> the braked ball tops out lower
        assert!(brake.body.pos.y < free.body.pos.y);
        // energy runs out while air-charging: the brake keeps working without energy
        let mut empty = mk();
        empty.energy = 0.0;
        run(&mut empty, &f, ControlInput { charge_held: true, ..ControlInput::default() }, 0.5);
        assert!((horiz(&empty) - horiz(&brake)).abs() < 0.01, "brake depends on energy");
    }

    /// Coasting does not glue the ball to a real slope: rolling downhill (-Z) on a 20 deg
    /// voxel ramp at 3 m/s it keeps going far beyond where it stops on flat ground.
    #[test]
    fn coasting_still_rolls_down_slopes() {
        let travel = |angle: i32, coast: bool| {
            let f = Field { terrain: TerrainType::TestRamp, iterations: angle, voxel_size: 0.25 };
            let above = Vec3::new(0.3, 8.0, 0.1);
            let (t, _) = f.raycast_voxel(above, Vec3::new(0.0, -1.0, 0.0), 30.0).expect("ramp");
            let mut p = Player::new(Vec3::new(above.x, above.y - t + 0.52, above.z));
            run(&mut p, &f, ControlInput::default(), 0.3); // settle
            p.body.vel = Vec3::new(0.0, 0.0, -3.0);
            p.body.ang_vel = Vec3::new(-3.0 / p.body.radius, 0.0, 0.0); // rolling, no slip
            if !coast {
                p.no_input_time = -1e6; // never ramps in
            }
            let start = p.body.pos;
            run(&mut p, &f, ControlInput::default(), 3.0);
            (start.z - p.body.pos.z, p.body.pos.y - start.y)
        };
        for angle in [0, 10, 20, 30] {
            let (d0, y0) = travel(angle, false);
            let (d1, y1) = travel(angle, true);
            eprintln!("{angle} deg 3 s from 3 m/s downhill: no coast {d0:.2} m (dy {y0:.2}) | coast {d1:.2} m (dy {y1:.2})");
        }
        let (flat_dist, _) = travel(0, true);
        let (slope_dist, slope_dy) = travel(20, true);
        eprintln!("coast 3 s from 3 m/s: flat {flat_dist:.2} m, 20 deg downhill {slope_dist:.2} m (dy {slope_dy:.2})");
        assert!(slope_dist > flat_dist * 2.0 && slope_dy < -1.0, "parked on a 20 deg slope");
    }

    /// A ball settled on a TestRamp slope (`angle` deg, downhill = -Z), first person or not
    fn on_ramp(angle: i32, fpv: bool) -> (Player, Field) {
        let f = Field { terrain: TerrainType::TestRamp, iterations: angle, voxel_size: 0.25 };
        let above = Vec3::new(0.3, 8.0, 0.1);
        let (t, _) = f.raycast_voxel(above, Vec3::new(0.0, -1.0, 0.0), 30.0).expect("ramp");
        let mut p = Player::new(Vec3::new(above.x, above.y - t + 0.52, above.z));
        p.set_fpv(fpv);
        (p, f)
    }

    /// exp/fpv-elytra: first person, hands off, the ball stays put on slopes (and stops when
    /// let go rolling downhill); LMB rolls it off at once; the third person still rolls down
    #[test]
    fn first_person_holds_still_on_slopes() {
        for angle in [0, 10, 20, 30] {
            let (mut p, f) = on_ramp(angle, true);
            run(&mut p, &f, ControlInput::default(), 1.0); // settle
            let start = p.body.pos;
            run(&mut p, &f, ControlInput::default(), 5.0);
            let drift = (p.body.pos - start).length();
            eprintln!("first person, {angle} deg, hands off 5 s: drift {drift:.4} m, speed {:.4}", p.body.vel.length());
            assert!(p.is_grounded && drift < 0.02 && p.body.vel.length() < 0.05, "{angle} deg: drift {drift}");
            assert!(p.body.ang_vel.length() < 1e-3, "{angle} deg: still spinning");
        }
        // let go rolling 6 m/s downhill on 20 deg: stops within 2 s, a few metres on
        let (mut p, f) = on_ramp(20, true);
        run(&mut p, &f, ControlInput::default(), 1.0);
        p.body.vel = Vec3::new(0.0, -6.0 * 20f32.to_radians().sin(), -6.0 * 20f32.to_radians().cos());
        p.body.ang_vel = Vec3::new(-6.0 / p.body.radius, 0.0, 0.0);
        let start = p.body.pos;
        run(&mut p, &f, ControlInput::default(), 2.0);
        let stop_dist = (p.body.pos - start).length();
        eprintln!("first person, 20 deg, let go at 6 m/s downhill: stopped after {stop_dist:.2} m");
        assert!(p.body.vel.length() < 0.05 && stop_dist < 6.0, "{stop_dist} m, {:?}", p.body.vel);
        // LMB: rolls off at once (downhill and uphill alike)
        for (look, what) in [(Vec3::new(0.0, -0.2, -1.0), "downhill"), (Vec3::new(0.0, -0.2, 1.0), "uphill")] {
            let (mut p, f) = on_ramp(20, true);
            run(&mut p, &f, ControlInput::default(), 1.0);
            let start = p.body.pos;
            let mut cs = Vec::new();
            let mv = ControlInput { move_held: true, ..ControlInput::default() };
            let mut moved_at = None;
            for i in 0..120 {
                p.set_input(mv);
                p.fixed_step(look.normalize(), &f, &mut cs);
                if moved_at.is_none() && (p.body.pos - start).length() > 0.05 {
                    moved_at = Some(i);
                }
            }
            let d = (p.body.pos - start).length();
            eprintln!("first person, 20 deg, LMB {what} 1 s: {d:.2} m (0.05 m after {moved_at:?} steps)");
            assert!(d > 1.0 && moved_at.is_some_and(|i| i < 24), "{what}: {d} m, {moved_at:?}");
        }
        // the third person on the same slope: rolls down as before
        let (mut p, f) = on_ramp(20, false);
        run(&mut p, &f, ControlInput::default(), 1.0);
        let start = p.body.pos;
        run(&mut p, &f, ControlInput::default(), 3.0);
        assert!(start.z - p.body.pos.z > 3.0 && p.body.pos.y < start.y - 1.0, "third person parked on 20 deg");
    }
}

#[cfg(test)]
mod flight_tests {
    use super::*;
    use crate::flight::{BASE_MAX_SPEED, TOP_SPEED};
    use crate::sdf::TerrainType;

    /// TestRamp planes: 0 deg a floor (solid below y = 0), 90 a wall (solid beyond z = 0),
    /// 180 a ceiling (solid above y = 0)
    fn plane(angle: i32) -> Field {
        Field { terrain: TerrainType::TestRamp, iterations: angle, voxel_size: 0.25 }
    }

    fn step(p: &mut Player, f: &Field, input: ControlInput, nose: Vec3, cs: &mut Vec<Contact>) {
        p.set_input(input);
        p.fixed_step(nose.normalize(), f, cs);
    }

    fn idle_for(p: &mut Player, f: &Field, nose: Vec3, seconds: f32, cs: &mut Vec<Contact>) {
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            step(p, f, ControlInput::default(), nose, cs);
        }
    }

    const LEVEL: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 1.0 };

    /// The tap's sound: one event per LMB press in flight (not while held on, not on the
    /// ground); the boost's flag only while Energy burns - none once it is gone (the cruise)
    #[test]
    fn flight_sound_flags() {
        let f = plane(0);
        let mut cs = Vec::new();
        let mut p = Player::new(Vec3::new(0.0, 80.0, 0.0));
        p.set_fpv(true);
        p.flight.deploy();
        p.body.vel = Vec3::new(0.0, 0.0, 40.0);
        p.energy = 10.0;
        let press = ControlInput { move_held: true, move_pressed: true, ..ControlInput::default() };
        let hold = ControlInput { move_held: true, ..ControlInput::default() };
        step(&mut p, &f, press, LEVEL, &mut cs);
        assert!(p.take_events().flight_tap);
        let mut burning = 0;
        let mut taps = 0;
        for _ in 0..120 {
            step(&mut p, &f, hold, LEVEL, &mut cs);
            taps += p.take_events().flight_tap as u32;
            burning += p.flight.boosting as u32;
        }
        assert_eq!(taps, 0, "held on: no more taps");
        // 10 Energy last 0.2 s at 50 / s, after the 0.40 s tap phase
        assert!(p.energy == 0.0 && (23..=26).contains(&burning), "burning {burning} steps");
        assert!(p.flight.cruising && !p.flight.boosting && p.status == "CRUISE (NO ENERGY)");
        // released, pressed again: one more tap
        step(&mut p, &f, ControlInput::default(), LEVEL, &mut cs);
        step(&mut p, &f, press, LEVEL, &mut cs);
        assert!(p.take_events().flight_tap);
        // on the ground (no flight): LMB rolls, no tap
        let mut g = Player::new(Vec3::new(0.0, 0.52, 0.0));
        g.set_fpv(true);
        idle_for(&mut g, &f, LEVEL, 0.5, &mut cs);
        step(&mut g, &f, press, LEVEL, &mut cs);
        assert!(!g.take_events().flight_tap && !g.flight.active);
    }

    /// Space in the air spreads the wings, but not the press that jumped (held on) and not
    /// in the third person; the landing folds them and resets the top speed to 60
    #[test]
    fn glide_needs_a_press_in_the_air_and_ends_on_landing() {
        let f = plane(0);
        let mut cs = Vec::new();
        let mut p = Player::new(Vec3::new(0.1, 0.6, 0.1));
        p.set_fpv(true);
        idle_for(&mut p, &f, LEVEL, 0.5, &mut cs);
        assert!(p.is_grounded);
        // jump, Space held on for 0.4 s: a jump, no wings
        let held = ControlInput { jump: false, ..ControlInput::default() };
        step(&mut p, &f, ControlInput { jump: true, ..held }, LEVEL, &mut cs);
        assert!(p.body.vel.y > 6.0 && !p.flight.active);
        for _ in 0..48 {
            step(&mut p, &f, held, LEVEL, &mut cs);
        }
        assert!(!p.flight.active && !p.effectively_grounded, "held jump spread the wings");
        // pressed again in the air: wings out
        step(&mut p, &f, ControlInput { jump: true, ..held }, LEVEL, &mut cs);
        assert!(p.flight.active);
        // boost the top speed, then glide down to the floor: the landing folds the wings
        p.flight.max_speed = 150.0;
        let down = Vec3::new(0.0, -0.6, 1.0);
        for _ in 0..1200 {
            step(&mut p, &f, ControlInput::default(), down, &mut cs);
            if !p.flight.active {
                break;
            }
        }
        assert!(!p.flight.active && p.is_grounded, "still flying at {:?}", p.body.pos);
        assert_eq!(p.flight.max_speed, BASE_MAX_SPEED);
        assert_eq!(p.shown_max_speed(), p.current_max_speed);
        // third person: Space in the air does nothing; the unlock survives a respawn
        let mut q = Player::new(Vec3::new(0.0, 20.0, 0.0));
        step(&mut q, &f, ControlInput { jump: true, ..ControlInput::default() }, LEVEL, &mut cs);
        assert!(!q.flight.active);
        p.respawn(Vec3::new(0.0, 20.0, 0.0));
        assert!(p.fpv && !p.flight.active);
        step(&mut p, &f, ControlInput { jump: true, ..ControlInput::default() }, LEVEL, &mut cs);
        assert!(p.flight.active);
        // back to the third person mid-flight: a plain ball in the air
        p.set_fpv(false);
        assert!(!p.flight.active && p.flight.max_speed == BASE_MAX_SPEED);
    }

    /// In flight at 220 m/s (1.8 m per fixed step, 3.7 ball radii) into a floor, a wall and
    /// a ceiling: never through, never in; the wall and the ceiling slide the ball along
    #[test]
    fn no_tunnelling_at_top_speed() {
        let mut cs = Vec::new();
        let r = 0.5;
        // (field angle, start, direction, clearance from the surface at a position)
        type Case = (i32, Vec3, Vec3, fn(Vec3) -> f32);
        let cases: [Case; 4] = [
            (0, Vec3::new(0.0, 30.0, 0.0), Vec3::new(0.0, -0.7, 0.7), |p| p.y),
            (90, Vec3::new(0.0, 50.0, -40.0), Vec3::new(0.0, 0.0, 1.0), |p| -p.z),
            (90, Vec3::new(0.0, 50.0, -40.0), Vec3::new(0.7, 0.0, 0.7), |p| -p.z),
            (180, Vec3::new(0.0, -30.0, 0.0), Vec3::new(0.0, 0.7, 0.7), |p| -p.y),
        ];
        for (angle, start, dir, clearance) in cases {
            let f = plane(angle);
            let mut p = Player::new(start);
            p.set_fpv(true);
            p.flight.deploy();
            p.flight.max_speed = TOP_SPEED;
            let dir = dir.normalize();
            p.body.vel = dir * TOP_SPEED;
            let mut min_clear = f32::MAX;
            for _ in 0..90 {
                step(&mut p, &f, ControlInput::default(), dir, &mut cs);
                min_clear = min_clear.min(clearance(p.body.pos));
            }
            eprintln!("{angle} deg {dir:?}: closest centre {min_clear:.3} m, then {:?} at {:.1} m/s", p.body.pos, p.speed());
            assert!(min_clear > r - 0.05, "{angle} deg: centre {min_clear} m from the surface");
            assert!(p.body.pos.x.is_finite() && p.body.vel.length().is_finite());
            match angle {
                0 => assert!(!p.flight.active && p.is_grounded, "floor: not landed"),
                _ => assert!(p.flight.active, "{angle} deg: a wall / ceiling is no landing"),
            }
        }
    }

    /// A floating-origin shift (whole 256 m periods) in the middle of a 200+ m/s boost
    /// changes nothing but the position, by exactly the shift
    #[test]
    fn origin_shift_mid_flight() {
        let f = plane(0);
        let mut cs = Vec::new();
        let mk = || {
            let mut p = Player::new(Vec3::new(10.0, 60.0, 10.0));
            p.set_fpv(true);
            p.flight.deploy();
            p.flight.max_speed = TOP_SPEED;
            p.body.vel = Vec3::new(0.0, 0.0, 200.0);
            p
        };
        let (mut a, mut b) = (mk(), mk());
        let nose = Vec3::new(0.3, 0.05, 1.0);
        let boost = ControlInput { move_held: true, move_pressed: true, ..ControlInput::default() };
        let delta = Vec3::new(-256.0, 0.0, -512.0);
        for i in 0..240 {
            let input = if i == 0 { boost } else { ControlInput { move_pressed: false, ..boost } };
            step(&mut a, &f, input, nose, &mut cs);
            step(&mut b, &f, input, nose, &mut cs);
            if i == 100 {
                b.shift(delta);
            }
        }
        assert!(a.speed() > 180.0 && a.flight.active, "speed {}", a.speed());
        let gap = b.body.pos - a.body.pos - delta;
        let dv = b.body.vel - a.body.vel;
        assert!(gap.length() < 1e-2 && dv.length() < 1e-3, "gap {gap:?} dv {dv:?}");
        assert_eq!(a.flight.max_speed, b.flight.max_speed);
        assert_eq!(a.energy, b.energy);
        let gap = b.prev_pos - a.prev_pos - delta;
        assert!(gap.length() < 1e-2, "render interpolation: {gap:?}");
    }
}
