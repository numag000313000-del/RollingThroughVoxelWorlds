//! Still water on World 1's lowest floor (exp/w1-underground-water): the CPU side of
//! shaders/fractal_voxel.hlsl's CSWater.
//!
//! - Where: a flat surface 0.35 m over y = -128, the floor plane under the whole Menger.
//!   Nothing lies below that floor and the water layer holds no step: every column is pillar or
//!   open air from the floor up through the surface (the Menger's faces lie on a 0.79 m lattice
//!   from the floor, so the lowest one above it is 0.44 m over the water; the tests scan a whole
//!   cell). So the water fills only the lowest halls - around the pillar feet, under the lowest
//!   ledges, up to the lower third of the ball - and never hangs as a film in a shaft. Visual
//!   only: the physics and the colliders never see it.
//! - The gate (0..1): World 1 only, by the camera's depth below the surface (y = 0), over the
//!   same depths as the light shafts' gate (the halls underground). Exactly 0 on the surface and
//!   in the other worlds: main.rs then records no CSWater and every later pass reads Resolved,
//!   the v1.2.0 frame. A blend weight, so the frame the gate opens on still shows no water.
//! - The reflection's share by the eye height over the water: it fades out as the camera comes
//!   down to the water (the collision keeps the eye 0.45 m off the floor, 0.10 m over the
//!   water, where only the tinted water is left). The shader tints pixels whose near-plane
//!   point is under the water on its own.
//! - The ripple time: the simulation's time (held by F7, so A/B frames match), wrapped every
//!   100 s - every wave's frequency is a whole multiple of 0.01 Hz, so the wrap is seamless.

use crate::d3d12::FrameParams;

/// World 1's lowest floor: the floor plane under the Menger (m)
pub const FLOOR_Y: f32 = -128.0;
/// Depth of the water over it (m)
pub const DEPTH: f32 = 0.35;
/// The water surface (the shader's WATER_Y)
pub const WATER_Y: f32 = FLOOR_Y + DEPTH;
/// The gate opens between these depths of the camera below y = 0 (m)
const GATE_DEPTH: (f32, f32) = (8.0, 20.0);
/// The reflection fades in between these eye heights over the water (m)
const REFLECTION_HEIGHT: (f32, f32) = (0.15, 0.6);
/// The ripple time wraps after this long (s): a common period of every wave
const TIME_WRAP_S: f64 = 100.0;

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The gate of world `world` with the camera's eye at height `eye_y` (absolute: the floating
/// origin shifts only x / z): 0 outside World 1's underground
pub fn gate(world: usize, eye_y: f32) -> f32 {
    if world != 0 {
        return 0.0;
    }
    smoothstep(GATE_DEPTH.0, GATE_DEPTH.1, -eye_y)
}

/// The reflection's share at eye height `eye_h` over the water (negative: under it): 0 at and
/// under the surface, 1 well above it
pub fn reflection_share(eye_h: f32) -> f32 {
    smoothstep(REFLECTION_HEIGHT.0, REFLECTION_HEIGHT.1, eye_h)
}

/// The ripple clock
pub struct Water {
    time: f64,
}

impl Water {
    pub fn new() -> Self {
        Water { time: 0.0 }
    }

    /// Advance the ripple time by `dt` (the simulation step: 0 under F7) and fill the water row
    /// of `params`. `enabled`: false turns the water off (the look off, an F8 debug view,
    /// development builds' H). Returns the gate as recorded (0: no CSWater this frame).
    pub fn fill(&mut self, params: &mut FrameParams, world: usize, eye_y: f32, enabled: bool, dt: f32) -> f32 {
        self.time = (self.time + f64::from(dt.max(0.0))) % TIME_WRAP_S;
        let g = if enabled { gate(world, eye_y) } else { 0.0 };
        if g <= 0.0 {
            params.water = [0.0; 4];
            return 0.0;
        }
        params.water = [g, self.time as f32, reflection_share(eye_y - WATER_Y), 0.0];
        g
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acoustics::tests::field;
    use crate::math::Vec3;
    use crate::sdf::TerrainType;

    const SRC: &str = include_str!("../shaders/fractal_voxel.hlsl");

    /// The text after `static const <ty> NAME =` up to the `;`
    fn shader_const(ty: &str, name: &str) -> &'static str {
        let line = SRC
            .lines()
            .find(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                w.len() > 4 && w[0] == "static" && w[1] == "const" && w[2] == ty && w[3] == name && w[4] == "="
            })
            .unwrap_or_else(|| panic!("{name} in the shader"));
        line.split('=').nth(1).unwrap().split(';').next().unwrap().trim()
    }

    fn shader_f32(name: &str) -> f32 {
        shader_const("float", name).parse().unwrap_or_else(|_| panic!("{name}: number"))
    }

    fn shader_f32x4(name: &str) -> [f32; 4] {
        let v = shader_const("float4", name);
        let inner = v.trim_start_matches("float4(").trim_end_matches(')');
        let n: Vec<f32> = inner.split(',').map(|s| s.trim().parse().unwrap()).collect();
        [n[0], n[1], n[2], n[3]]
    }

    /// The waves (m, n, slope, Hz): 0-2 the base swell, 3-4 the fine octave
    fn waves() -> [[f32; 4]; 5] {
        std::array::from_fn(|i| shader_f32x4(&format!("WATER_WAVE_{i}")))
    }

    /// (WATER_BAND_LO, WATER_BAND_HI, WATER_GROUT_WIDTH, WATER_GROUT_FADE_LO, WATER_GROUT_FADE_HI)
    fn filter_consts() -> [f32; 5] {
        static C: std::sync::OnceLock<[f32; 5]> = std::sync::OnceLock::new();
        *C.get_or_init(|| {
            ["WATER_BAND_LO", "WATER_BAND_HI", "WATER_GROUT_WIDTH", "WATER_GROUT_FADE_LO", "WATER_GROUT_FADE_HI"].map(shader_f32)
        })
    }

    /// CPU copy of the shader's WaterBand
    fn band(wavelength: f32, footprint: f32) -> f32 {
        let c = filter_consts();
        smoothstep(c[0], c[1], wavelength / footprint.max(1e-4))
    }

    /// CPU copy of the shader's WaterGroutLine
    fn grout_line(u: f32, w: f32) -> f32 {
        let c = filter_consts();
        let g = c[2];
        let h = w.max(1e-3) * 0.5;
        let a = u + 0.5 * g - h;
        let b = u + 0.5 * g + h;
        let ia = a.floor() * g + (a - a.floor()).min(g);
        let ib = b.floor() * g + (b - b.floor()).min(g);
        let box_ = (ib - ia) / (2.0 * h);
        box_ + (g - box_) * smoothstep(c[3], c[4], w)
    }

    #[test]
    fn the_shader_has_the_same_level() {
        assert_eq!(shader_f32("WATER_Y"), WATER_Y);
        assert_eq!(shader_f32("WATER_FLOOR_Y"), FLOOR_Y);
        assert!((0.30..=0.45).contains(&DEPTH), "0.30-0.45 m over the floor: {DEPTH}");
    }

    #[test]
    fn gate_is_world1_underground_only() {
        // World 1: the spawn on the surface, a shallow well, the halls, the flooded floor
        assert_eq!(gate(0, 1.37), 0.0);
        assert_eq!(gate(0, -GATE_DEPTH.0), 0.0);
        assert_eq!(gate(0, -GATE_DEPTH.1), 1.0);
        assert_eq!(gate(0, -49.0), 1.0);
        assert_eq!(gate(0, WATER_Y + 1.5), 1.0);
        // never in World 2 / 3, whatever the depth
        for y in [40.0, 1.0, -20.0, -60.0, -127.0] {
            assert_eq!(gate(1, y), 0.0);
            assert_eq!(gate(2, y), 0.0);
        }
        // continuous and rising with depth (no step: the frame it opens on shows no water)
        let mut last = 0.0;
        for i in 0..=400 {
            let g = gate(0, -(i as f32) * 0.1);
            assert!(g >= last && g - last < 0.02, "depth {}: {last} -> {g}", i as f32 * 0.1);
            last = g;
        }
        assert!(gate(0, -GATE_DEPTH.0 - 0.05) < 1e-3);
    }

    #[test]
    fn fill_records_nothing_outside_the_gate() {
        let mut w = Water::new();
        let mut p = FrameParams { water: [9.0; 4], ..Default::default() };
        // W1 surface, World 2 / 3 underground, the water off: an empty row and no pass
        for (world, y, on) in [(0, 1.37, true), (1, -60.0, true), (2, -60.0, true), (0, -100.0, false)] {
            p.water = [9.0; 4];
            assert_eq!(w.fill(&mut p, world, y, on, 0.016), 0.0);
            assert_eq!(p.water, [0.0; 4]);
        }
        // the flooded halls: the gate, the time, a full reflection 1.5 m over the water
        let g = w.fill(&mut p, 0, WATER_Y + 1.5, true, 0.016);
        assert_eq!(g, 1.0);
        assert_eq!(p.water[0], 1.0);
        assert!(p.water[1] > 0.0);
        assert_eq!(p.water[2], 1.0);
    }

    #[test]
    fn ripple_time_wraps_and_holds_under_f7() {
        let mut w = Water::new();
        let mut p = FrameParams::default();
        w.fill(&mut p, 0, -100.0, true, 0.5);
        let t = p.water[1];
        // F7: the simulation step is 0, the ripples stand still
        w.fill(&mut p, 0, -100.0, true, 0.0);
        assert_eq!(p.water[1], t);
        for _ in 0..250 {
            w.fill(&mut p, 0, -100.0, true, 0.5);
            assert!((0.0..100.0).contains(&p.water[1]));
        }
        // every wave runs a whole number of cycles in the wrap: no jump
        for wv in waves() {
            let cycles = f64::from(wv[3]) * TIME_WRAP_S;
            assert!((cycles - cycles.round()).abs() < 1e-3, "{} Hz", wv[3]);
        }
    }

    #[test]
    fn reflection_fades_out_down_at_the_water() {
        // under the water and just over it: none (the tinted water alone)
        assert_eq!(reflection_share(-0.5), 0.0);
        assert_eq!(reflection_share(0.0), 0.0);
        assert_eq!(reflection_share(REFLECTION_HEIGHT.0), 0.0);
        // the lowest eye the camera collision allows (0.45 m off the floor): none either
        let lowest = FLOOR_Y + crate::camera::CAMERA_RADIUS - WATER_Y;
        assert!(lowest > 0.0 && reflection_share(lowest) == 0.0, "{lowest}");
        // a normal follow height (~1.5 m over the ball on the floor): full
        assert_eq!(reflection_share(1.5), 1.0);
        let mut last = 0.0;
        for i in 0..=100 {
            let r = reflection_share(i as f32 * 0.01);
            assert!(r >= last);
            last = r;
        }
        // the shader tints the pixels whose near-plane point is under the water on its own
        assert!(SRC.contains("bool under = ro.y < WATER_Y;"));
    }

    #[test]
    fn water_sits_on_the_lowest_floor_only() {
        let f = field(TerrainType::MengerCathedral);
        let solid = |x: f32, y: f32, z: f32| f.sdf(Vec3::new(x, y, z)) <= 0.0;
        let mut open = 0;
        let mut columns = 0;
        // one whole 128 m cell on a 1 m grid
        for i in 0..128 {
            for k in 0..128 {
                let (x, z) = (i as f32 + 0.37, k as f32 + 0.61);
                columns += 1;
                // the floor plane is the lowest terrain: solid just under it everywhere
                assert!(solid(x, FLOOR_Y - 0.01, z), "({x}, {z}): air under the floor");
                // no step inside the water layer: a column is pillar or open from the floor up
                // through the surface (air at the surface always reaches down to the floor)
                let s = solid(x, FLOOR_Y + 0.02, z);
                for k in 1..=7 {
                    let y = FLOOR_Y + 0.02 + (WATER_Y + 0.01 - FLOOR_Y - 0.02) * k as f32 / 7.0;
                    assert_eq!(s, solid(x, y, z), "({x}, {z}): a step in the water at {y}");
                }
                if !s {
                    open += 1;
                }
            }
        }
        // the flooded floor is a wide hall between the pillars
        assert!(open * 2 > columns, "open {open} of {columns}");
    }

    #[test]
    fn ripples_are_band_limited() {
        let w = waves();
        for (i, wv) in w.iter().enumerate() {
            // whole cycles per 256 m: seamless across the floating-origin shift
            assert_eq!(wv[0].fract(), 0.0);
            assert_eq!(wv[1].fract(), 0.0);
            let wavelength = 256.0 / wv[0].hypot(wv[1]);
            let range = if i < 3 { 1.5..=3.0 } else { 0.4..=0.8 };
            assert!(range.contains(&wavelength), "wave {i}: {wavelength} m");
            assert!(wv[2] > 0.0 && wv[2] < 0.05 && wv[3] > 0.0 && wv[3] < 1.0);
        }
        // a calm surface: the slopes add up to a few degrees at most
        assert!(w.iter().map(|wv| wv[2]).sum::<f32>() < 0.12);
        // the fine octave only within 8 m of the camera
        assert!(shader_f32("WATER_DETAIL_FAR") <= 8.0);
        assert!(shader_f32("WATER_DETAIL_NEAR") < shader_f32("WATER_DETAIL_FAR"));
        // gone at the Nyquist limit, whole from twice it, and the fine waves fade first
        assert_eq!(band(1.0, 0.5), 0.0);
        assert_eq!(band(1.0, 0.25), 1.0);
        for k in 1..200 {
            let fp = k as f32 * 0.01;
            let fine = band(256.0 / w[4][0].hypot(w[4][1]), fp);
            let base = band(256.0 / w[0][0].hypot(w[0][1]), fp);
            assert!(fine <= base);
        }
    }

    #[test]
    fn grout_is_filtered_to_its_mean() {
        let tile = shader_f32("WATER_TILE");
        let g = shader_f32("WATER_GROUT_WIDTH");
        assert!((0.5..=1.0).contains(&tile));
        // on the Menger's lattice (half its finest hole) and whole in the 256 m shift
        assert!((128.0 / tile - 162.0).abs() < 1e-3);
        assert!((256.0 / tile - 324.0).abs() < 2e-3);
        assert!((0.15..=0.30).contains(&shader_f32("WATER_GROUT_DARK")));
        // sharp up close: inside a groove and in the middle of a tile
        assert!(grout_line(0.0, 0.002) > 0.99);
        assert!(grout_line(0.5, 0.002) < 0.01);
        // the box filter is the true average of the grooves over the footprint
        for &(u, w) in &[(0.1f32, 0.05f32), (0.97, 0.2), (3.3, 0.3), (-7.02, 0.12)] {
            let n = 20_000;
            let avg = (0..n)
                .map(|i| {
                    let x = u - w * 0.5 + w * (i as f32 + 0.5) / n as f32;
                    let d = x - x.round();
                    if d.abs() <= g * 0.5 { 1.0 } else { 0.0 }
                })
                .sum::<f32>()
                / n as f32;
            assert!((grout_line(u, w) - avg).abs() < 2e-3, "u {u} w {w}: {} vs {avg}", grout_line(u, w));
        }
        // far away exactly the mean everywhere (no moire), and the swing shrinks as it fades
        let swing = |w: f32| {
            let v: Vec<f32> = (0..500).map(|i| grout_line(i as f32 * 0.0137, w)).collect();
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        assert!(swing(shader_f32("WATER_GROUT_FADE_HI")) < 1e-6);
        assert!(swing(2.0) < 1e-6);
        let mut last = swing(shader_f32("WATER_GROUT_FADE_LO"));
        for k in 1..=10 {
            let w = shader_f32("WATER_GROUT_FADE_LO") + k as f32 * 0.035;
            let s = swing(w);
            assert!(s <= last + 1e-4, "w {w}: {s} > {last}");
            last = s;
        }
    }

    #[test]
    fn reflection_march_matches_world1() {
        // the unrolled Menger of the reflection has World 1's levels
        let levels: i32 = shader_const("int", "WATER_MENGER_LEVELS").parse().unwrap();
        assert_eq!(crate::world::WORLDS[0].terrain, TerrainType::MengerCathedral);
        assert_eq!(crate::world::WORLDS[0].iterations, levels);
        // the levels only carve: the distance over all but the finest is a lower bound of the
        // whole (the shader steps by it when it is over 2 m)
        let mut k = 0u32;
        for i in 0..4000 {
            k = k.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let r = |sh: u32| ((k >> sh) & 0x3ff) as f32 / 1023.0;
            let p = Vec3::new(r(0) * 256.0 - 128.0, -r(10) * 130.0, r(20) * 256.0 - 128.0 + i as f32 * 1e-3);
            let coarse = crate::sdf::evaluate(p, levels - 1, TerrainType::MengerCathedral);
            let full = crate::sdf::evaluate(p, levels, TerrainType::MengerCathedral);
            assert!(coarse <= full + 1e-4, "{p:?}: {coarse} > {full}");
        }
    }

    #[test]
    fn water_code_stays_out_of_the_raymarch_and_the_resolve() {
        for kernel in ["void CSRaymarch(", "void CSResolve("] {
            let start = SRC.find(kernel).unwrap();
            let end = start + SRC[start..].find("\n}").unwrap();
            assert!(!SRC[start..end].contains("Water"), "{kernel} touches the water");
        }
        // the reflection marches the Menger without its floor plane (the reflected rays point
        // up: the plane would only shrink the steps at grazing angles)
        let start = SRC.find("float WaterMengerSDF(").unwrap();
        let end = start + SRC[start..].find("\n}").unwrap();
        assert!(!SRC[start..end].contains("floorDist") && !SRC[start..end].contains("min(mengerDist"));
    }
}
