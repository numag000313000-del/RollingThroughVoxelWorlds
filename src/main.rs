#![cfg_attr(not(test), windows_subsystem = "windows")]

#[macro_use]
mod sound_params_schema;

mod acoustics;
mod audio;
mod camera;
mod chord_data;
mod d3d12;
mod dynlights;
#[cfg(dev_tools)]
mod dev;
mod dxil;
mod flight;
#[cfg(dev_tools)]
mod gpu_diag;
mod hud;
mod input;
mod irradiance;
mod look;
#[cfg(test)]
mod irradiance_tests;
#[cfg(test)]
mod post_tests;
mod math;
mod physics;
mod player;
mod sdf;
mod shaft;
mod sound_params;
mod synth;
mod water;
mod world;

use std::mem::size_of;
use std::time::{Duration, Instant};

use windows::core::{w, Result, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRect, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect,
    LoadCursorW, MessageBoxW, PeekMessageW, PostQuitMessage, RegisterClassW,
    TranslateMessage, CW_USEDEFAULT, IDC_ARROW, MB_ICONERROR, MB_OK, MSG, PM_REMOVE,
    WINDOW_EX_STYLE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    GetWindowPlacement, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos, GWL_STYLE, HWND_TOP,
    SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER, WINDOWPLACEMENT, WS_POPUP,
};

use acoustics::AcousticProbe;
use audio::{Audio, AudioState};
use camera::OrbitCamera;
use d3d12::{FrameParams, IrrPipelines, Renderer, Tex};
use input::{VK_ESCAPE, VK_F11, VK_LBUTTON, VK_MENU, VK_RBUTTON, VK_RETURN, VK_SPACE};

/// Impact SFX: minimum approach speed (m/s) and re-trigger cooldown (s)
const IMPACT_SFX_MIN_SPEED: f32 = 3.5;
const IMPACT_SFX_COOLDOWN: f32 = 0.07;
use math::{Mat4, Quat, Vec3};
use physics::FixedClock;
use player::{ControlInput, Player, MAX_ENERGY, MAX_STORED_POWER};
use hud::{Align, HudText};
use sdf::Contact;
use irradiance::IrrScheduler;
use synth::AudioEvent;
use world::{Progress, WorldState, SHARDS_PER_WORLD, TIME_PHASES};

/// The window title (fixed in the release exe; development builds show diagnostics there)
const WINDOW_TITLE: PCWSTR = w!("Rolling Through Voxel Worlds");

/// Exposure before tone mapping (Khronos PBR Neutral). 1.0 keeps mid-tones like the Unity build.
const EXPOSURE: f32 = 1.0;

/// Exposure for the current sun height: a high sun is exposed down a little so the white
/// plaster / chalk keep their gradation instead of washing out (the shader also rolls the
/// sun intensity off near the zenith). Full exposure at a low sun (golden / blue hour),
/// 0.88 from LATE AFTERNOON (sun 26 deg) on, MORNING LIGHT included (it was 1.0 there and
/// the sunlit white faces all met at the top of the curve), 0.85 at HIGH NOON.
fn exposure_for_sun(sun_y: f32) -> f32 {
    let s = |a: f32, b: f32| {
        let t = ((sun_y - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    EXPOSURE * (1.0 - 0.12 * s(0.2, 0.45) - 0.03 * s(0.6, 0.95))
}
/// Auto exposure: the exposed log2 mean luminance (CSAutoExposure's measure) the tuned look of
/// each world has in its usual views at each time of day - the reference the correction is
/// taken against (0 there: the art direction is kept; it only moves for unusual views).
/// Measured as the median over a yaw sweep at the spawn; rows World 1..3, columns by sun
/// height: BLUE HOUR (6 deg), GOLDEN HOUR (13), LATE AFTERNOON (26), MORNING (36), HIGH NOON (64)
const AE_REF_SUN_DEG: [f32; 5] = [6.0, 13.0, 26.0, 36.0, 64.0];
/// (r21: scene log2 median of 8 headings at the spawn, paused, sky samples at 0.35, plus
/// log2 of the time-of-day exposure)
const AE_REF_EV: [[f32; 5]; 3] = [
    [-3.22, -2.51, -1.07, -0.95, -1.09],
    [-4.31, -3.44, -3.15, -2.92, -2.79],
    [-3.86, -3.07, -2.43, -1.68, -1.61],
];
/// Each world's daylight scene log2 luminance (mean of MORNING and HIGH NOON, same sweep):
/// the Purkinje shift starts once a scene is PURKINJE_DARK_FROM EV below it
const AE_DAY_SCENE: [f32; 3] = [-0.82, -2.65, -1.44];

/// The reference for a world at the current sun height (piecewise linear between the phases:
/// a time-of-day transition moves it smoothly with the sun)
fn ae_reference_ev(world: usize, sun_y: f32) -> f32 {
    let row = &AE_REF_EV[world.min(2)];
    let e = sun_y.clamp(-1.0, 1.0).asin().to_degrees();
    if e <= AE_REF_SUN_DEG[0] {
        return row[0];
    }
    for k in 1..5 {
        if e <= AE_REF_SUN_DEG[k] {
            let f = (e - AE_REF_SUN_DEG[k - 1]) / (AE_REF_SUN_DEG[k] - AE_REF_SUN_DEG[k - 1]);
            return row[k - 1] + (row[k] - row[k - 1]) * f;
        }
    }
    row[4]
}

/// Time constant for smoothing the speed effect (s)
const SPEED_FX_SMOOTH_S: f32 = 0.3;

/// Speed effect strength 0..1: starts at 60 m/s, log curve, full at 1000 m/s.
fn speed_fx_for(speed: f32) -> f32 {
    ((1.0 + (speed - 60.0).max(0.0) / 80.0).ln() / (1.0f32 + 940.0 / 80.0).ln()).clamp(0.0, 1.0)
}

const INITIAL_WIDTH: u32 = 1280;
const INITIAL_HEIGHT: u32 = 720;
const VOXEL_SIZE: f32 = 0.25;

// VoxelColliderManager (Main.unity): floating origin
const FLOATING_ORIGIN_THRESHOLD: f32 = 512.0;

/// Constants of an irradiance build for time of day `phase` of the loaded world: its sun
/// and sky (the bake and the background builds read nothing else that changes)
fn irr_build_params(ws: &WorldState, phase: usize) -> FrameParams {
    let mut params = FrameParams::default();
    let sky = world::SkyState::for_phase(ws.preset(), &TIME_PHASES[phase]);
    world::apply_visuals(&mut params, ws.preset(), &sky);
    params
}

/// Background irradiance build pace per world (chunk size multiplier; irradiance.rs sizes
/// the chunks for World 1, the dearest; the canyon's probes are cheaper: 2x keeps its
/// worst frame under 0.8 ms, 4x went to 0.94)
const IRR_BUILD_PACE: [u32; 3] = [1, 2, 1];

/// Bake the static terrain volumes (distance field, sky visibility, converged irradiance)
/// for the loaded world (at its first time of day). Returns the irradiance scheduler: it
/// starts building the next time of day's volume in the background.
fn bake_world_volumes(renderer: &mut Renderer, pipes: &Pipelines, ws: &WorldState) -> Result<IrrScheduler> {
    let params = irr_build_params(ws, ws.phase);
    let shown = renderer.bake_volumes(&pipes.bake_sdf, &pipes.bake_skyvis, &pipes.irr, &params)?;
    Ok(IrrScheduler::new(shown, ws.phase, IRR_BUILD_PACE[ws.index]))
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if input::handle_message(hwnd, msg, wparam, lparam) {
        return LRESULT(0);
    }
    match msg {
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_window(width: u32, height: u32) -> Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?.into();
        let class_name = w!("RollingThroughVoxelWorlds");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let mut rect = RECT {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        };
        AdjustWindowRect(&mut rect, WS_OVERLAPPEDWINDOW, false)?;

        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            class_name,
            WINDOW_TITLE,
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            None,
            None,
            hinstance,
            None,
        )
    }
}

/// Borderless fullscreen (WS_POPUP covering the monitor) <-> restored window.
#[derive(Default)]
struct WindowMode {
    fullscreen: bool,
    saved: WINDOWPLACEMENT,
}

impl WindowMode {
    fn toggle(&mut self, hwnd: HWND) {
        unsafe {
            if !self.fullscreen {
                self.saved.length = size_of::<WINDOWPLACEMENT>() as u32;
                let _ = GetWindowPlacement(hwnd, &mut self.saved);
                let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                let r = mi.rcMonitor;
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_FRAMECHANGED | SWP_NOOWNERZORDER,
                );
            } else {
                SetWindowLongPtrW(hwnd, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
                let _ = SetWindowPlacement(hwnd, &self.saved);
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER,
                );
            }
            self.fullscreen = !self.fullscreen;
        }
    }
}

fn client_size(hwnd: HWND) -> (u32, u32) {
    let mut rc = RECT::default();
    let _ = unsafe { GetClientRect(hwnd, &mut rc) };
    ((rc.right - rc.left).max(0) as u32, (rc.bottom - rc.top).max(0) as u32)
}

fn size_vec(w: u32, h: u32) -> [f32; 4] {
    [w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]
}

struct Pipelines {
    raymarch: ID3D12PipelineState,
    temporal: ID3D12PipelineState,
    atrous: ID3D12PipelineState,
    resolve: ID3D12PipelineState,
    cas: ID3D12PipelineState,
    bake_sdf: ID3D12PipelineState,
    bake_skyvis: ID3D12PipelineState,
    irr: IrrPipelines,
    bloom_down: ID3D12PipelineState,
    bloom_up: ID3D12PipelineState,
    tonemap: ID3D12PipelineState,
    auto_exposure: ID3D12PipelineState,
    shaft_mask: ID3D12PipelineState,
    shaft_blur: ID3D12PipelineState,
    water: ID3D12PipelineState,
    water_sim: ID3D12PipelineState,
}

/// Record the frame. `curr` selects the ping-pong half for this frame.
///  irradiance build chunk (only while the next time of day's volume is being built) ->
///  raymarch -> shadow temporal -> shadow filter x2 -> resolve (linear HDR) -> shallow-water
///  steps and water (only with `water`: src/water.rs's gate open) -> auto exposure -> bloom
///  down x4 / up x3 -> light shafts (mask + blur x3, only with `shafts`: src/shaft.rs's gate
///  open) -> tone map -> FXAA / CAS / HUD
fn record_passes(
    r: &mut Renderer,
    p: &Pipelines,
    curr: usize,
    irr_work: Option<(irradiance::Chunk, &FrameParams)>,
    irr_display: irradiance::Display,
    shafts: bool,
    water: Option<water::SimPlan>,
) {
    #[cfg(dev_tools)]
    r.set_pass_layout(gpu_diag::PassLayout {
        sim: water.map_or(0, |s| s.steps as usize),
        water: usize::from(water.is_some()),
        shafts: if shafts { 4 } else { 0 },
    });
    let nd = [Tex::NormalDepth0, Tex::NormalDepth1];
    let hist = [Tex::History0, Tex::History1];
    let prev = 1 - curr;

    r.irradiance_work(&p.irr, irr_work, irr_display);
    r.dispatch(&p.raymarch, &[], &[Tex::DirectAO, Tex::RawGI, Tex::Albedo, nd[curr]], [0; 4]);
    // sun-disk soft shadow (RawGI.a): temporal accumulation, then a 2-pass edge-stopping
    // filter (steps 1, 2); history[curr] stays pure temporal accumulation
    r.dispatch(&p.temporal, &[Tex::RawGI, nd[curr], nd[prev], hist[prev]], &[hist[curr]], [0; 4]);
    r.dispatch(&p.atrous, &[hist[curr], nd[curr]], &[Tex::AtrousTemp], [1, 0, 0, 0]);
    r.dispatch(&p.atrous, &[Tex::AtrousTemp, nd[curr]], &[Tex::ShadowFiltered], [2, 0, 0, 0]);
    // (t4: this frame's normals, for the dynamic lights)
    r.dispatch(
        &p.resolve,
        &[Tex::DirectAO, Tex::RawGI, Tex::Albedo, Tex::ShadowFiltered, nd[curr]],
        &[Tex::Resolved],
        [0; 4],
    );
    // Water on World 1's lowest floor (src/water.rs): only while its gate is open - this
    // frame's shallow-water steps (ping-pong between WaterSim0 / 1; none under F7 or between
    // two 60 Hz steps), then the water, which reads the state the steps left. Every later pass
    // then reads its image instead of Resolved (shut: the v1.2.0 frame, untouched)
    let hdr = if let Some(sim) = water {
        let state = [Tex::WaterSim0, Tex::WaterSim1];
        for i in 0..sim.steps {
            let read = (sim.read + i as usize) % 2;
            r.dispatch(&p.water_sim, &[state[read]], &[state[1 - read]], sim.consts(i));
        }
        r.dispatch(&p.water, &[Tex::Resolved, Tex::Albedo, nd[curr], state[sim.state()]], &[Tex::WaterHdr], [0; 4]);
        Tex::WaterHdr
    } else {
        Tex::Resolved
    };
    // auto exposure: one group, the state ping-pongs with the frame parity (development
    // builds read it back for the title)
    let ae = [Tex::Exposure0, Tex::Exposure1];
    r.dispatch(&p.auto_exposure, &[hdr, ae[prev], Tex::Albedo], &[ae[curr]], [0; 4]);
    #[cfg(dev_tools)]
    r.readback_exposure(ae[curr]);
    // Dual-Kawase bloom on the linear HDR image (the first step applies the soft threshold at
    // this frame's exposure, t2)
    let down = [hdr, Tex::Bloom1, Tex::Bloom2, Tex::Bloom3, Tex::Bloom4];
    for i in 0..4 {
        r.dispatch(&p.bloom_down, &[down[i], down[i], ae[curr]], &[down[i + 1]], [u32::from(i == 0), 0, 0, 0]);
    }
    r.dispatch(&p.bloom_up, &[Tex::Bloom4, Tex::Bloom3], &[Tex::BloomUp3], [0; 4]);
    r.dispatch(&p.bloom_up, &[Tex::BloomUp3, Tex::Bloom2], &[Tex::BloomUp2], [0; 4]);
    r.dispatch(&p.bloom_up, &[Tex::BloomUp2, Tex::Bloom1], &[Tex::BloomUp1], [0; 4]);
    // Light shafts at 1/4 resolution: the sky mask, then the nested blur (strides 1, 4, 16)
    // ping-ponging into Shaft1. Skipped while the gate is shut (`shafts` and the tone map's
    // weight come from the same value, so a skipped frame never reads an old Shaft1)
    if shafts {
        r.dispatch(&p.shaft_mask, &[hdr, Tex::Albedo, ae[curr]], &[Tex::Shaft0], [0; 4]);
        r.dispatch(&p.shaft_blur, &[Tex::Shaft0], &[Tex::Shaft1], [0; 4]);
        r.dispatch(&p.shaft_blur, &[Tex::Shaft1], &[Tex::Shaft0], [1, 0, 0, 0]);
        r.dispatch(&p.shaft_blur, &[Tex::Shaft0], &[Tex::Shaft1], [2, 0, 0, 0]);
    }
    // (t3..t5: the narrow and wide bands for the optical veil, its distance weight in the
    // resolved alpha; t6, t7: the shafts and the hit distance, read only with the gate open)
    r.dispatch(
        &p.tonemap,
        &[hdr, Tex::BloomUp1, ae[curr], Tex::Bloom1, Tex::Bloom2, Tex::BloomUp3, Tex::Shaft1, Tex::Albedo],
        &[Tex::Display],
        [0; 4],
    );
    r.dispatch(&p.cas, &[Tex::Display], &[Tex::Output], [0; 4]);
}
/// HUD layout (Unity: counter top-right at (-36, -28) of a 1920x1080 reference canvas,
/// toast at 86 % height, PlayerController power text at the bottom).
fn build_hud(ws: &WorldState, progress: &Progress, player: &Player, w: u32, h: u32, muted: bool) -> HudText {
    let mut t = HudText::new(w, h);
    let s = t.scale as i32;
    let margin_x = 18 * s;
    let margin_y = 14 * s;
    let lh = t.line_height();
    let white = [255, 255, 255];

    // Top-right: shard counter (this world, all worlds of the session) + time of day
    let counter = format!(
        "SHARDS {} / {}  ALL {} / {}  |  {}{}",
        ws.collected,
        SHARDS_PER_WORLD,
        progress.total(),
        progress.capacity(),
        ws.phase_name(),
        if muted { "  [MUTE]" } else { "" }
    );
    t.add(&counter, w as i32 - margin_x, margin_y, Align::Right, white, 1.0);

    // Top-left: world name + controls
    t.add(&ws.preset().title.to_ascii_uppercase(), margin_x, margin_y, Align::Left, white, 1.0);
    t.add(
        "LMB:MOVE  RMB:CHARGE  SPACE:JUMP  1-3:WORLD  R:RESPAWN  M:MUTE",
        margin_x,
        margin_y + lh,
        Align::Left,
        [225, 232, 240],
        0.85,
    );
    // once all the Shards are in: the first person and the time of day (and the flight
    // controls on a line of their own in the first person)
    if progress.fpv_unlocked {
        let gold = [255, 236, 190];
        let hint = if player.fpv { "F:FPV OFF  T:TIME" } else { "F:FPV  T:TIME" };
        t.add(hint, margin_x, margin_y + 2 * lh, Align::Left, gold, 0.85);
        if player.fpv {
            let flight = "SPACE(AIR):GLIDE  LMB:BOOST (HOLD:ENERGY)  RMB:BRAKE";
            t.add(flight, margin_x, margin_y + 3 * lh, Align::Left, gold, 0.85);
        }
    }

    // Top-centre toast (only after a pickup)
    if let Some(toast) = &ws.toast {
        if let Some(a) = toast.alpha() {
            t.add(&toast.text, w as i32 / 2, (h as f32 * 0.14) as i32, Align::Center, [255, 247, 224], a);
        }
    }

    // Bottom-centre: PlayerController power text (2 lines)
    let mode = if player.flight.active {
        "FLY"
    } else if player.effectively_grounded {
        "GND"
    } else {
        "AIR"
    };
    let state = format!("[{mode}] {}", player.status);
    let stats = format!(
        "Energy: {:.0}/{:.0}  Charge: {:.0}/{:.0}  Speed: {:.1} (Max: {:.1})",
        player.energy,
        MAX_ENERGY,
        player.stored_power,
        MAX_STORED_POWER,
        player.speed(),
        player.shown_max_speed()
    );
    let bottom = h as i32 - margin_y - 8 * s;
    t.add(&state, w as i32 / 2, bottom - lh, Align::Center, white, 1.0);
    t.add(&stats, w as i32 / 2, bottom, Align::Center, white, 1.0);
    t
}

fn run() -> Result<()> {
    // Optional args: "WxH" client size, "novsync" (start with VSync off; V toggles it);
    // development builds also the --bench-* options of src/dev.rs (after these two)
    let (init_w, init_h) = std::env::args()
        .nth(1)
        .and_then(|a| {
            let (w, h) = a.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        })
        .unwrap_or((INITIAL_WIDTH, INITIAL_HEIGHT));
    let mut vsync = !std::env::args().any(|a| a == "novsync");

    let hwnd = create_window(init_w, init_h)?;
    input::register_raw_mouse(hwnd)?;

    let (cw, ch) = client_size(hwnd);
    let mut renderer = Renderer::new(hwnd, cw.max(1), ch.max(1))?;
    // The shaders are packed in the exe (src/dxil.rs): unpack once, build the pipelines (the
    // unpacked DXIL is released after that)
    #[cfg(dev_tools)]
    let unpack_start = Instant::now();
    let code = dxil::unpack()?;
    #[cfg(dev_tools)]
    let mut dev = dev::Dev::new(unpack_start.elapsed().as_secs_f32() * 1000.0);
    let pipes = {
        let pipe = |shader| renderer.create_pipeline(code.get(shader));
        Pipelines {
            raymarch: pipe(dxil::CS_RAYMARCH)?,
            temporal: pipe(dxil::CS_TEMPORAL)?,
            atrous: pipe(dxil::CS_ATROUS)?,
            resolve: pipe(dxil::CS_RESOLVE)?,
            cas: pipe(dxil::CS_CAS)?,
            bake_sdf: pipe(dxil::CS_BAKE_SDF)?,
            bake_skyvis: pipe(dxil::CS_BAKE_SKYVIS)?,
            irr: IrrPipelines {
                update: pipe(dxil::CS_UPDATE_IRR)?,
                bake: pipe(dxil::CS_BAKE_IRR)?,
                smooth: pipe(dxil::CS_SMOOTH_IRR)?,
            },
            bloom_down: pipe(dxil::CS_BLOOM_DOWN)?,
            bloom_up: pipe(dxil::CS_BLOOM_UP)?,
            tonemap: pipe(dxil::CS_TONEMAP)?,
            auto_exposure: pipe(dxil::CS_AUTO_EXPOSURE)?,
            shaft_mask: pipe(dxil::CS_SHAFT_MASK)?,
            shaft_blur: pipe(dxil::CS_SHAFT_BLUR)?,
            water: pipe(dxil::CS_WATER)?,
            water_sim: pipe(dxil::CS_WATER_SIM)?,
        }
    };
    drop(code);
    renderer.write_hud_font(&hud::font_words());
    // Procedural BGM / SFX on its own thread (silent if there is no output device)
    let audio = Audio::start();
    let mut last_impact_sfx = -1.0f32;
    // Enclosure / room size around the ball for the reverb (a few voxel rays per frame)
    let mut probe = AcousticProbe::new();
    // Light-shaft gate of the place the ball is in (World 3 caves, World 1 underground)
    let mut shafts = shaft::Shafts::new();
    // Water on World 1's lowest floor: the ripple clock and the shallow-water state, and the
    // ball's contact with it (rings and splash sounds)
    let mut water = water::Water::new();
    let mut contact = water::Contact::new();
    let mut window_mode = WindowMode::default();

    let mut ws = WorldState::load(0, VOXEL_SIZE);
    // the Shards of this session in every world (and the first-person unlock)
    let mut progress = Progress::default();
    let mut irr_sched = bake_world_volumes(&mut renderer, &pipes, &ws)?;
    let mut player = Player::new(ws.spawn);
    let mut clock = FixedClock::new();
    let mut camera = OrbitCamera::new(player.body.pos);
    let mut contacts: Vec<Contact> = Vec::with_capacity(64);
    // development builds: a --bench-scene run (src/dev.rs) - its world, the ball and the camera
    // fixed there, the sound muted, borderless fullscreen (the monitor's size)
    #[cfg(dev_tools)]
    let mut bench = dev::Bench::from_args()?;
    #[cfg(dev_tools)]
    if let Some(b) = &mut bench {
        if ws.index != b.world() {
            ws = WorldState::load(b.world(), VOXEL_SIZE);
            progress.restore(&mut ws);
            irr_sched = bake_world_volumes(&mut renderer, &pipes, &ws)?;
            dev.world_loaded();
        }
        b.setup(&ws, &mut player, &mut camera, &mut probe);
        if !audio.is_muted() {
            audio.toggle_mute();
        }
        window_mode.toggle(hwnd);
    }

    let mut minimized = false;
    let mut reset_history = true;
    let mut prev_view_proj = Mat4::IDENTITY;
    let mut prev_inv_view_proj = Mat4::IDENTITY;
    let mut frame_index: i32 = 0;
    let mut speed_fx = 0.0f32;

    #[cfg(debug_assertions)]
    let mut debug_log: Vec<String> = Vec::new();

    let start = Instant::now();
    let mut last = Instant::now();

    let mut msg = MSG::default();
    'main: loop {
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    break 'main;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if let Some((w, h)) = input::take_pending_resize() {
            minimized = w == 0 || h == 0;
            if !minimized && (w != renderer.out_w || h != renderer.out_h) {
                renderer.resize(w, h)?;
                reset_history = true;
            }
        }
        if minimized {
            std::thread::sleep(Duration::from_millis(16));
            last = Instant::now();
            continue;
        }
        if input::is_locked() {
            input::clip_cursor_to_client(hwnd);
        }

        let now = Instant::now();
        let dt = (now - last).as_secs_f32().min(0.1);
        last = now;
        let time = start.elapsed().as_secs_f32();
        // development builds: a benchmark run's fixed step and clock (the wall-clock time kept
        // for its log), and no input but Esc
        #[cfg(dev_tools)]
        let wall_dt = dt;
        #[cfg(dev_tools)]
        let (dt, time) = bench.as_mut().map_or((dt, time), |b| b.clock());

        let frame_input = input::take_frame_input();
        if frame_input.pressed(VK_ESCAPE) {
            break 'main;
        }
        #[cfg(dev_tools)]
        let frame_input = if bench.is_some() { dev::no_input() } else { frame_input };
        // Borderless fullscreen toggle: F11 or Alt+Enter
        if frame_input.pressed(VK_F11) || (frame_input.pressed(VK_RETURN) && frame_input.down(VK_MENU)) {
            renderer.wait_idle()?;
            window_mode.toggle(hwnd);
            continue; // WM_SIZE from the style change resizes the swap chain next iteration
        }
        for (vk, idx) in [(b'1', 0usize), (b'2', 1), (b'3', 2)] {
            if frame_input.pressed(vk as usize) && ws.index != idx {
                ws = WorldState::load(idx, VOXEL_SIZE);
                progress.restore(&mut ws);
                irr_sched = bake_world_volumes(&mut renderer, &pipes, &ws)?;
                audio.trigger(AudioEvent::WorldSwitch, idx as f32);
                player.respawn(ws.spawn);
                camera.reset(ws.spawn);
                probe.reset();
                reset_history = true;
                #[cfg(dev_tools)]
                dev.world_loaded();
            }
        }
        if frame_input.pressed(b'M' as usize) {
            audio.toggle_mute();
        }
        // First person (once all the Shards of all the worlds are in)
        if frame_input.pressed(b'F' as usize) && progress.fpv_unlocked {
            let on = !player.fpv;
            player.set_fpv(on);
            camera.set_fpv(on, player.body.pos);
            reset_history = true;
        }
        // T: the next time of day, once all the Shards are in (development builds: always)
        if frame_input.pressed(b'T' as usize) {
            progress.cycle_time(&mut ws, cfg!(dev_tools));
        }
        // (development builds: a benchmark run's scheduled steps)
        #[cfg(dev_tools)]
        if bench.as_ref().is_some_and(|b| b.time_step_due()) {
            progress.cycle_time(&mut ws, true);
        }
        // development builds: K collects every Shard (the first person unlocked at once)
        #[cfg(dev_tools)]
        if frame_input.pressed(b'K' as usize) {
            progress.collect_all(&mut ws);
        }
        if frame_input.pressed(b'R' as usize) {
            player.respawn(ws.spawn);
            camera.reset(ws.spawn);
            probe.reset();
            reset_history = true;
        }
        // VSync on / off (the next present)
        if frame_input.pressed(b'V' as usize) {
            vsync = !vsync;
        }
        // Development builds: N / J / L / G / U / Y / B / H / F7 / F8 (src/dev.rs; T and K
        // are above)
        #[cfg(dev_tools)]
        {
            if dev.keys(&frame_input, &mut ws, &mut player, &mut camera, &mut probe) {
                reset_history = true;
            }
        }

        // PlayerController.Update(): sample input; FixedUpdate runs on the fixed clock
        player.set_input(ControlInput {
            move_held: frame_input.down(VK_LBUTTON),
            move_pressed: frame_input.pressed(VK_LBUTTON),
            charge_held: frame_input.down(VK_RBUTTON),
            release_boost: frame_input.released(VK_RBUTTON),
            jump: frame_input.pressed(VK_SPACE),
        });
        // (development builds: 0 while F7 freezes the simulation)
        #[cfg(dev_tools)]
        let sim_dt = if dev.paused { 0.0 } else { dt };
        #[cfg(not(dev_tools))]
        let sim_dt = dt;
        // (development builds: no steps in a benchmark run - the ball stays on its spot)
        #[cfg(dev_tools)]
        let step_dt = if bench.is_some() { 0.0 } else { sim_dt };
        #[cfg(not(dev_tools))]
        let step_dt = sim_dt;
        for _ in 0..clock.advance(step_dt) {
            let vel_before = player.body.vel;
            if player.fixed_step(camera.forward, &ws.field, &mut contacts) {
                player.respawn(ws.spawn); // fell out of the world
                camera.reset(ws.spawn);
                probe.reset();
            }
            // into / out of World 1's water: a ring, and a splash over the speed threshold (a
            // teleport since the last step only takes the new state)
            let snap = player.take_teleported();
            let (pos, vel) = (player.body.pos, player.body.vel);
            if let Some((splash, sound)) = contact.update(ws.index, pos, player.body.radius, vel_before, vel, time, snap) {
                water.splash(pos, splash);
                if sound {
                    match splash {
                        water::Splash::Entry(v) => audio.trigger(AudioEvent::WaterEntry, v),
                        water::Splash::Exit(v) => audio.trigger(AudioEvent::WaterExit, v),
                    }
                }
            }
        }
        let alpha = clock.alpha();

        // Floating origin (VoxelColliderManager.CheckFloatingOrigin): shift by whole periods
        let period = sdf::WORLD_REPEAT_PERIOD;
        let bp = player.body.pos;
        let sx = if bp.x.abs() > FLOATING_ORIGIN_THRESHOLD { (bp.x / period).round() * period } else { 0.0 };
        let sz = if bp.z.abs() > FLOATING_ORIGIN_THRESHOLD { (bp.z / period).round() * period } else { 0.0 };
        if sx != 0.0 || sz != 0.0 {
            let delta = Vec3::new(-sx, 0.0, -sz);
            player.shift(delta);
            camera.warp(delta);
            ws.shift(delta);
            water.shift(delta);
            // Keep temporal history valid: previous matrices now see the shifted coordinates
            prev_view_proj = prev_view_proj * Mat4::translation(-delta);
            prev_inv_view_proj = Mat4::translation(delta) * prev_inv_view_proj;
            #[cfg(dev_tools)]
            dev.origin_shifted(delta);
        }

        // Shards: animation, pickup (LightShardManager.Update / CollectShard), time-of-day blend
        if ws.update(player.body.pos, sim_dt) > 0 {
            progress.record(&mut ws);
            player.refill_energy();
            audio.trigger(AudioEvent::Shard, ws.collected as f32);
        }

        // Audio: one-shot events from the fixed steps + continuous state
        let ev = player.take_events();
        if ev.jumped {
            audio.trigger(AudioEvent::Jump, 1.0);
        }
        if let Some(charge) = ev.dash {
            audio.trigger(AudioEvent::Dash, charge);
        }
        // the flight: a sound per LMB press, the boost's loop while it burns Energy (not
        // while the simulation is frozen)
        if ev.flight_tap {
            audio.trigger(AudioEvent::FlightTap, 1.0);
        }
        audio.set_flight_boost(player.flight.boosting && sim_dt > 0.0);
        probe.update(&ws.field, player.body.pos, dt);
        // (the state before the impact: a landing in the water reads it with the event)
        audio.set_state(&AudioState {
            speed: player.speed(),
            grounded: player.effectively_grounded,
            charge: player.charge_ratio(),
            world: ws.index as u32,
            tod: ws.tod_progress(),
            focused: input::is_focused(),
            enclosure: probe.enclosure,
            room_size: probe.room_size,
            wet: water::wading(ws.index, player.body.pos.y, player.body.radius),
        });
        if ev.impact >= IMPACT_SFX_MIN_SPEED && time - last_impact_sfx >= IMPACT_SFX_COOLDOWN {
            audio.trigger(AudioEvent::Impact, ev.impact);
            last_impact_sfx = time;
        }

        let ball_pos = player.render_pos(alpha);
        let ball_rot: Quat = player.render_rot(alpha);
        let visual_speed = player.speed();
        camera.aspect = renderer.out_w as f32 / renderer.out_h.max(1) as f32;
        if player.fpv {
            camera.update_fpv(&frame_input, ball_pos, visual_speed, player.flight.active, &ws.field, sim_dt);
        } else {
            camera.update(&frame_input, ball_pos, visual_speed, player.effectively_grounded, &ws.field, sim_dt);
        }
        // (development builds: a benchmark run's fixed camera)
        #[cfg(dev_tools)]
        if let Some(b) = &bench {
            b.place_camera(&mut camera);
        }
        speed_fx += (speed_fx_for(visual_speed) - speed_fx) * (1.0 - (-dt / SPEED_FX_SMOOTH_S).exp());

        let aspect = renderer.out_w as f32 / renderer.out_h as f32;
        // Main.unity Lens: NearClipPlane 0.3, FarClipPlane 3000
        let proj = Mat4::perspective_lh(camera.fov_deg.to_radians(), aspect, camera::NEAR_CLIP, 3000.0);
        let view_proj = proj * camera.view();
        let inv_view_proj = view_proj.inverse();
        if reset_history {
            prev_view_proj = view_proj;
            prev_inv_view_proj = inv_view_proj;
        }

        let mut params = FrameParams {
            inv_view_proj,
            prev_view_proj,
            prev_inv_view_proj,
            screen_size: size_vec(renderer.internal_w, renderer.internal_h),
            output_size: size_vec(renderer.out_w, renderer.out_h),
            frame_index,
            reset_history: reset_history as i32,
            time_sec: time,
            // (first person: radius 0 - no ball, no ball shadow, no reflection of it)
            player_pos_radius: ball_pos.to4(if player.fpv { 0.0 } else { player.body.radius }),
            player_state: [
                player.charge_ratio(),
                (player.speed() / player.shown_max_speed()).min(1.0),
                // z: 0 hides the ball (first person, or the camera so close the near plane
                // would cut into it)
                if !player.fpv && camera.ball_visible(ball_pos) { 1.0 } else { 0.0 },
                player.energy / MAX_ENERGY,
            ],
            player_rot_quat: ball_rot.to4(),
            post_params: [EXPOSURE, speed_fx, 0.0, 0.0],
            ..Default::default()
        };
        // development builds: the F8 debug view (the release shaders have none)
        #[cfg(dev_tools)]
        {
            params.post_params[2] = dev.view as f32;
        }
        for (i, s) in ws.shards.iter().enumerate().take(SHARDS_PER_WORLD) {
            params.shard_base[i] = s.base.to4(if s.active { 1.0 } else { 0.0 });
            params.shard_crystal[i] = s.crystal_center(time).to4(0.0);
            params.shard_rot[i] = s.rotation().to4();
        }
        world::apply_visuals(&mut params, ws.preset(), &ws.sky);
        params.post_params[0] = exposure_for_sun(params.sun_dir[1]);
        // auto exposure: frame time (0 while paused: the state holds), jump to the target after
        // a teleport / world switch / resize, the reference of this world and sun height
        params.exposure_params = [
            sim_dt,
            if reset_history { 1.0 } else { 0.0 },
            ae_reference_ev(ws.index, params.sun_dir[1]),
            AE_DAY_SCENE[ws.index.min(2)],
        ];
        // Dreamy look of this world and time of day (post, sky and fog colour; development
        // builds: G turns it off - the v1.1.0 image)
        #[cfg(dev_tools)]
        let look_on = !dev.look_off;
        #[cfg(not(dev_tools))]
        let look_on = true;
        look::fill(&mut params, ws.index, ws.tod_progress(), camera.fov_deg, renderer.internal_h, look_on);
        // Light shafts (src/shaft.rs): this place's gate (snapped after a warp / respawn / world
        // switch, held by F7), the time of day and the sun's clip vector; off with the look
        // (development builds: also B). shaft_tint.w > 0 records the shaft passes
        if reset_history {
            shafts.reset();
        }
        let shaft_gate = shafts.update(ws.index, player.body.pos.y, probe.enclosure, sim_dt);
        #[cfg(dev_tools)]
        let shafts_on = look_on && !dev.shafts_off;
        #[cfg(not(dev_tools))]
        let shafts_on = look_on;
        let shaft_shown = shaft::fill(&mut params, ws.index, ws.tod_progress(), if shafts_on { shaft_gate } else { 0.0 }, &view_proj);
        #[cfg(not(dev_tools))]
        let _ = shaft_shown; // (the development title shows it)
        // Still water on World 1's lowest floor (src/water.rs): the gate by the camera's depth in
        // World 1, the ripple time (held by F7), the reflection's share by the eye height; off
        // with the look (development builds: also H and the F8 debug views). water[0] > 0
        // records CSWater
        #[cfg(dev_tools)]
        let water_on = look_on && !dev.water_off && dev.view == 0;
        #[cfg(not(dev_tools))]
        let water_on = look_on;
        let water_shown = water.fill(&mut params, ws.index, camera.pos.y, water_on, sim_dt);
        #[cfg(not(dev_tools))]
        let _ = water_shown; // (the development title shows it)
        // its shallow-water steps (none with the gate shut; flat after a warp / respawn / world
        // switch / resize or as the gate opens; held by F7)
        let sim_plan = water.sim(&mut params, ball_pos, player.body.radius, sim_dt, reset_history);
        // (the steps it planned are the ones recorded: the gate shut plans none)
        debug_assert!(params.water[0] > 0.0 || sim_plan.steps == 0);
        // Dynamic point lights near the camera: the uncollected Shards and the charging ball
        // (none away from them)
        dynlights::fill(&mut params, camera.pos, &view_proj, &ws.shards, time, ball_pos, player.charge_ratio());
        // development builds: L turns them off (under F7 the same frame each way)
        #[cfg(dev_tools)]
        if dev.lights_off {
            params.dyn_light_count = 0;
        }
        // Irradiance: this frame's chunk of the next time of day's volume (if any) and the
        // cross-fade toward it while the sky changes
        let (irr_chunk, irr_display) = irr_sched.next(ws.phase, sim_dt);
        params.irr_params[0] = irr_display.blend;
        // (development builds: a benchmark run's --bench-irr-blend=off A/B)
        #[cfg(dev_tools)]
        if let Some(b) = &bench {
            params.irr_params[0] = b.irr_blend(irr_display.blend);
        }
        let irr_params = irr_chunk.map(|c| irr_build_params(&ws, c.phase));
        let hud_text = build_hud(&ws, &progress, &player, renderer.out_w, renderer.out_h, audio.is_muted());

        // (development builds: a benchmark run's PIX capture of this frame)
        #[cfg(dev_tools)]
        if let Some(b) = &mut bench {
            b.before_frame();
        }
        renderer.begin_frame(&params, hud_text.words())?;
        record_passes(
            &mut renderer,
            &pipes,
            (frame_index & 1) as usize,
            irr_chunk.zip(irr_params.as_ref()),
            irr_display,
            params.shaft_tint[3] > 0.0,
            (params.water[0] > 0.0).then_some(sim_plan),
        );
        renderer.end_frame(vsync)?;

        #[cfg(debug_assertions)]
        debug_log.extend(renderer.drain_debug_messages());

        prev_view_proj = view_proj;
        prev_inv_view_proj = inv_view_proj;
        reset_history = false;
        frame_index = frame_index.wrapping_add(1);

        // development builds: statistics and the diagnostic title
        #[cfg(dev_tools)]
        dev.frame_done(hwnd, dt, &renderer, &ws, &player, &camera, &probe, audio.device_ok, params.dyn_light_count, shaft_shown, water_shown);
        // development builds: the benchmark run's log row, and its end
        #[cfg(dev_tools)]
        if let Some(b) = &mut bench {
            let state = dev::BenchFrame {
                phase: ws.phase,
                tod: ws.tod_progress(),
                irr_blend: params.irr_params[0],
                irr_chunk,
                shaft_gate: shaft_shown,
                water_gate: water_shown,
                sun: [params.sun_dir[0], params.sun_dir[1], params.sun_dir[2]],
                wall_dt,
            };
            if b.frame_done(&renderer, state)? {
                break 'main;
            }
        }
    }

    #[cfg(debug_assertions)]
    {
        debug_log.extend(renderer.drain_debug_messages());
        let mut text = format!("D3D12 debug layer messages: {}\n", debug_log.len());
        for m in &debug_log {
            text.push_str(m);
            text.push('\n');
        }
        let _ = std::fs::write("d3d12_debug.log", text);
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        let text = HSTRING::from(format!("Fatal error: {e}"));
        unsafe {
            MessageBoxW(None, &text, WINDOW_TITLE, MB_OK | MB_ICONERROR);
        }
    }
}
