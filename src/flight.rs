//! First-person elytra flight (exp/fpv-elytra). Once all twelve Shards of the session are in
//! (src/world.rs `Progress`), F switches to a first-person view, and there Space pressed in
//! the air spreads the wings: a glide in the manner of Minecraft's elytra.
//!  - the velocity turns toward the nose keeping its length, by the chord (Minecraft's
//!    0.1 per tick blend toward nose x speed): a gentle turn costs almost nothing, a hard one
//!    (looking round) brakes - the side slip is cut away
//!  - the wings carry LIFT_SHARE of the weight with the nose level (cos^2 of the pitch, from
//!    STALL_SPEED on): a dive gains speed from gravity, a pull-up turns the speed into height
//!    and gravity takes it back
//!  - LMB: each press a free pulse (TAP_ACCEL for TAP_S, no Energy) up to the flight's top
//!    speed; held on past TAP_S, the boost burns BOOST_ENERGY_RATE Energy per second and
//!    raises that top speed by SPEED_PER_ENERGY per Energy burnt (60 -> 220 m/s for the full
//!    200), kept until the landing; with no Energy left (or none to start with) the held
//!    press cruises instead: CRUISE_ACCEL along the nose up to that top speed, never raising it
//!  - RMB: air brake
//!
//! The ball's own gravity and contacts stay physics.rs's (`SphereBody::step`): this only
//! changes the velocity before each fixed step.

use crate::math::Vec3;
use crate::physics::GRAVITY;

/// The flight's top speed at take-off and after every landing (m/s)
pub const BASE_MAX_SPEED: f32 = 60.0;
/// Its ceiling: BASE_MAX_SPEED + 200 Energy x SPEED_PER_ENERGY
pub const TOP_SPEED: f32 = 220.0;
/// Top speed gained per Energy burnt by the held boost (50 Energy = +40 m/s)
pub const SPEED_PER_ENERGY: f32 = 0.8;
/// Energy burnt per second by the held boost (the full 200 in 4 s)
pub const BOOST_ENERGY_RATE: f32 = 50.0;
/// A press is a tap up to this long (s), a held boost beyond it
pub const TAP_S: f32 = 0.40;
/// The tap's free pulse: this acceleration along the nose for TAP_S after each press
/// (+16 m/s a press, as 90 m/s^2 for the earlier 0.18 s gave), never past the top speed
pub const TAP_ACCEL: f32 = 40.0;
/// The held boost's acceleration along the nose (m/s^2; its top speed rises 40 m/s per s)
pub const BOOST_ACCEL: f32 = 60.0;
/// Held past TAP_S with no Energy: thrust along the nose up to the flight's top speed (m/s^2;
/// 220 m/s holds against the drag, 4.4 m/s^2 there, and a climb's share of gravity)
pub const CRUISE_ACCEL: f32 = 40.0;
/// Share of the weight the wings carry with the nose level, in full from STALL_SPEED (m/s)
const LIFT_SHARE: f32 = 0.75;
const STALL_SPEED: f32 = 15.0;
/// The velocity's blend toward nose x speed (1/s)
pub const STEER_RATE: f32 = 2.5;
/// Air drag (1/s): a dive's own top would be far beyond TOP_SPEED (the flight's top speed
/// caps it: a long dive reaches 220 after a boost), a shallow one settles near g sin / DRAG
const DRAG: f32 = 0.02;
/// RMB air brake: velocity damping (1/s; 220 -> 49 m/s in a second)
pub const AIR_BRAKE_RATE: f32 = 1.5;
/// Above the top speed (taking off from a faster dash): slowed toward it at this rate (m/s^2)
const OVER_CAP_DECEL: f32 = 40.0;

/// LMB / RMB as the flight reads them (one fixed step)
#[derive(Clone, Copy, Default, Debug)]
pub struct FlightInput {
    /// LMB pressed since the last step
    pub boost_pressed: bool,
    pub boost_held: bool,
    pub brake_held: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Flight {
    /// Wings spread (first person, in the air)
    pub active: bool,
    /// This flight's top speed: BASE_MAX_SPEED .. TOP_SPEED
    pub max_speed: f32,
    /// Energy the held boost burnt since take-off
    pub spent: f32,
    /// The held boost burnt Energy in the last step (the boost's sound plays on this)
    pub boosting: bool,
    /// Held past TAP_S with no Energy in the last step: the cruise thrust (silent)
    pub cruising: bool,
    /// LMB was pressed in the last step (the tap's sound)
    pub tapped: bool,
    /// How long LMB has been held (s)
    hold: f32,
    /// What is left of the tap's pulse (s)
    pulse: f32,
}

impl Flight {
    pub const fn new() -> Self {
        Flight {
            active: false,
            max_speed: BASE_MAX_SPEED,
            spent: 0.0,
            boosting: false,
            cruising: false,
            tapped: false,
            hold: 0.0,
            pulse: 0.0,
        }
    }

    /// Spread the wings: a fresh flight at BASE_MAX_SPEED
    pub fn deploy(&mut self) {
        *self = Flight { active: true, ..Flight::new() };
    }

    /// Landing, back to the third person, respawn: wings folded, the top speed back to base
    pub fn end(&mut self) {
        *self = Flight::new();
    }

    /// One fixed step: the velocity `vel` after the wings, steering toward `nose` (the view
    /// direction), LMB / RMB; `energy` pays for the held boost. Gravity is not in here.
    pub fn step(&mut self, vel: Vec3, nose: Vec3, input: FlightInput, energy: &mut f32, dt: f32) -> Vec3 {
        let nose = if nose.length() > 1e-6 { nose.normalize() } else { Vec3::new(0.0, 0.0, 1.0) };
        let mut v = vel;

        // the wings: part of the weight with the nose level, none while stalled; across the
        // path (a lift does no work: a dive keeps all of gravity's pull along it)
        let speed = v.length();
        if speed > 1e-3 {
            let path = v * (1.0 / speed);
            let level = (1.0 - nose.y * nose.y).max(0.0);
            let carry = Vec3::new(0.0, -GRAVITY * LIFT_SHARE * level * (speed / STALL_SPEED).min(1.0), 0.0);
            v = v + (carry - path * carry.dot(path)) * dt;
        }

        // steer toward the nose, by the chord (the side slip is lost), then the air
        let speed = v.length();
        v = v + (nose * speed - v) * (1.0 - (-STEER_RATE * dt).exp());
        v = v * (-DRAG * dt).exp();

        // LMB: a pulse per press, the held boost beyond TAP_S (the cruise without Energy)
        self.tapped = input.boost_pressed;
        if input.boost_pressed {
            self.pulse = TAP_S;
            self.hold = 0.0;
        }
        self.hold = if input.boost_held { self.hold + dt } else { 0.0 };
        if self.pulse > 0.0 {
            let h = self.pulse.min(dt);
            self.pulse -= dt;
            if v.length() < self.max_speed {
                v = v + nose * (TAP_ACCEL * h);
                let s = v.length();
                if s > self.max_speed {
                    v = v * (self.max_speed / s);
                }
            }
        }
        let held_on = input.boost_held && self.hold > TAP_S;
        self.boosting = held_on && *energy > 0.0;
        self.cruising = held_on && !self.boosting;
        if self.boosting {
            let used = (BOOST_ENERGY_RATE * dt).min(*energy);
            *energy -= used;
            self.spent += used;
            self.max_speed = (BASE_MAX_SPEED + SPEED_PER_ENERGY * self.spent).min(TOP_SPEED);
            v = v + nose * (BOOST_ACCEL * dt);
        } else if self.cruising && v.length() < self.max_speed {
            v = v + nose * (CRUISE_ACCEL * dt);
            let s = v.length();
            if s > self.max_speed {
                v = v * (self.max_speed / s);
            }
        }

        // RMB: air brake
        if input.brake_held {
            v = v * (-AIR_BRAKE_RATE * dt).exp();
        }

        // the top speed (eased down to it from above)
        let s = v.length();
        if s > self.max_speed {
            v = v * ((s - OVER_CAP_DECEL * dt).max(self.max_speed) / s);
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::physics::FIXED_DT;

    /// `seconds` of flight in open air (gravity as SphereBody::step adds it)
    fn fly(f: &mut Flight, v: &mut Vec3, nose: Vec3, input: FlightInput, energy: &mut f32, seconds: f32) {
        for _ in 0..(seconds / FIXED_DT).round() as usize {
            *v = f.step(*v, nose, input, energy, FIXED_DT);
            v.y += GRAVITY * FIXED_DT;
        }
    }

    fn flying() -> Flight {
        let mut f = Flight::new();
        f.deploy();
        f
    }

    const LEVEL: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 1.0 };

    /// A tap pulses +16 m/s along the nose and burns no Energy; repeated taps stop at the
    /// flight's top speed (60)
    #[test]
    fn lmb_tap_is_free_and_capped() {
        let mut f = flying();
        let (mut v, mut e) = (Vec3::new(0.0, 0.0, 20.0), 120.0);
        let tap = FlightInput { boost_pressed: true, boost_held: true, ..Default::default() };
        let idle = FlightInput::default();
        // one press, released at once
        fly(&mut f, &mut v, LEVEL, tap, &mut e, FIXED_DT);
        fly(&mut f, &mut v, LEVEL, idle, &mut e, TAP_S + 0.05);
        assert!(v.z > 33.0 && v.z < 37.5, "one tap: {v:?}");
        assert_eq!(e, 120.0);
        assert!(!f.boosting);
        // many taps: up to 60, no further, still no Energy
        for _ in 0..12 {
            fly(&mut f, &mut v, LEVEL, tap, &mut e, FIXED_DT);
            fly(&mut f, &mut v, LEVEL, idle, &mut e, 0.2);
        }
        assert!(v.length() <= BASE_MAX_SPEED + 0.5 && v.length() > 55.0, "taps: {}", v.length());
        assert_eq!(e, 120.0);
        assert_eq!(f.max_speed, BASE_MAX_SPEED);
    }

    /// Held 0.35 s (under TAP_S = 0.40) and let go: a tap - no Energy, the top speed stays
    /// 60. Held on: nothing burnt up to 0.40 s, the boost (Energy, top speed) from then on
    #[test]
    fn lmb_held_under_0_4_s_is_still_a_tap() {
        let mut f = flying();
        let (mut v, mut e) = (Vec3::new(0.0, 0.0, 30.0), 200.0);
        let press = FlightInput { boost_pressed: true, boost_held: true, ..Default::default() };
        let hold = FlightInput { boost_held: true, ..Default::default() };
        fly(&mut f, &mut v, LEVEL, press, &mut e, FIXED_DT);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, 0.35 - FIXED_DT);
        fly(&mut f, &mut v, LEVEL, FlightInput::default(), &mut e, 0.5);
        assert_eq!(e, 200.0);
        assert_eq!(f.spent, 0.0);
        assert_eq!(f.max_speed, BASE_MAX_SPEED);
        assert!(v.length() > 40.0 && v.length() <= BASE_MAX_SPEED, "a tap's pulse {}", v.length());
        // pressed again and held: free up to TAP_S
        fly(&mut f, &mut v, LEVEL, press, &mut e, FIXED_DT);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, TAP_S - 2.0 * FIXED_DT);
        assert_eq!(e, 200.0);
        assert_eq!(f.max_speed, BASE_MAX_SPEED);
        assert!(!f.boosting);
        // past it: 50 Energy / s and +0.8 m/s of top speed per Energy
        fly(&mut f, &mut v, LEVEL, hold, &mut e, 0.1 + 2.0 * FIXED_DT);
        assert!(f.boosting);
        let burnt = 200.0 - e;
        assert!(burnt > 4.0 && burnt < 6.0, "0.1 s past the threshold burnt {burnt}");
        assert!((f.max_speed - (BASE_MAX_SPEED + SPEED_PER_ENERGY * burnt)).abs() < 1e-3);
    }

    /// No Energy: the held press cruises up to the top speed it has (220 after a full burn,
    /// 60 with none ever burnt) and holds it, level and in a gentle climb, never raising it;
    /// `tapped` marks the press's step only, `boosting` (the sound) never shows
    #[test]
    fn energy_zero_hold_cruises_at_the_top_speed() {
        let press = FlightInput { boost_pressed: true, boost_held: true, ..Default::default() };
        let hold = FlightInput { boost_held: true, ..Default::default() };
        // all 200 burnt: max 220
        let mut f = flying();
        let (mut v, mut e) = (Vec3::new(0.0, 0.0, 40.0), 200.0);
        fly(&mut f, &mut v, LEVEL, press, &mut e, FIXED_DT);
        assert!(f.tapped);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, FIXED_DT);
        assert!(!f.tapped);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, TAP_S + 4.5);
        assert_eq!(e, 0.0);
        assert_eq!(f.max_speed, TOP_SPEED);
        for (nose, what, seconds) in [(LEVEL, "level", 10.0), (Vec3::new(0.0, 0.26, 1.0).normalize(), "15 deg climb", 5.0)] {
            fly(&mut f, &mut v, nose, hold, &mut e, seconds);
            eprintln!("no Energy, held, {what}: {:.2} m/s (top {})", v.length(), f.max_speed);
            assert!(v.length() > TOP_SPEED - 1.0 && v.length() <= TOP_SPEED + 0.5, "{what}: {}", v.length());
            assert!(f.cruising && !f.boosting && !f.tapped);
            assert_eq!(f.max_speed, TOP_SPEED);
            assert_eq!(e, 0.0);
        }
        // released: no cruise, the glide slows
        fly(&mut f, &mut v, LEVEL, FlightInput::default(), &mut e, 3.0);
        assert!(!f.cruising && v.length() < TOP_SPEED - 5.0, "released {}", v.length());
        // none from the start: up to 60 and held there, nothing burnt, the top stays 60
        let mut f = flying();
        let (mut v, mut e) = (Vec3::new(0.0, 0.0, 30.0), 0.0);
        fly(&mut f, &mut v, LEVEL, press, &mut e, FIXED_DT);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, 6.0);
        assert!(f.cruising && !f.boosting);
        assert!(v.length() > BASE_MAX_SPEED - 0.5 && v.length() <= BASE_MAX_SPEED + 0.01, "{}", v.length());
        assert_eq!(f.max_speed, BASE_MAX_SPEED);
        assert_eq!(f.spent, 0.0);
    }

    /// Held: 50 Energy raise the top speed by 40 m/s, all 200 take it to 220, and it stays
    /// there after the release (until the landing ends the flight)
    #[test]
    fn lmb_hold_burns_energy_into_top_speed() {
        let mut f = flying();
        let (mut v, mut e) = (Vec3::new(0.0, 0.0, 30.0), 200.0);
        let press = FlightInput { boost_pressed: true, boost_held: true, ..Default::default() };
        let hold = FlightInput { boost_held: true, ..Default::default() };
        fly(&mut f, &mut v, LEVEL, press, &mut e, FIXED_DT);
        fly(&mut f, &mut v, LEVEL, hold, &mut e, TAP_S);
        assert!((e - 200.0).abs() < 1.0, "the tap part burns (almost) nothing: {e}");
        // burn 50
        while f.spent < 50.0 - 1e-3 {
            fly(&mut f, &mut v, LEVEL, hold, &mut e, FIXED_DT);
        }
        assert!(f.boosting);
        assert!((200.0 - e - f.spent).abs() < 1e-3, "every Energy burnt counts: {e} {}", f.spent);
        assert!((f.max_speed - (BASE_MAX_SPEED + SPEED_PER_ENERGY * f.spent)).abs() < 1e-3);
        assert!((f.spent - 50.0).abs() < 0.5 && (f.max_speed - 100.0).abs() < 0.4, "50 Energy: {} -> {}", f.spent, f.max_speed);
        // burn the rest (~3 s at 50 / s): 220, the speed with it
        fly(&mut f, &mut v, LEVEL, hold, &mut e, 3.5);
        assert_eq!(e, 0.0);
        assert!((f.spent - 200.0).abs() < 1e-2 && (f.max_speed - TOP_SPEED).abs() < 1e-2, "{} {}", f.spent, f.max_speed);
        assert!(v.length() > 200.0, "speed {}", v.length());
        assert!(!f.boosting, "no Energy left: no boost");
        // released: the top speed stays (taps and dives may use it)
        fly(&mut f, &mut v, LEVEL, FlightInput::default(), &mut e, 2.0);
        assert_eq!(f.max_speed, TOP_SPEED);
        // a dive takes the speed back up to it, not beyond
        let dive = Vec3::new(0.0, -1.0, 0.25).normalize();
        fly(&mut f, &mut v, dive, FlightInput::default(), &mut e, 25.0);
        assert!(v.length() <= TOP_SPEED + 0.5 && v.length() > TOP_SPEED - 5.0, "dive {}", v.length());
        // the landing folds the wings: back to 60
        f.end();
        assert!(!f.active && f.max_speed == BASE_MAX_SPEED && f.spent == 0.0);
    }

    /// Nose down gains speed, nose up loses it (for height), RMB brakes, a sharp turn costs
    /// speed while a gentle one does not
    #[test]
    fn pitch_brake_and_turns() {
        let run = |nose: Vec3, input: FlightInput, seconds: f32| {
            let mut f = flying();
            let (mut v, mut e) = (Vec3::new(0.0, 0.0, 40.0), 200.0);
            let mut y = 0.0;
            for _ in 0..(seconds / FIXED_DT).round() as usize {
                v = f.step(v, nose, input, &mut e, FIXED_DT);
                v.y += GRAVITY * FIXED_DT;
                y += v.y * FIXED_DT;
            }
            (v, y)
        };
        let idle = FlightInput::default();
        let (level, _) = run(LEVEL, idle, 2.0);
        let (down, down_y) = run(Vec3::new(0.0, -0.5, 1.0).normalize(), idle, 2.0);
        let (up, up_y) = run(Vec3::new(0.0, 0.5, 1.0).normalize(), idle, 2.0);
        eprintln!("2 s from 40 m/s: level {:.1}, nose down {:.1} (dy {down_y:.1}), nose up {:.1} (dy {up_y:.1})", level.length(), down.length(), up.length());
        assert!(down.length() > level.length() + 4.0 && down.length() > 42.0);
        assert!(up.length() < level.length() - 5.0 && up_y > 10.0);
        // the wings: level flight sinks far slower than a fall
        assert!(level.y > -4.0, "level sink {}", level.y);

        let (braked, _) = run(LEVEL, FlightInput { brake_held: true, ..idle }, 1.0);
        let (free, _) = run(LEVEL, idle, 1.0);
        assert!(braked.length() < free.length() * 0.3, "brake {} vs {}", braked.length(), free.length());

        // looking 30 / 150 deg away from the flight path for 0.5 s
        let turn = |deg: f32| {
            let (s, c) = deg.to_radians().sin_cos();
            run(Vec3::new(s, 0.0, c), idle, 0.5).0.length()
        };
        let (straight, gentle, sharp) = (turn(0.0), turn(30.0), turn(150.0));
        eprintln!("0.5 s at 40 m/s: straight {straight:.1}, 30 deg {gentle:.1}, 150 deg {sharp:.1}");
        assert!(gentle > straight - 3.0, "gentle turn {gentle} vs {straight}");
        assert!(sharp < straight * 0.6, "sharp turn {sharp} vs {straight}");
    }
}
