//! CPU mirror of the r21 post-processing maths in shaders/fractal_voxel.hlsl (auto exposure,
//! Purkinje shift, sky polariser, triangular dither, fp16 stochastic rounding), with the
//! constants read from the shader source, checked for the behaviour the shader relies on.

const SRC: &str = include_str!("../shaders/fractal_voxel.hlsl");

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

// ---- auto exposure (AutoExposureTarget / AutoExposureAdapt) ----

struct Ae {
    deadzone: f32,
    curve: f32,
    min_ev: f32,
    max_ev: f32,
    brighter: f32,
    darker: f32,
}

fn ae() -> Ae {
    Ae {
        deadzone: shader_f32("AE_DEADZONE_EV"),
        curve: shader_f32("AE_CURVE"),
        min_ev: shader_f32("AE_MIN_EV"),
        max_ev: shader_f32("AE_MAX_EV"),
        brighter: shader_f32("AE_SPEED_BRIGHTER"),
        darker: shader_f32("AE_SPEED_DARKER"),
    }
}

fn ae_target(a: &Ae, exposed_ev: f32, ref_ev: f32) -> f32 {
    let off = ref_ev - exposed_ev;
    let off = off.signum() * (off.abs() - a.deadzone).max(0.0);
    (a.curve * off).clamp(a.min_ev, a.max_ev)
}

fn ae_adapt(a: &Ae, prev: f32, target: f32, dt: f32) -> f32 {
    let speed = if target < prev { a.brighter } else { a.darker };
    prev + (target - prev) * (1.0 - (-speed * dt).exp())
}

/// The spec's shape: a shallow slope (0.35 .. 0.45), clamped to about [-0.45, +0.75] EV, and
/// no correction at all for the views the look was tuned on: everything within the dead zone
/// of the reference (the measured usual views: -0.8 .. +1.1 EV, the spawn views up to +0.93)
#[test]
fn exposure_target_is_zero_for_usual_views_shallow_and_clamped() {
    let a = ae();
    assert!((0.35..=0.45).contains(&a.curve), "curve {}", a.curve);
    assert!((a.min_ev - -0.45).abs() < 1e-6 && (a.max_ev - 0.75).abs() < 1e-6);
    assert!(a.deadzone >= 0.93, "the spawn views (+0.93 EV) stay uncorrected");
    for r in [-3.0f32, -1.0, 0.0, 0.7] {
        for off in [-0.93f32, -0.5, 0.0, 0.5, 0.93, a.deadzone] {
            assert_eq!(ae_target(&a, r + off, r), 0.0, "{off} EV off the reference");
        }
        // beyond the dead zone: the slope
        assert!((ae_target(&a, r - (a.deadzone + 0.5), r) - 0.5 * a.curve).abs() < 1e-5);
        assert!((ae_target(&a, r + (a.deadzone + 0.5), r) + 0.5 * a.curve).abs() < 1e-5);
        // far off: the clamps (a white wall filling the screen / a deep cave)
        assert_eq!(ae_target(&a, r + 6.0, r), a.min_ev);
        assert_eq!(ae_target(&a, r - 6.0, r), a.max_ev);
        // where the clamps begin
        let darker_by = a.deadzone + a.max_ev / a.curve;
        let brighter_by = a.deadzone - a.min_ev / a.curve;
        assert!(ae_target(&a, r - darker_by - 0.01, r) == a.max_ev && ae_target(&a, r - darker_by + 0.05, r) < a.max_ev);
        assert!(ae_target(&a, r + brighter_by + 0.01, r) == a.min_ev && ae_target(&a, r + brighter_by - 0.05, r) > a.min_ev);
    }
}

/// Adapting to a brighter view is faster than to a darker one, never overshoots, does not
/// depend on the frame rate, and stands still while paused (dt 0)
#[test]
fn exposure_adaptation_is_asymmetric_monotonic_and_frame_rate_independent() {
    let a = ae();
    assert!(a.brighter > a.darker, "brighter {} darker {}", a.brighter, a.darker);
    // time to cover 63 % of the gap
    let time_to = |from: f32, to: f32| {
        let (mut v, mut t) = (from, 0.0f32);
        while (v - from).abs() < 0.632 * (to - from).abs() {
            v = ae_adapt(&a, v, to, 0.01);
            t += 0.01;
        }
        t
    };
    let into_light = time_to(0.5, -0.4); // the view got brighter: the correction goes down
    let into_dark = time_to(-0.4, 0.5);
    assert!((into_light - 1.0 / a.brighter).abs() < 0.02 && (into_dark - 1.0 / a.darker).abs() < 0.02, "{into_light} {into_dark}");
    // monotonic, no overshoot
    let mut v = 0.0f32;
    for _ in 0..1000 {
        let n = ae_adapt(&a, v, 0.75, 1.0 / 144.0);
        assert!(n >= v && n <= 0.75);
        v = n;
    }
    // 60 FPS vs 240 FPS for one second: the same exposure
    let run = |fps: f32| (0..fps as usize).fold(0.0f32, |v, _| ae_adapt(&a, v, -0.45, 1.0 / fps));
    assert!((run(60.0) - run(240.0)).abs() < 1e-4);
    // paused
    assert_eq!(ae_adapt(&a, 0.3, -0.45, 0.0), 0.3);
    // the shader: a reset jumps straight to the target
    assert!(SRC.contains("float adapted = reset ? target : AutoExposureAdapt(prev.x, target, dt);"));
}

// ---- Purkinje shift ----

fn luma(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// `darkness`: EV the smoothed scene is below its world's daylight level
fn purkinje_amount(darkness: f32, exposed_luma: f32) -> f32 {
    let scene = smoothstep(shader_f32("PURKINJE_DARK_FROM"), shader_f32("PURKINJE_DARK_FULL"), darkness);
    shader_f32("PURKINJE_STRENGTH") * scene * (-exposed_luma / shader_f32("PURKINJE_PIXEL_L0")).exp()
}

fn rod_luma(c: [f32; 3]) -> f32 {
    let x = 0.4124 * c[0] + 0.3576 * c[1] + 0.1805 * c[2];
    let y = luma(c);
    let z = 0.0193 * c[0] + 0.1192 * c[1] + 0.9505 * c[2];
    (y * (1.33 * (1.0 + (y + z) / x.max(1e-6)) - 1.68)).max(0.0) / 2.31
}

/// Daylight-level scenes (up to PURKINJE_DARK_FROM EV below the world's daylight, and any
/// brighter one) get exactly no shift, whatever the pixel; dark scenes a bounded one that
/// fades out for bright pixels (lit openings, Shards); rods weigh blue above red
#[test]
fn purkinje_is_zero_in_daylight_and_bounded_in_the_dark() {
    let from = shader_f32("PURKINJE_DARK_FROM");
    let strength = shader_f32("PURKINJE_STRENGTH");
    assert!(from >= 1.0 && shader_f32("PURKINJE_DARK_FULL") > from && strength <= 0.35);
    assert!(SRC.contains("PurkinjeAmount(_ExposureParams.w - sceneLog2, LuminanceRGB(c))"));
    for darkness in [-3.0f32, 0.0, 0.8, from] {
        for px in [0.0f32, 1e-4, 0.01, 0.5, 4.0] {
            assert_eq!(purkinje_amount(darkness, px), 0.0, "darkness {darkness} pixel {px}");
        }
    }
    let mut last = f32::MAX;
    for px in [0.0f32, 0.01, 0.05, 0.2, 1.0] {
        let k = purkinje_amount(6.0, px);
        assert!(k <= strength + 1e-6 && k <= last);
        last = k;
    }
    assert!(purkinje_amount(6.0, 1.0) < 1e-3, "a lit opening keeps its colour");
    // the rod luminance is the photopic one for a neutral grey (within the XYZ white point),
    // above it for blue light and below it for red
    let grey = [0.2, 0.2, 0.2];
    assert!((rod_luma(grey) / luma(grey) - 1.0).abs() < 0.15);
    let (blue, red) = ([0.05, 0.1, 0.4], [0.4, 0.1, 0.05]);
    assert!(rod_luma(blue) / luma(blue) > 1.5 * rod_luma(red) / luma(red));
}

// ---- sky polariser ----

fn polarizer_amount(rd: [f32; 3], sun: [f32; 3]) -> f32 {
    let c = rd[0] * sun[0] + rd[1] * sun[1] + rd[2] * sun[2];
    (1.0 - c * c) * smoothstep(0.0, 0.35, rd[1]) * smoothstep(0.08, 0.45, sun[1])
}

fn norm(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    [v[0] / l, v[1] / l, v[2] / l]
}

/// Strongest 90 deg from a high sun and high in the sky, within the spec's -8 .. -14 % there;
/// nothing toward the sun, at the horizon, below it, or with a low sun (warm late-day skies)
#[test]
fn polarizer_range() {
    let darken = shader_f32("POLARIZER_DARKEN");
    assert!((0.08..=0.14).contains(&darken), "{darken}");
    let sun = norm([0.0, 0.9, 0.44]);
    // 90 deg from the sun, high up
    let side = norm([1.0, 0.0, 0.0]);
    let up_side = norm([0.6, 0.8 * 0.44 / 0.9 - 0.0, 0.0]);
    let a = polarizer_amount(norm([sun[2], 0.0, -sun[1]]), sun); // perpendicular but on the horizon
    assert!(a < 1e-6, "horizon: {a}");
    assert!(polarizer_amount(sun, sun) < 1e-6, "toward the sun");
    assert!(polarizer_amount(side, sun) < 1e-6, "horizon");
    assert!(polarizer_amount(norm([0.0, -0.5, 1.0]), sun) == 0.0, "below the horizon");
    let high_perp = norm([1.0, 0.5, 0.0]); // dot with sun = 0.9*0.5/|..| ...
    for d in [up_side, high_perp, norm([0.0, 1.0, -2.0])] {
        let p = polarizer_amount(d, sun);
        assert!((0.0..=1.0).contains(&p));
    }
    // the largest effect: 90 deg off a high sun, high in the sky
    let best = (0..200)
        .flat_map(|i| (0..100).map(move |j| (i, j)))
        .map(|(i, j)| {
            let az = i as f32 / 200.0 * std::f32::consts::TAU;
            let el = j as f32 / 100.0 * std::f32::consts::FRAC_PI_2;
            polarizer_amount([el.cos() * az.cos(), el.sin(), el.cos() * az.sin()], sun)
        })
        .fold(0.0f32, f32::max);
    assert!(best > 0.9 && best <= 1.0, "{best}");
    // a low sun (golden / blue hour): no effect anywhere
    let low = norm([0.0, 0.07, 1.0]);
    assert_eq!(polarizer_amount(norm([1.0, 0.6, 0.0]), low), 0.0);
    // the saturation step keeps the luminance: only the darkening changes it
    let sky = [0.25, 0.45, 0.95];
    let l = luma(sky);
    let sat = 1.0 + shader_f32("POLARIZER_SATURATE");
    let out: Vec<f32> = sky.iter().map(|c| (l + (c - l) * sat) * (1.0 - darken)).collect();
    assert!((luma([out[0], out[1], out[2]]) - l * (1.0 - darken)).abs() < 1e-5);
}

// ---- dither and fp16 stochastic rounding ----

fn ign(x: f32, y: f32) -> f32 {
    let f = |v: f32| v - v.floor();
    f(52.982_918 * f(x * 0.067_110_56 + y * 0.005_837_15))
}

fn hash_u01(x: u32, y: u32, frame: u32) -> f32 {
    let mut h = x.wrapping_mul(1973).wrapping_add(y.wrapping_mul(9277)).wrapping_add(frame.wrapping_mul(26699));
    h = (h ^ (h >> 16)).wrapping_mul(0x7feb_352d);
    h = (h ^ (h >> 15)).wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    (h >> 8) as f32 / 16_777_216.0
}

/// The output dither: interleaved gradient noise + an integer hash - zero mean, within one
/// 8-bit step either way, triangular (centre ~44 %, outer quarter ~6 %), new every frame
#[test]
fn dither_is_triangular_and_zero_mean() {
    assert!(SRC.contains("result += (n1 + n2 - 1.0) / 255.0;") && SRC.contains("float n2 = HashU01(id.xy, (uint)_FrameIndex);"));
    for frame in [0u32, 7, 40] {
        let (mut sum, mut centre, mut edge, n) = (0.0f64, 0, 0, 128 * 128);
        for y in 0..128 {
            for x in 0..128 {
                let n1 = ign(x as f32 + 5.588_238 * (frame & 63) as f32, y as f32);
                let n2 = hash_u01(x, y, frame);
                let d = n1 + n2 - 1.0;
                assert!((-1.0..1.0).contains(&d));
                sum += d as f64;
                if d.abs() < 0.25 {
                    centre += 1;
                } else if d.abs() > 0.75 {
                    edge += 1;
                }
            }
        }
        assert!((sum / n as f64).abs() < 0.01, "frame {frame}: mean {}", sum / n as f64);
        eprintln!("frame {frame}: mean {:.4} centre {centre} edge {edge} of {n}", sum / n as f64);
        let (c, e) = (centre as f64 / n as f64, edge as f64 / n as f64);
        assert!((c - 0.4375).abs() < 0.03 && (e - 0.0625).abs() < 0.02, "frame {frame}: centre {c:.3} edge {e:.3}");
    }
}

fn stochastic_round_f16(v: f32, r: f32) -> f32 {
    if v <= 0.0 {
        return 0.0;
    }
    let ulp = (v.log2().floor().max(-14.0) - 10.0).exp2();
    (v / ulp + r).floor() * ulp
}

/// Round-to-nearest-even f32 -> f16 -> f32 (what an RGBA16F store keeps)
fn f16_round_trip(v: f32) -> f32 {
    let bits = v.to_bits();
    let exp = ((bits >> 23) & 0xFF) as i32 - 127;
    if v == 0.0 {
        return 0.0;
    }
    let ulp_exp = exp.max(-14) - 10;
    let ulp = (ulp_exp as f32).exp2();
    let q = v / ulp;
    let fl = q.floor();
    let rounded = if q - fl > 0.5 || (q - fl == 0.5 && (fl as i64) % 2 == 1) { fl + 1.0 } else { fl };
    rounded * ulp
}

/// Every result is exactly an fp16 value (the store keeps it), the expected value is the
/// input, and a slow blend toward a dark target keeps converging where plain rounding stalls
#[test]
fn fp16_stochastic_rounding_is_exact_and_unbiased() {
    let mut seed = 0x1234_abcdu32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed >> 8) as f32 / 16_777_216.0
    };
    for _ in 0..2000 {
        let v = rnd().powf(3.0);
        let q = stochastic_round_f16(v, rnd());
        assert_eq!(f16_round_trip(q), q, "{v} -> {q} is not an fp16 value");
        // the two neighbours on the fp16 grid only
        assert!((q - v).abs() <= (v.log2().floor().max(-14.0) - 10.0).exp2() + 1e-9);
    }
    // unbiased: the mean over the noise is the input
    for v in [0.3f32, 0.0123, 0.000_731, 0.987] {
        let n = 4096;
        let mean = (0..n).map(|i| stochastic_round_f16(v, (i as f32 + 0.5) / n as f32) as f64).sum::<f64>() / n as f64;
        assert!(((mean - v as f64) / v as f64).abs() < 1e-3, "{v}: mean {mean}");
    }
    // the shadow history: 1/32 of the way to a dark target every frame (SHADOW_HISTORY_MIN_ALPHA)
    let (target, alpha) = (0.02f32, 1.0 / 32.0);
    let (mut rtn, mut sr) = (0.9f32, 0.9f32);
    for _ in 0..3000 {
        rtn = f16_round_trip(rtn + (target - rtn) * alpha);
        sr = stochastic_round_f16(sr + (target - sr) * alpha, rnd());
    }
    assert!((sr - target).abs() < 2e-4, "stochastic rounding converged to {sr}");
    assert!((rtn - target).abs() > (sr - target).abs(), "nearest rounding stalls at {rtn}");
}
