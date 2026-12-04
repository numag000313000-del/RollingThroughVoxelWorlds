//! Dreamy look (exp/dreamy-post): per world and time of day, the optical veil of the tone map
//! (narrow-band soft focus with its halation tint, a depth-linked wide band), the grade (Oklab
//! split tone, chroma, deepened darks), the highlight glow fed to the bloom, the film grain, the
//! CAS fade over bright areas, the tints of the clear sky and of the fog, the full moon of the
//! blue hour, and in CSResolve's final mix a direct-sunlight tint and World 1's darker halls.
//! Post-processing, that mix, sky and fog colour only: nothing here reaches CSRaymarch, the
//! shadow / light passes or the irradiance volume. Every `FrameParams` field this fills is 0 for
//! the v1.1.0 image (development builds: G turns it all off, the same frame each way under F7).

use crate::d3d12::FrameParams;
use crate::math::Vec3;

/// The look of one world at one time of day. Tints are multipliers (1 = none); the rest are
/// amounts (0 = none).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Narrow-band (1/2 + 1/4) soft-focus weight
    pub soft: f32,
    /// Depth-linked wide-band (1/8 + 1/16) weight at full distance (and on the sky)
    pub wide: f32,
    /// Soft-focus tint: the halation (made luminance-neutral when it is uploaded)
    pub halo: [f32; 3],
    /// Oklab (a, b) added to the shadows ...
    pub shadow: [f32; 2],
    /// ... sparing the colours that already lean its way (0 = every hue, 1 = gated: the blue
    /// sky keeps its colour while the warm shade cools)
    pub shade_gate: f32,
    /// Oklab (a, b) added to the highlights that lean toward this hue
    pub high: [f32; 2],
    /// Chroma gain - 1 over the mid tones
    pub chroma: f32,
    /// Deepening of the darkest tones (0..1; black stays black)
    pub deepen: f32,
    /// Clear-sky tint toward the zenith
    pub zenith: [f32; 3],
    /// Open-air fog (aerial perspective) colour tint
    pub fog: [f32; 3],
    /// Enclosed-air (cave haze) colour tint
    pub abyss: [f32; 3],
    /// Full-moon strength
    pub moon: f32,
    /// Highlight glow: share of a near sunlit face's light given to the bloom (0 = none) ...
    pub glow: f32,
    /// ... ramping in between these exposed luminances (above the shade and the mid tones of
    /// the world at that time, at the sunlit faces)
    pub glow_lum: [f32; 2],
    /// Direct sunlight tint (CSResolve; the lighting itself is not touched)
    pub sun: [f32; 3],
    /// Darkening of the ambient light deep underground (0..1; World 1's halls)
    pub deep: f32,
}

const ONE: [f32; 3] = [1.0, 1.0, 1.0];

/// No change: the v1.1.0 image
pub const NEUTRAL: Look = Look {
    soft: 0.0,
    wide: 0.0,
    halo: ONE,
    shadow: [0.0, 0.0],
    shade_gate: 0.0,
    high: [0.0, 0.0],
    chroma: 0.0,
    deepen: 0.0,
    zenith: ONE,
    fog: ONE,
    abyss: ONE,
    moon: 0.0,
    glow: 0.0,
    glow_lum: [1.0, 2.0],
    sun: ONE,
    deep: 0.0,
};

/// Depth-linked wide band: starts this far from the camera (the ball and its surroundings stay
/// crisp) and reaches 63 % of its weight WIDE_DIST later
const WIDE_START: f32 = 40.0;
const WIDE_DIST: f32 = 220.0;
/// CAS fade over bright neighbourhoods (CSCAS)
const SHARPEN_FADE: f32 = 0.65;
/// Film grain amplitude (display units, dark to mid tones only)
const GRAIN: f32 = 0.010;
/// The full moon: opposite the sun (a full moon rises as the sun sets), this high
const MOON_ELEVATION_DEG: f32 = 18.0;

// Time-of-day order of world::TIME_PHASES: MORNING LIGHT, HIGH NOON, LATE AFTERNOON,
// GOLDEN HOUR, BLUE HOUR TWILIGHT

/// World 1, Menger Cathedral (reference 1: white plaster under a deep cobalt sky, the arches
/// dissolving into a bright haze; reference 2: the halls below in a still teal / deep-sea blue).
/// Midday: a neutral-to-cool soft focus (a warm halation would brown the white edges), the
/// sunlit plaster glowing softly into the windows and the sky (its shade, ~0.40 exposed, stays
/// out), the zenith deepened, the aerial perspective milky cyan. Underground, the halls one step
/// darker and stiller than the surface's light would make them: the ambient light sinks with
/// depth, the haze a darker teal.
const W1_DEEP: f32 = 0.42;
const W1: [Look; 5] = [
    Look {
        soft: 0.12,
        wide: 0.16,
        halo: [0.97, 1.0, 1.04],
        shadow: [-0.011, -0.006],
        chroma: 0.04,
        deepen: 0.12,
        zenith: [0.74, 0.86, 1.0],
        fog: [0.95, 1.01, 1.05],
        abyss: [0.50, 0.94, 0.76],
        glow: 0.28,
        glow_lum: [0.48, 0.68],
        deep: W1_DEEP,
        ..NEUTRAL
    },
    Look {
        soft: 0.12,
        wide: 0.16,
        halo: [0.97, 1.0, 1.04],
        shadow: [-0.011, -0.006],
        chroma: 0.04,
        deepen: 0.12,
        zenith: [0.70, 0.84, 1.0],
        fog: [0.95, 1.01, 1.05],
        abyss: [0.50, 0.94, 0.76],
        glow: 0.28,
        glow_lum: [0.48, 0.68],
        deep: W1_DEEP,
        ..NEUTRAL
    },
    Look {
        soft: 0.14,
        wide: 0.14,
        halo: [1.08, 1.0, 0.90],
        shadow: [-0.003, -0.016],
        high: [0.006, 0.016],
        chroma: 0.05,
        zenith: [0.90, 0.94, 1.02],
        abyss: [0.54, 0.88, 0.80],
        glow: 0.30,
        glow_lum: [0.45, 0.65],
        deep: W1_DEEP,
        ..NEUTRAL
    },
    Look {
        soft: 0.14,
        wide: 0.14,
        halo: [1.14, 0.98, 0.82],
        shadow: [0.008, -0.022],
        high: [0.010, 0.024],
        chroma: 0.05,
        fog: [1.0, 0.96, 1.06],
        abyss: [0.58, 0.86, 0.86],
        glow: 0.26,
        glow_lum: [0.42, 0.62],
        deep: W1_DEEP,
        ..NEUTRAL
    },
    Look {
        soft: 0.16,
        wide: 0.14,
        halo: [0.98, 0.99, 1.04],
        shadow: [0.006, -0.030],
        chroma: 0.04,
        deepen: 0.06,
        zenith: [0.72, 0.90, 1.30],
        abyss: [0.60, 0.86, 0.90],
        moon: 1.0,
        glow: 0.14,
        glow_lum: [0.40, 0.60],
        deep: W1_DEEP,
        ..NEUTRAL
    },
];

/// World 2, Sandstone Arch Canyon. Morning / noon (reference 3): a clear vivid sky, warm bright
/// sandstone with a peach glow kept in the shade, the sun-facing rock glowing softly. Late
/// afternoon: the low sun sets the rock vermilion against a cold, clear blue sky leaning a
/// little toward teal (never green). Golden hour: gold on the lit side against a lavender /
/// blue-violet haze in the far canyon and the shade. Blue hour: still and quiet - the last
/// direct light on the rock weaker and far less orange, a deep navy to royal
/// blue sky with the full moon, the shade a dark slate blue-violet that keeps its form. (The rock
/// is a saturated orange: its luminance is low for how bright it looks, so its glow starts
/// lower than World 1's.)
const W2: [Look; 5] = [
    Look {
        soft: 0.12,
        wide: 0.12,
        halo: [1.05, 1.0, 0.93],
        shadow: [0.008, 0.012],
        high: [0.004, 0.010],
        chroma: 0.06,
        zenith: [0.90, 0.95, 1.03],
        glow: 0.30,
        glow_lum: [0.24, 0.36],
        ..NEUTRAL
    },
    Look {
        soft: 0.12,
        wide: 0.12,
        halo: [1.05, 1.0, 0.93],
        shadow: [0.008, 0.012],
        high: [0.004, 0.010],
        chroma: 0.06,
        zenith: [0.90, 0.95, 1.03],
        glow: 0.30,
        glow_lum: [0.24, 0.36],
        ..NEUTRAL
    },
    Look {
        soft: 0.13,
        wide: 0.13,
        halo: [1.16, 0.96, 0.78],
        shadow: [-0.006, -0.026],
        high: [0.042, -0.004],
        chroma: 0.10,
        zenith: [0.70, 0.98, 1.04],
        fog: [0.92, 1.0, 1.04],
        glow: 0.30,
        glow_lum: [0.18, 0.30],
        sun: [1.10, 0.85, 0.78],
        ..NEUTRAL
    },
    Look {
        soft: 0.14,
        wide: 0.14,
        halo: [1.18, 0.97, 0.76],
        shadow: [0.006, -0.030],
        high: [0.012, 0.028],
        chroma: 0.08,
        fog: [1.04, 0.94, 1.12],
        abyss: [1.0, 0.94, 1.10],
        glow: 0.24,
        glow_lum: [0.16, 0.28],
        ..NEUTRAL
    },
    Look {
        soft: 0.16,
        wide: 0.14,
        halo: [0.98, 0.99, 1.04],
        shadow: [-0.016, -0.048],
        shade_gate: 1.0,
        chroma: -0.04,
        deepen: 0.06,
        zenith: [0.60, 0.84, 0.95],
        moon: 1.15,
        sun: [0.60, 0.64, 0.78],
        ..NEUTRAL
    },
];

/// World 3, Gyroid Cavern (references 7 / 8: the cave walls a dark frame, the light pouring
/// softly out of a bright opening, the lit moss a vivid green). The chalk-and-grass surface keeps
/// its clean tones: a light touch there, deeper darks and more green in the mid tones; the
/// cave haze a little lower and cooler, so the walls stay a dark frame.
const W3: [Look; 5] = [
    Look {
        soft: 0.13,
        wide: 0.12,
        halo: [1.0, 1.01, 0.99],
        shadow: [-0.004, -0.004],
        chroma: 0.07,
        deepen: 0.16,
        zenith: [0.88, 0.93, 1.0],
        abyss: [0.82, 0.92, 1.0],
        ..NEUTRAL
    },
    Look {
        soft: 0.13,
        wide: 0.12,
        halo: [1.0, 1.01, 0.99],
        shadow: [-0.004, -0.004],
        chroma: 0.07,
        deepen: 0.16,
        zenith: [0.86, 0.92, 1.0],
        abyss: [0.82, 0.92, 1.0],
        ..NEUTRAL
    },
    Look {
        soft: 0.13,
        wide: 0.12,
        halo: [1.08, 1.0, 0.90],
        shadow: [-0.003, -0.014],
        high: [0.006, 0.016],
        chroma: 0.07,
        deepen: 0.16,
        abyss: [0.82, 0.92, 1.0],
        ..NEUTRAL
    },
    Look {
        soft: 0.14,
        wide: 0.13,
        halo: [1.14, 0.98, 0.82],
        shadow: [0.008, -0.020],
        high: [0.010, 0.024],
        chroma: 0.07,
        deepen: 0.16,
        fog: [1.0, 0.96, 1.06],
        abyss: [0.82, 0.92, 1.0],
        ..NEUTRAL
    },
    Look {
        soft: 0.16,
        wide: 0.13,
        halo: [0.98, 0.99, 1.04],
        shadow: [0.006, -0.030],
        chroma: 0.04,
        deepen: 0.12,
        zenith: [0.72, 0.90, 1.30],
        moon: 1.0,
        abyss: [0.82, 0.92, 1.0],
        ..NEUTRAL
    },
];

const TABLE: [[Look; 5]; 3] = [W1, W2, W3];

/// (exact at both ends: a phase's own look at its own time of day)
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}
fn mix2(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t)]
}
fn mix3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)]
}

impl Look {
    fn lerp(a: &Look, b: &Look, t: f32) -> Look {
        Look {
            soft: mix(a.soft, b.soft, t),
            wide: mix(a.wide, b.wide, t),
            halo: mix3(a.halo, b.halo, t),
            shadow: mix2(a.shadow, b.shadow, t),
            shade_gate: mix(a.shade_gate, b.shade_gate, t),
            high: mix2(a.high, b.high, t),
            chroma: mix(a.chroma, b.chroma, t),
            deepen: mix(a.deepen, b.deepen, t),
            zenith: mix3(a.zenith, b.zenith, t),
            fog: mix3(a.fog, b.fog, t),
            abyss: mix3(a.abyss, b.abyss, t),
            moon: mix(a.moon, b.moon, t),
            glow: mix(a.glow, b.glow, t),
            glow_lum: mix2(a.glow_lum, b.glow_lum, t),
            sun: mix3(a.sun, b.sun, t),
            deep: mix(a.deep, b.deep, t),
        }
    }

    /// World `world` at the continuous time of day `tod` (WorldState::tod_progress, 0..4: it
    /// follows the eased sky transition, so the look changes with the sky)
    pub fn at(world: usize, tod: f32) -> Look {
        let row = &TABLE[world.min(2)];
        let t = tod.clamp(0.0, 4.0);
        let i = (t.floor() as usize).min(3);
        Look::lerp(&row[i], &row[i + 1], t - i as f32)
    }
}

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// tint - 1 (0 for no tint)
fn delta(c: [f32; 3], w: f32) -> [f32; 4] {
    [c[0] - 1.0, c[1] - 1.0, c[2] - 1.0, w]
}

/// The full moon's direction: opposite the sun's azimuth, MOON_ELEVATION_DEG up
pub fn moon_dir(sun: Vec3) -> Vec3 {
    let flat = Vec3::new(-sun.x, 0.0, -sun.z);
    let h = if flat.length() > 1e-4 { flat.normalize() } else { Vec3::new(0.0, 0.0, 1.0) };
    let (s, c) = MOON_ELEVATION_DEG.to_radians().sin_cos();
    (h * c + Vec3::UP * s).normalize()
}

/// Fill the look fields of `params` (after world::apply_visuals: it tints the cave haze colour
/// set there) for world `world` at time of day `tod`; `fov_deg` / `internal_h`: the camera's
/// vertical field of view and the internal height (the moon's edge width). `on` false: leave
/// everything as it is - the v1.1.0 image.
pub fn fill(params: &mut FrameParams, world: usize, tod: f32, fov_deg: f32, internal_h: u32, on: bool) {
    if !on {
        return;
    }
    let l = Look::at(world, tod);
    let halo_luma = luma(l.halo).max(1e-3);
    let halo = [l.halo[0] / halo_luma, l.halo[1] / halo_luma, l.halo[2] / halo_luma];
    params.look_bloom = [l.soft, l.wide, WIDE_START, 1.0 / WIDE_DIST];
    params.look_halo = delta(halo, SHARPEN_FADE);
    params.look_split = [l.shadow[0], l.shadow[1], l.high[0], l.high[1]];
    params.look_tone = [l.chroma, l.deepen, GRAIN, 1.0];
    let rad_per_px = 2.0 * (fov_deg.to_radians() * 0.5).tan() / internal_h.max(1) as f32;
    params.look_sky = delta(l.zenith, rad_per_px);
    params.look_fog = delta(l.fog, 0.0);
    for (c, t) in params.abyss_fog_color.iter_mut().zip(l.abyss) {
        *c *= t;
    }
    let sun = Vec3::new(params.sun_dir[0], params.sun_dir[1], params.sun_dir[2]);
    params.moon_dir_amt = if l.moon > 0.0 { moon_dir(sun).to4(l.moon) } else { [0.0; 4] };
    params.look_light = delta(l.sun, l.deep);
    let ramp = (l.glow_lum[1] - l.glow_lum[0]).max(1e-3);
    params.look_glow = [l.glow, l.glow_lum[0], if l.glow > 0.0 { 1.0 / ramp } else { 0.0 }, l.shade_gate];
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = include_str!("../shaders/fractal_voxel.hlsl");
    const PARAMS_HLSL: &str = include_str!("../shaders/frame_params.hlsli");

    /// `static const float NAME = value;` from the shader
    fn shader_f32(name: &str) -> f32 {
        let line = SRC
            .lines()
            .find(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                w.len() > 4 && w[0] == "static" && w[1] == "const" && w[2] == "float" && w[3] == name && w[4] == "="
            })
            .unwrap_or_else(|| panic!("{name} in the shader"));
        line.split('=').nth(1).unwrap().split(';').next().unwrap().trim().parse().unwrap_or_else(|_| panic!("{name}: number"))
    }

    fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }

    fn all_looks() -> impl Iterator<Item = (usize, usize, &'static Look)> {
        TABLE.iter().enumerate().flat_map(|(w, row)| row.iter().enumerate().map(move |(p, l)| (w, p, l)))
    }

    fn sample_params() -> FrameParams {
        let mut p = FrameParams { abyss_fog_color: [0.1, 0.16, 0.26, 1.0], ..Default::default() };
        p.sun_dir = [0.3, 0.1, -0.95, 0.0];
        p
    }

    /// Off (and the neutral look): every look field stays 0 and the cave haze colour as it was -
    /// the shader's zero path, the v1.1.0 image
    #[test]
    fn off_is_the_v110_image() {
        let mut p = sample_params();
        let before = p;
        fill(&mut p, 1, 2.5, 60.0, 810, false);
        assert_eq!(p.look_bloom, [0.0; 4]);
        assert_eq!(p.look_halo, [0.0; 4]);
        assert_eq!(p.look_split, [0.0; 4]);
        assert_eq!(p.look_tone, [0.0; 4]);
        assert_eq!(p.look_sky, [0.0; 4]);
        assert_eq!(p.look_fog, [0.0; 4]);
        assert_eq!(p.moon_dir_amt, [0.0; 4]);
        assert_eq!(p.look_light, [0.0; 4]);
        assert_eq!(p.look_glow, [0.0; 4]);
        assert_eq!(p.abyss_fog_color, before.abyss_fog_color);
        assert_eq!(FrameParams::default().look_tone[3], 0.0, "grade off by default");
        // the light shafts go off with the look (main.rs passes gate 0: src/shaft.rs tests that
        // gate 0 leaves both rows 0), and are off by default
        assert_eq!(FrameParams::default().shaft_tint, [0.0; 4]);
        // the shader takes the zero path for each of them
        for guard in [
            "if (_LookBloom.x > 0.0)",
            "if (_LookBloom.y > 0.0)",
            "if (_LookTone.w > 0.5 && !DebugViewActive()) c = GradeOklab(c);",
            "if (_LookTone.z > 0.0)",
            "skyColor = MoonOverSky(skyColor, rd);",
            "return sky * (1.0 - MOON_COVER * disk * saturate(amt)) + (MOON_LUMINANCE * amt) * lerp(glow, MOON_TINT * limb, disk);",
            "wS *= 1.0 - _LookGlow.w * smoothstep(-0.02, 0.03, dot(lab.yz, shDir));",
            "float glow = (DebugViewActive() ? 0.0 : _LookGlow.x) * (t * t * (3.0 - 2.0 * t)) * saturate(2.0 - a);",
            "return c * max(share, glow);",
            "float3 directLight = directAO.rgb * _ShadowIn.Load(int3(id.xy, 0)).x * (1.0 + _LookLight.rgb);",
            "ambient *= 1.0 - _LookLight.w * smoothstep(LOOK_DEEP_FROM, LOOK_DEEP_FULL, -hitPos.y)",
            "skyColor *= lerp(float3(1.0, 1.0, 1.0), 1.0 + _LookSky.rgb, smoothstep(0.02, 0.40, rd.y));",
            "openColor *= 1.0 + _LookFog.rgb;",
            "weight *= 1.0 - _LookHalo.w * smoothstep(CAS_FADE_LO, CAS_FADE_HI, FxaaLuma(maxRGB));",
        ] {
            assert!(SRC.contains(guard), "{guard}");
        }
    }

    /// The veil's bands spread the above-threshold light (color += w (band - bright)); with the
    /// glow's BLOOM_MIX the weights stay well under 1, so no pixel can go negative, and the wide
    /// band keeps to the 0.12 .. 0.20 cap (a depth-unaware band mixed harder makes halos)
    #[test]
    fn veil_weights_are_bounded() {
        let glow = shader_f32("BLOOM_MIX");
        for (w, p, l) in all_looks() {
            let halo_max = l.halo.iter().cloned().fold(0.0f32, f32::max) / luma(l.halo);
            assert!(l.soft >= 0.0 && l.wide >= 0.0);
            assert!(glow + l.soft * halo_max.max(1.0) + l.wide <= 0.75, "world {w} phase {p}");
            assert!((0.10..=0.20).contains(&l.wide), "world {w} phase {p}: wide {}", l.wide);
            assert!(l.soft <= 0.20, "world {w} phase {p}: soft {}", l.soft);
        }
        const { assert!(WIDE_START >= 25.0, "the ball's surroundings stay crisp") };
    }

    /// Halation: luminance-neutral once uploaded; World 1 at midday neutral to cool (a warm one
    /// browns the white edges), warm in World 2 and late in the day
    #[test]
    fn halation_is_neutral_cool_in_world1_midday_and_warm_late() {
        let mut p = sample_params();
        for w in 0..3 {
            for phase in 0..5 {
                fill(&mut p, w, phase as f32, 60.0, 810, true);
                let t = [1.0 + p.look_halo[0], 1.0 + p.look_halo[1], 1.0 + p.look_halo[2]];
                assert!((luma(t) - 1.0).abs() < 1e-4, "world {w} phase {phase}: luma {}", luma(t));
            }
        }
        for phase in [0, 1] {
            let h = W1[phase].halo;
            assert!(h[0] <= h[2], "World 1 phase {phase} is not warm: {h:?}");
        }
        for (w, phase) in [(1, 0), (1, 2), (1, 3), (0, 2), (0, 3), (2, 3)] {
            let h = TABLE[w][phase].halo;
            assert!(h[0] > h[2], "world {w} phase {phase} is warm: {h:?}");
        }
    }

    /// The grain stays within the spec's 0.008 .. 0.015 and is weighted to 0 at black and on
    /// the light tones (CSCAS GrainWeight)
    #[test]
    fn grain_is_faint_and_spares_black_and_white() {
        assert!((0.008..=0.015).contains(&GRAIN));
        let weight = |y: f32| {
            smoothstep(0.0, shader_f32("GRAIN_BLACK"), y) * (1.0 - smoothstep(shader_f32("GRAIN_LIGHT_LO"), shader_f32("GRAIN_LIGHT_HI"), y))
        };
        assert_eq!(weight(0.0), 0.0);
        assert_eq!(weight(0.85), 0.0, "the white walls");
        assert!(weight(0.2) > 0.9);
        assert!(SRC.contains("result += g * _LookTone.z * GrainWeight(y);"));
        assert!(SRC.contains("float GrainWeight(float y) { return smoothstep(0.0, GRAIN_BLACK, y) * (1.0 - smoothstep(GRAIN_LIGHT_LO, GRAIN_LIGHT_HI, y)); }"));
    }

    // ---- CPU mirror of GradeOklab ----

    fn to_oklab(c: [f32; 3]) -> [f32; 3] {
        let l = 0.412_221_47 * c[0] + 0.536_332_55 * c[1] + 0.051_445_99 * c[2];
        let m = 0.211_903_5 * c[0] + 0.680_699_5 * c[1] + 0.107_396_96 * c[2];
        let s = 0.088_302_46 * c[0] + 0.281_718_85 * c[1] + 0.629_978_7 * c[2];
        let (l, m, s) = (l.max(0.0).cbrt(), m.max(0.0).cbrt(), s.max(0.0).cbrt());
        [
            0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        ]
    }

    fn from_oklab(lab: [f32; 3]) -> [f32; 3] {
        let l = lab[0] + 0.396_337_78 * lab[1] + 0.215_803_76 * lab[2];
        let m = lab[0] - 0.105_561_346 * lab[1] - 0.063_854_17 * lab[2];
        let s = lab[0] - 0.089_484_18 * lab[1] - 1.291_485_5 * lab[2];
        let (l, m, s) = (l * l * l, m * m * m, s * s * s);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    fn grade(c: [f32; 3], l: &Look) -> [f32; 3] {
        let mut lab = to_oklab(c);
        let ll = lab[0];
        let ws = smoothstep(shader_f32("GRADE_SHADOW_LO"), shader_f32("GRADE_SHADOW_HI"), ll)
            * (1.0 - smoothstep(shader_f32("GRADE_SHADOW_END_LO"), shader_f32("GRADE_SHADOW_END_HI"), ll));
        let mut wh = smoothstep(shader_f32("GRADE_HIGH_LO"), shader_f32("GRADE_HIGH_HI"), ll) * (1.0 - smoothstep(shader_f32("GRADE_WHITE_LO"), 1.0, ll));
        let hl = (l.high[0] * l.high[0] + l.high[1] * l.high[1]).sqrt().max(1e-6);
        wh *= smoothstep(-0.02, 0.03, (lab[1] * l.high[0] + lab[2] * l.high[1]) / hl);
        let g = 1.0 + l.chroma * smoothstep(0.05, 0.30, ll);
        lab[1] = lab[1] * g + l.shadow[0] * ws + l.high[0] * wh;
        lab[2] = lab[2] * g + l.shadow[1] * ws + l.high[1] * wh;
        lab[0] *= 1.0 - l.deepen * (1.0 - smoothstep(0.05, 0.40, ll));
        from_oklab(lab).map(|v| v.clamp(0.0, 1.0))
    }

    fn close3(a: [f32; 3], b: [f32; 3], eps: f32) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() <= eps)
    }

    /// The Oklab round trip is exact enough, pure black and pure white keep their colour under
    /// every look, a vermilion highlight tint warms the sunlit rock but not a blue sky of the
    /// same lightness, and the shadow tint reaches the shade
    #[test]
    fn grade_keeps_black_and_white_and_follows_the_hue() {
        for c in [[0.2f32, 0.5, 0.8], [0.9, 0.1, 0.05], [0.01, 0.01, 0.02], [0.5, 0.5, 0.5]] {
            assert!(close3(from_oklab(to_oklab(c)), c, 2e-4), "{c:?}");
        }
        for (w, p, l) in all_looks() {
            assert!(close3(grade([0.0; 3], l), [0.0; 3], 1e-6), "world {w} phase {p}: black");
            assert!(close3(grade([1.0; 3], l), [1.0; 3], 2e-3), "world {w} phase {p}: white {:?}", grade([1.0; 3], l));
        }
        let late = &W2[2];
        let rock = [0.62, 0.30, 0.14];
        let sky = to_oklab([0.20, 0.42, 0.85]);
        let rock_lab = to_oklab(rock);
        assert!((rock_lab[0] - sky[0]).abs() < 0.08, "comparable lightness: {} {}", rock_lab[0], sky[0]);
        let rock_out = to_oklab(grade(rock, late));
        let sky_out = to_oklab(grade([0.20, 0.42, 0.85], late));
        assert!(rock_out[1] > rock_lab[1] + 0.008, "the sunlit rock reddens: {rock_out:?}");
        let hue = |lab: [f32; 3]| lab[2].atan2(lab[1]);
        assert!((hue(sky_out) - hue(sky)).abs() < 0.02, "the blue sky keeps its hue");
        // shade: the golden hour's shadow tint pulls a dark rock toward lavender (b down)
        let shade = [0.035, 0.018, 0.012];
        assert!(to_oklab(grade(shade, &W2[3]))[2] < to_oklab(shade)[2] - 0.01);
    }

    /// Looks blend continuously with the time of day; the moon only at the blue hour, opposite
    /// the sun, above the horizon; its edge width is about one pixel of angle
    #[test]
    fn moon_and_blending() {
        assert_eq!(Look::at(1, 2.0), W2[2]);
        assert_eq!(Look::at(0, 4.0), W1[4]);
        let mid = Look::at(1, 2.5);
        assert!((mid.soft - 0.5 * (W2[2].soft + W2[3].soft)).abs() < 1e-6);
        for (w, p, l) in all_looks() {
            assert_eq!(l.moon > 0.0, p == 4, "world {w} phase {p}");
        }
        let sun = Vec3::new(0.3, 0.1, -0.95).normalize();
        let m = moon_dir(sun);
        assert!((m.length() - 1.0).abs() < 1e-5 && m.y > 0.25);
        assert!(m.x * sun.x + m.z * sun.z < 0.0, "opposite azimuth");
        let mut p = sample_params();
        fill(&mut p, 1, 4.0, 60.0, 810, true);
        assert_eq!(p.moon_dir_amt[3], W2[4].moon);
        let px = p.look_sky[3];
        assert!((px - 2.0 * 30f32.to_radians().tan() / 810.0).abs() < 1e-7);
        // the disk spans many pixels, the edge 1.5 .. 2
        let edge = shader_f32("MOON_EDGE_PX");
        assert!((1.5..=2.0).contains(&edge));
        assert!(2.0 * shader_f32("MOON_RADIUS") / px > 15.0);
        // the disk centre stays just under the tone map's shoulder at the blue hour's exposure
        // (1 x the AE correction there, -0.3 .. 0 EV): at 3 it was compressed to a flat white
        for (w, row) in TABLE.iter().enumerate() {
            let exposed = shader_f32("MOON_LUMINANCE") * row[4].moon * 2f32.powf(-0.3);
            assert!((1.0..=1.8).contains(&exposed), "world {w}: {exposed}");
        }
        assert!(shader_f32("MOON_LIMB") >= 0.3, "a visible limb");
        assert!(shader_f32("MOON_RING_WIDTH") < shader_f32("MOON_HALO_WIDTH"), "a narrow ring and a wide halo");
        fill(&mut p, 1, 3.0, 60.0, 810, true);
        assert_eq!(p.moon_dir_amt, [0.0; 4]);
    }

    /// CPU mirror of BloomPrefilter: the share of a pixel (exposed luminance br, resolved alpha
    /// a: 1 near, 2 on the sky) that feeds the bloom
    fn bloom_share(br: f32, a: f32, l: &Look) -> f32 {
        let (thr, knee) = (shader_f32("BLOOM_THRESHOLD"), shader_f32("BLOOM_KNEE"));
        let soft = (br - thr + knee).clamp(0.0, 2.0 * knee);
        let share = (soft * soft / (4.0 * knee + 1e-4)).max(br - thr) / br.max(1e-4);
        let ramp = (l.glow_lum[1] - l.glow_lum[0]).max(1e-3);
        let glow = l.glow * smoothstep(0.0, 1.0, (br - l.glow_lum[0]) / ramp) * (2.0 - a).clamp(0.0, 1.0);
        share.max(glow)
    }

    /// Highlight glow: the sky and the sun bloom exactly as before (alpha 2), the shade and the
    /// mid tones below each look's start stay out (sharp), the sunlit faces above it glow by a
    /// bounded share. World 1's start sits above its noon shade (measured ~0.39 .. 0.42 exposed);
    /// World 2's blue hour has none (it lit the fogged far canyon instead of the rock).
    #[test]
    fn highlight_glow_spares_the_sky_and_the_shade() {
        assert!(SRC.contains("float3 bright = BloomPrefilter(hdr.rgb, hdr.a);"));
        assert!(SRC.contains("float3 c = BloomPrefilter(c4.rgb, c4.a);"));
        for (w, p, l) in all_looks() {
            for br in [0.05f32, 0.3, 0.7, 1.0, 1.5, 3.0, 20.0] {
                assert_eq!(bloom_share(br, 2.0, l), bloom_share(br, 2.0, &NEUTRAL), "world {w} phase {p}: sky at {br}");
                assert!(bloom_share(br, 1.0, l) >= bloom_share(br, 1.0, &NEUTRAL));
            }
            if l.glow == 0.0 {
                continue;
            }
            assert!(l.glow <= 0.35 && l.glow_lum[0] < l.glow_lum[1], "world {w} phase {p}");
            assert_eq!(bloom_share(l.glow_lum[0], 1.0, l), 0.0, "world {w} phase {p}: shade stays out");
            assert!((bloom_share(l.glow_lum[1], 1.0, l) - l.glow).abs() < 1e-6, "world {w} phase {p}: full at the top");
        }
        for (p, l) in W1.iter().enumerate().take(4) {
            assert!(l.glow_lum[0] >= 0.42, "World 1 phase {p}: start {} in the noon shade", l.glow_lum[0]);
        }
        assert_eq!(W2[4].glow, 0.0);
        let mut p = sample_params();
        fill(&mut p, 0, 1.0, 60.0, 810, true);
        assert_eq!(p.look_glow[..3], [W1[1].glow, W1[1].glow_lum[0], 1.0 / (W1[1].glow_lum[1] - W1[1].glow_lum[0])]);
    }

    /// FrameParams and the cbuffer agree on the new rows (the Rust offsets are asserted at
    /// compile time in d3d12.rs; here: the HLSL order and the explicit padding)
    #[test]
    fn cbuffer_rows_in_order() {
        let order = [
            "uint   _DynLightCount;",
            "uint3  _DynLightPad;",
            "float4 _LookBloom;",
            "float4 _LookHalo;",
            "float4 _LookSplit;",
            "float4 _LookTone;",
            "float4 _LookSky;",
            "float4 _LookFog;",
            "float4 _MoonDirAmt;",
            "float4 _LookLight;",
            "float4 _LookGlow;",
            "float4 _ShaftSun;",
            "float4 _ShaftTint;",
            "float4 _WaterParams;",
        ];
        let mut at = 0;
        for f in order {
            let i = PARAMS_HLSL[at..].find(f).unwrap_or_else(|| panic!("{f} after the previous row"));
            at += i + f.len();
        }
    }

    /// The floating origin moves everything by whole 256 m periods (sdf::WORLD_REPEAT_PERIOD):
    /// World 2 / 3's material patterns over x / z (MaterialColour, W2StrataColour) must give
    /// the same albedo there, or the ground's pattern swaps at a shift under the unchanged
    /// shape and light. Every lattice noise there wraps its n cells per period and every sine
    /// runs whole cycles per period: each call, mirrored, is the same at p and after shifts.
    #[test]
    fn material_patterns_survive_floating_origin_shifts() {
        assert_eq!(shader_f32("WORLD_REPEAT"), crate::sdf::WORLD_REPEAT_PERIOD);
        let start = SRC.find("float3 W2StrataColour(").unwrap();
        let mat = SRC.find("float3 MaterialColour(").unwrap();
        let section = &SRC[start..mat + SRC[mat..].find("\n}").unwrap()];
        for old in ["ValueNoise2D(", "ValueNoise3D(", "Hash31("] {
            assert!(!section.contains(old), "{old} in the material patterns");
        }
        let calls = |name: &str| -> Vec<Vec<String>> {
            section
                .match_indices(name)
                .map(|(i, _)| {
                    let args = &section[i + name.len()..];
                    args[..args.find(')').unwrap()].split(", ").map(str::to_string).collect()
                })
                .collect()
        };
        let noise2 = calls("PatternNoise2D(");
        let noise3 = calls("PatternNoise3D(");
        let sines: Vec<[f64; 2]> = section
            .match_indices("sin(dot(p.xz, ")
            .map(|(i, m)| {
                let rest = &section[i + m.len()..];
                let k = rest.strip_prefix("float2(").expect("sin(dot(p.xz, float2(..) * MAT_CYCLE)");
                let (k, tail) = k.split_once(')').unwrap();
                assert!(tail.starts_with(" * MAT_CYCLE"), "{k}");
                let k: Vec<f64> = k.split(", ").map(|v| v.parse().unwrap()).collect();
                assert!(k.iter().all(|v| v.fract() == 0.0), "{k:?}: whole cycles per period");
                [k[0], k[1]]
            })
            .collect();
        assert_eq!((noise2.len(), noise3.len(), sines.len()), (2, 8, 3));

        fn hash(mut x: u32) -> u32 {
            x ^= x >> 16;
            x = x.wrapping_mul(0x7feb352d);
            x ^= x >> 15;
            x = x.wrapping_mul(0x846ca68b);
            x ^ (x >> 16)
        }
        fn hash3(x: i32, y: i32, z: i32) -> f64 {
            let h = hash((x as u32).wrapping_mul(374761393) ^ (y as u32).wrapping_mul(668265263) ^ (z as u32).wrapping_mul(2147483647));
            (h & 0x00FF_FFFF) as f64 / 16777216.0
        }
        fn grad(x: i32, z: i32) -> [f64; 2] {
            let a = (hash((x as u32).wrapping_mul(374761393) ^ (z as u32).wrapping_mul(668265263)) & 0xFFFF) as f64 * std::f64::consts::TAU / 65536.0;
            [a.cos(), a.sin()]
        }
        let quintic = |f: f64| f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
        let lerp = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let cells = |q: f64, n: i32| {
            let c0 = (q.floor() as i32).rem_euclid(n);
            (c0, (c0 + 1) % n, q - q.floor())
        };
        let num = |s: &str| -> f64 { s.parse().unwrap_or_else(|_| panic!("{s}")) };
        // PatternNoise2D(p.xz, n, offset)
        let pattern2 = |x: f64, z: f64, a: &[String]| {
            let n: i32 = a[1].parse().unwrap();
            let s = n as f64 / 256.0;
            let off = num(&a[2]);
            let ((x0, x1, fx), (z0, z1, fz)) = (cells(x * s + off, n), cells(z * s + off, n));
            let d = |cx: i32, cz: i32, ox: f64, oz: f64| {
                let g = grad(cx, cz);
                g[0] * (fx - ox) + g[1] * (fz - oz)
            };
            let v = lerp(lerp(d(x0, z0, 0.0, 0.0), d(x1, z0, 1.0, 0.0), quintic(fx)), lerp(d(x0, z1, 0.0, 1.0), d(x1, z1, 1.0, 1.0), quintic(fx)), quintic(fz));
            (v * 0.72 + 0.5).clamp(0.0, 1.0)
        };
        // PatternNoise3D(p, n, y, offset), y = "p.y * s" or a constant
        let pattern3 = |p: [f64; 3], a: &[String]| {
            let n: i32 = a[1].parse().unwrap();
            let s = n as f64 / 256.0;
            let y = a[2].strip_prefix("p.y * ").map_or_else(|| num(&a[2]), |k| p[1] * num(k));
            let off = num(&a[3]);
            let ((x0, x1, fx), (z0, z1, fz)) = (cells(p[0] * s + off, n), cells(p[2] * s + off, n));
            let (y0, fy) = ((y + off).floor() as i32, (y + off) - (y + off).floor());
            let (ux, uy, uz) = (quintic(fx), quintic(fy), quintic(fz));
            let row = |cy: i32, cz: i32| lerp(hash3(x0, cy, cz), hash3(x1, cy, cz), ux);
            lerp(lerp(row(y0, z0), row(y0 + 1, z0), uy), lerp(row(y0, z1), row(y0 + 1, z1), uy), uz)
        };
        let cycle = std::f64::consts::TAU / 256.0;
        let mut seed = 0x2545_F491u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f64 / u32::MAX as f64 * 2.0 - 1.0
        };
        for _ in 0..64 {
            let p = [rnd() * 600.0, rnd() * 120.0, rnd() * 600.0];
            // one shift each way on either axis, then several in a row (both axes)
            for (sx, sz) in [(256.0, 0.0), (-256.0, 0.0), (0.0, 256.0), (0.0, -256.0), (512.0, -768.0), (-1280.0, 1024.0)] {
                let q = [p[0] + sx, p[1], p[2] + sz];
                for a in &noise2 {
                    let (here, there) = (pattern2(p[0], p[2], a), pattern2(q[0], q[2], a));
                    assert!((here - there).abs() < 1e-5, "PatternNoise2D{a:?} {p:?} + ({sx}, {sz}): {here} vs {there}");
                }
                for a in &noise3 {
                    let (here, there) = (pattern3(p, a), pattern3(q, a));
                    assert!((here - there).abs() < 1e-5, "PatternNoise3D{a:?} {p:?} + ({sx}, {sz}): {here} vs {there}");
                }
                for k in &sines {
                    let wave = |x: f64, z: f64| ((k[0] * x + k[1] * z) * cycle + 1.3).sin();
                    assert!((wave(p[0], p[2]) - wave(q[0], q[2])).abs() < 1e-5, "{k:?}");
                }
            }
        }
    }
}
