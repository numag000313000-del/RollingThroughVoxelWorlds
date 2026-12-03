//! D3D12 compute-only renderer: device, swap chain, intermediate targets (internal 0.75x /
//! full 1.0x), one shared root signature, per-dispatch descriptor tables, resize handling.

use std::ffi::c_void;
use std::mem::{size_of, ManuallyDrop};

use windows::core::{IUnknown, Interface, Result};
use windows::Win32::Foundation::{CloseHandle, BOOL, HANDLE, HWND};
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT, DXGI_FORMAT_R16_FLOAT, DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8_UNORM, DXGI_FORMAT_UNKNOWN,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory4, IDXGIFactory5, IDXGIOutput, IDXGISwapChain3,
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG,
    DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING, DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

use crate::math::Mat4;

pub const FRAME_COUNT: u32 = 2;
pub const INTERNAL_SCALE: f32 = 0.75;
const SRV_TABLE_SIZE: u32 = 8; // t0..t7
const UAV_TABLE_SIZE: u32 = 5; // u0..u4
const GPU_HEAP_SIZE: u32 = 1024; // descriptor-table ring per in-flight frame slot

/// Baked terrain volumes (static terrain, XZ period 256 m): 1 m texels covering
/// x, z in [0, 256) (wrapped) and y in [VOL_Y0, VOL_Y0 + VOL_H). Must match the shader.
pub const VOL_W: u32 = 256;
pub const VOL_H: u32 = 192;
pub const VOL_D: u32 = 256;
/// Bake kernels run 4x4x4 threads per group
const VOL_GROUP: u32 = 4;
/// Irradiance volume (L1 SH, one RGBA16F texture per colour channel): 2 m probes over the
/// same world range as the SDF volume
pub const IRR_W: u32 = 128;
pub const IRR_H: u32 = 96;
pub const IRR_D: u32 = 128;
/// Irradiance volume sets (src/irradiance.rs: shown + two build sets)
pub const IRR_SETS: usize = 3;
/// Root table t9..t16: sdf, sky, cur.r, cur.g, cur.b, next.r, next.g, next.b
const VOL_TABLE_SIZE: u32 = 8;
/// Persistent shader-visible descriptors after the per-slot rings (tables are contiguous):
///  [0..72)   root table t9..t16 for every (cur, next) pair of irradiance sets (cur * 3 + next)
///  [72..77)  UAV u0..u4 for CSBakeSdf: sdf + 4 null
///  [77..82)  UAV for CSBakeSkyVis: sky + 4 null
///  [82..97)  UAV for the irradiance build kernels writing set s: s.r, s.g, s.b + 2 null
const VOL_DESC_BASE: u32 = GPU_HEAP_SIZE * FRAME_COUNT;
const DESC_FRONT: u32 = 0;
const DESC_BAKE_SDF: u32 = VOL_TABLE_SIZE * (IRR_SETS * IRR_SETS) as u32;
const DESC_BAKE_SKY: u32 = DESC_BAKE_SDF + UAV_TABLE_SIZE;
const DESC_WRITE: u32 = DESC_BAKE_SKY + UAV_TABLE_SIZE;
const VOL_DESC_COUNT: u32 = DESC_WRITE + UAV_TABLE_SIZE * IRR_SETS as u32;
const D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING: u32 = 0x1688;

/// The irradiance build kernels: the gather of a background chunk (a thread per ray), the
/// same gather for the whole volume at a world load (a thread per probe), the smoothing
pub struct IrrPipelines {
    pub update: ID3D12PipelineState,
    pub bake: ID3D12PipelineState,
    pub smooth: ID3D12PipelineState,
}

/// Must match `cbuffer FrameParams` in shaders/frame_params.hlsli.
#[repr(C, align(256))]
#[derive(Clone, Copy, Default)]
pub struct FrameParams {
    pub inv_view_proj: Mat4,
    pub prev_view_proj: Mat4,
    pub prev_inv_view_proj: Mat4,
    pub screen_size: [f32; 4],
    pub output_size: [f32; 4],
    pub sun_dir: [f32; 4],
    pub sky_zenith_color: [f32; 4],
    pub sky_horizon_color: [f32; 4],
    pub abyss_fog_color: [f32; 4],

    pub terrain_type: i32,
    pub voxel_size: f32,
    pub max_distance: f32,
    pub lod_distance: f32,

    pub fractal_iterations: i32,
    pub frame_index: i32,
    pub reset_history: i32,
    pub enable_gi: i32,

    pub gi_intensity: f32,
    pub fog_density: f32,
    pub volumetric_intensity: f32,
    pub shadow_sharpness: f32,

    pub sharpen_strength: f32,
    pub render_sky: i32,
    pub time_sec: f32,
    /// Completes the 16-byte row: HLSL starts the float4 below on a new row, repr(C) would not
    pub _pad: f32,

    // ---- Phase 3a: dynamic objects ----
    /// xyz: centre, w: radius (0 = hidden)
    pub player_pos_radius: [f32; 4],
    /// x: charge 0..1, y: speed ratio, z: ball visible (0 = hidden by the near plane), w: energy
    pub player_state: [f32; 4],
    /// Ball orientation quaternion (x, y, z, w)
    pub player_rot_quat: [f32; 4],
    /// xyz: ground position (beam base), w: 1 = active, 0 = collected
    pub shard_base: [[f32; 4]; 4],
    /// xyz: crystal centre (with bob), w: reserved
    pub shard_crystal: [[f32; 4]; 4],
    /// Crystal orientation quaternions
    pub shard_rot: [[f32; 4]; 4],

    // ---- Post ----
    /// x: exposure, y: speed effect 0..1 (lens distortion / radial blur), z: F8 debug view
    /// (development builds; the release shaders have no debug views), w: reserved
    pub post_params: [f32; 4],
    /// x: cross-fade weight of the next time of day's irradiance volume (t14..t16)
    pub irr_params: [f32; 4],
    /// Auto exposure: x frame time (0 while paused), y 1 = reset (jump to the target), z the
    /// reference exposed log2 luminance of this world and time of day
    pub exposure_params: [f32; 4],

    // ---- Dynamic point lights (src/dynlights.rs; CSResolve) ----
    /// xyz position, w radius (the light ends there)
    pub dyn_light_pos_rad: [[f32; 4]; 8],
    /// rgb linear colour x intensity, w 0
    pub dyn_light_color: [[f32; 4]; 8],
    /// Lights in use (0..8; 0 skips them all)
    pub dyn_light_count: u32,
    /// Completes the row: HLSL starts the float4 below at 912, repr(C) would put it at 900
    pub _dyn_pad: [u32; 3],

    // ---- Dreamy look (src/look.rs; exp/dreamy-post). All zero = the v1.1.0 image ----
    /// CSToneMap: x narrow-band soft focus weight, y depth-linked wide-band weight (far), z its
    /// start (m), w 1 / its distance scale (1/m)
    pub look_bloom: [f32; 4],
    /// rgb soft-focus tint - 1 (halation), w CSCAS sharpening fade over bright neighbourhoods
    pub look_halo: [f32; 4],
    /// Oklab (a, b) added to the shadows (xy) and to the highlights of their own hue (zw)
    pub look_split: [f32; 4],
    /// x chroma gain - 1, y shadow deepening, z grain amplitude (CSCAS), w grade on (> 0.5)
    pub look_tone: [f32; 4],
    /// rgb clear-sky tint toward the zenith - 1, w radians per internal pixel (the moon's edge)
    pub look_sky: [f32; 4],
    /// rgb open-air fog colour tint - 1, w unused
    pub look_fog: [f32; 4],
    /// xyz unit direction of the full moon, w its strength (0: none)
    pub moon_dir_amt: [f32; 4],
    /// rgb direct sunlight tint - 1 (CSResolve), w ambient darkening deep underground (World 1)
    pub look_light: [f32; 4],
    /// Highlight glow (bloom extraction of the near sunlit faces): x share, y start (exposed
    /// luminance), z 1 / ramp width; w the grade's hue gate on the shade tint (0: every hue)
    pub look_glow: [f32; 4],

    // ---- Light shafts (src/shaft.rs; exp/cave-lightshafts). w of the tint 0 = none ----
    /// The direction to the sun in clip space (x, y, w; z unused): the homogeneous point the
    /// streaks of CSShaftBlur run from
    pub shaft_sun: [f32; 4],
    /// rgb tint (linear, luminance 1; CSToneMap), w strength x gate (0: the shaft passes are
    /// not recorded this frame and the tone map skips them)
    pub shaft_tint: [f32; 4],

    // ---- Still water on World 1's lowest floor (src/water.rs; exp/w1-underground-water) ----
    /// CSWater: x gate (blend weight; 0: CSWater is not recorded this frame and the later
    /// passes read Resolved), y ripple time (s, wraps every 100 s, held by F7), z the
    /// reflection's share by the eye height over the water (0 at the surface), w the
    /// shallow-water waves' weight (0: CSWaterSim holds no state yet)
    pub water: [f32; 4],
    /// Shallow-water waves (CSWaterSim; src/water.rs), zeros while the gate is shut: xy the
    /// grid's origin cell (x, z), z steps this frame, w the time since the last step (s)
    pub water_grid: [f32; 4],
    /// The ball's path over this frame's steps (xz from, xz to; m)
    pub water_seg: [f32; 4],
    /// x wake amplitude (m), y its width (m), z ring amplitude (m, signed), w ring width (m)
    pub water_src: [f32; 4],
    /// xy the ring's centre (x, z; m), zw unused. The cbuffer ends here: 1168 B (the struct is
    /// padded to its 256 B alignment)
    pub water_ring: [f32; 4],
}

const _: () = assert!(size_of::<FrameParams>() == 1280);
// The HLSL cbuffer packing (frame_params.hlsli, checked against the dxc reflection dump): the
// scalar rows and the float4 / array members after them sit at these offsets
const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(FrameParams, sky_zenith_color) == 240);
    assert!(offset_of!(FrameParams, terrain_type) == 288);
    assert!(offset_of!(FrameParams, time_sec) == 344);
    assert!(offset_of!(FrameParams, player_pos_radius) == 352);
    assert!(offset_of!(FrameParams, shard_base) == 400);
    assert!(offset_of!(FrameParams, post_params) == 592);
    assert!(offset_of!(FrameParams, exposure_params) == 624);
    assert!(offset_of!(FrameParams, dyn_light_pos_rad) == 640);
    assert!(offset_of!(FrameParams, dyn_light_color) == 768);
    assert!(offset_of!(FrameParams, dyn_light_count) == 896);
    assert!(offset_of!(FrameParams, look_bloom) == 912);
    assert!(offset_of!(FrameParams, look_halo) == 928);
    assert!(offset_of!(FrameParams, look_split) == 944);
    assert!(offset_of!(FrameParams, look_tone) == 960);
    assert!(offset_of!(FrameParams, look_sky) == 976);
    assert!(offset_of!(FrameParams, look_fog) == 992);
    assert!(offset_of!(FrameParams, moon_dir_amt) == 1008);
    assert!(offset_of!(FrameParams, look_light) == 1024);
    assert!(offset_of!(FrameParams, look_glow) == 1040);
    assert!(offset_of!(FrameParams, shaft_sun) == 1056);
    assert!(offset_of!(FrameParams, shaft_tint) == 1072);
    assert!(offset_of!(FrameParams, water) == 1088);
    assert!(offset_of!(FrameParams, water_grid) == 1104);
    assert!(offset_of!(FrameParams, water_seg) == 1120);
    assert!(offset_of!(FrameParams, water_src) == 1136);
    assert!(offset_of!(FrameParams, water_ring) == 1152);
};

/// Intermediate textures. Index into `Targets::tex`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum Tex {
    DirectAO,
    RawGI,
    Albedo,
    NormalDepth0,
    NormalDepth1,
    History0,
    History1,
    AtrousTemp,
    Resolved,
    Output,
    /// Denoised sun-disk soft shadow (CSAtrous, 2nd pass)
    ShadowFiltered,
    /// Tone-mapped, display-referred image (CSToneMap) for FXAA / CAS
    Display,
    /// Dual-Kawase bloom chain: down 1/2 .. 1/16 of the internal resolution, up 1/8 .. 1/2
    Bloom1,
    Bloom2,
    Bloom3,
    Bloom4,
    BloomUp1,
    BloomUp2,
    BloomUp3,
    /// Auto-exposure state (1 x 1, RGBA32F), ping-pong: x adapted correction (EV), y target,
    /// z smoothed scene log2 luminance, w this frame's scene log2 luminance
    Exposure0,
    Exposure1,
    /// Light shafts (src/shaft.rs): 1/4 of the internal resolution, one channel, ping-pong
    /// (mask -> 0, blur 0 -> 1 -> 0 -> 1; the tone map reads 1)
    Shaft0,
    Shaft1,
    /// The resolved image with the water (src/water.rs: CSWater, World 1 underground); the later
    /// passes read it instead of Resolved while the water's gate is open
    WaterHdr,
    /// Shallow-water waves (src/water.rs: CSWaterSim): a fixed WATER_SIM_N^2 grid around the
    /// ball, RG16F (x height, y its rate; a pillar cell: y WATER_SIM_SOLID), ping-pong
    WaterSim0,
    WaterSim1,
}
const TEX_COUNT: usize = 26;

impl Tex {
    /// Size for the given output and internal resolutions
    fn size(self, out: (u32, u32), internal: (u32, u32)) -> (u32, u32) {
        let div = match self {
            Tex::Bloom1 | Tex::BloomUp1 => 2,
            Tex::Bloom2 | Tex::BloomUp2 | Tex::Shaft0 | Tex::Shaft1 => 4,
            Tex::Bloom3 | Tex::BloomUp3 => 8,
            Tex::Bloom4 => 16,
            _ => 1,
        };
        if matches!(self, Tex::Exposure0 | Tex::Exposure1) {
            return (1, 1);
        }
        if matches!(self, Tex::WaterSim0 | Tex::WaterSim1) {
            return (crate::water::SIM_N as u32, crate::water::SIM_N as u32);
        }
        let base = if self == Tex::Output { out } else { internal };
        (base.0.div_ceil(div).max(1), base.1.div_ceil(div).max(1))
    }
    fn format(self) -> DXGI_FORMAT {
        match self {
            Tex::Output => DXGI_FORMAT_R8G8B8A8_UNORM,
            // (fp16 stalled the slow adaptation: a step of ~1 % of the gap is below its precision)
            Tex::Exposure0 | Tex::Exposure1 => DXGI_FORMAT_R32G32B32A32_FLOAT,
            Tex::Shaft0 | Tex::Shaft1 => DXGI_FORMAT_R16_FLOAT,
            Tex::WaterSim0 | Tex::WaterSim1 => DXGI_FORMAT_R16G16_FLOAT,
            _ => DXGI_FORMAT_R16G16B16A16_FLOAT,
        }
    }
    const ALL: [Tex; TEX_COUNT] = [
        Tex::DirectAO,
        Tex::RawGI,
        Tex::Albedo,
        Tex::NormalDepth0,
        Tex::NormalDepth1,
        Tex::History0,
        Tex::History1,
        Tex::AtrousTemp,
        Tex::Resolved,
        Tex::Output,
        Tex::ShadowFiltered,
        Tex::Display,
        Tex::Bloom1,
        Tex::Bloom2,
        Tex::Bloom3,
        Tex::Bloom4,
        Tex::BloomUp1,
        Tex::BloomUp2,
        Tex::BloomUp3,
        Tex::Exposure0,
        Tex::Exposure1,
        Tex::Shaft0,
        Tex::Shaft1,
        Tex::WaterHdr,
        Tex::WaterSim0,
        Tex::WaterSim1,
    ];
}

struct Texture {
    res: ID3D12Resource,
    state: D3D12_RESOURCE_STATES,
    w: u32,
    h: u32,
}

pub fn internal_size(out_w: u32, out_h: u32) -> (u32, u32) {
    (
        ((out_w as f32 * INTERNAL_SCALE).round() as u32).max(1),
        ((out_h as f32 * INTERNAL_SCALE).round() as u32).max(1),
    )
}

/// Non-owning copy of a COM pointer for barrier structs (no AddRef / Release).
pub(crate) unsafe fn weak_ref(res: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    std::mem::transmute_copy(res)
}

fn transition_barrier(
    res: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { weak_ref(res) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn uav_barrier(res: &ID3D12Resource) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: unsafe { weak_ref(res) },
            }),
        },
    }
}

/// Per in-flight-frame resources written by the CPU while the other frame may still run
/// on the GPU. GPU-only intermediate textures are shared: one queue executes command lists
/// in submission order, so frame N+1 cannot touch them before frame N is done.
struct FrameSlot {
    allocator: ID3D12CommandAllocator,
    cb: ID3D12Resource,
    cb_ptr: *mut FrameParams,
    hud: ID3D12Resource,
    hud_ptr: *mut u32,
    /// Constants of the irradiance build dispatches (the sun and sky of the time of day being
    /// built, not the one on screen)
    irr_cb: ID3D12Resource,
    irr_cb_ptr: *mut FrameParams,
    fence_value: u64,
}

pub struct Renderer {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    swap_chain: IDXGISwapChain3,
    back_buffers: Vec<ID3D12Resource>,
    tearing_supported: bool,

    root_sig: ID3D12RootSignature,
    cmd_list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    fence_event: HANDLE,
    fence_value: u64,

    slots: Vec<FrameSlot>,
    slot: usize,

    /// CPU-only heap: per texture [SRV, UAV], then null SRV, null UAV.
    cpu_heap: ID3D12DescriptorHeap,
    /// Shader-visible heap: slot k uses [k * GPU_HEAP_SIZE, (k + 1) * GPU_HEAP_SIZE).
    gpu_heap: ID3D12DescriptorHeap,
    desc_inc: u32,
    gpu_cursor: u32,

    targets: Vec<Texture>,
    /// Written as UAV by an earlier dispatch of this frame and not transitioned since
    uav_dirty: [bool; TEX_COUNT],
    pub out_w: u32,
    pub out_h: u32,
    pub internal_w: u32,
    pub internal_h: u32,

    /// Baked distance field (R16_FLOAT, metres) and sky visibility (R8_UNORM) volumes
    vol_sdf: ID3D12Resource,
    vol_sky: ID3D12Resource,
    /// Volumes hold a finished bake and are in the shader-resource state
    vols_readable: bool,
    /// Irradiance SH sets: set s is irr[3 s .. 3 s + 3] (r, g, b). See irradiance.rs.
    irr: Vec<ID3D12Resource>,
    /// Set s is in the shader-resource state (else unordered access)
    irr_srv: [bool; IRR_SETS],
    /// Irradiance sets the shading reads this frame (cur, next)
    irr_display: (usize, usize),
    /// Development builds: GPU pass times and the auto-exposure state for the title
    #[cfg(dev_tools)]
    pub diag: crate::gpu_diag::GpuDiag,
}

impl Renderer {
    pub fn new(hwnd: HWND, width: u32, height: u32) -> Result<Self> {
        unsafe {
            #[cfg(debug_assertions)]
            {
                let mut debug: Option<ID3D12Debug> = None;
                if D3D12GetDebugInterface(&mut debug).is_ok() {
                    if let Some(d) = debug {
                        d.EnableDebugLayer();
                    }
                }
            }

            let factory: IDXGIFactory4 = CreateDXGIFactory1()?;
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(None::<&IUnknown>, D3D_FEATURE_LEVEL_11_0, &mut device)?;
            let device = device.unwrap();

            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })?;

            // Tearing (uncapped present with sync interval 0) for "novsync" measurements
            let tearing_supported = factory.cast::<IDXGIFactory5>().is_ok_and(|f5| {
                let mut allow = BOOL(0);
                f5.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    &mut allow as *mut BOOL as *mut c_void,
                    size_of::<BOOL>() as u32,
                )
                .is_ok()
                    && allow.as_bool()
            });

            let swap_desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: width,
                Height: height,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: FRAME_COUNT,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: Self::swap_flags(tearing_supported).0 as u32,
                ..Default::default()
            };
            let swap_chain: IDXGISwapChain3 = factory
                .CreateSwapChainForHwnd(&queue, hwnd, &swap_desc, None, None::<&IDXGIOutput>)?
                .cast()?;
            // Fullscreen is borderless (F11 / Alt+Enter handled by the app), never DXGI exclusive
            factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)?;

            let root_sig = create_root_signature(&device)?;

            let mut slots = Vec::with_capacity(FRAME_COUNT as usize);
            for _ in 0..FRAME_COUNT {
                let allocator: ID3D12CommandAllocator =
                    device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
                let cb = create_buffer(
                    &device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    size_of::<FrameParams>() as u64,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                )?;
                let mut cb_mapped: *mut c_void = std::ptr::null_mut();
                cb.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut cb_mapped))?;
                let irr_cb = create_buffer(
                    &device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    size_of::<FrameParams>() as u64,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                )?;
                let mut irr_cb_mapped: *mut c_void = std::ptr::null_mut();
                irr_cb.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut irr_cb_mapped))?;
                let hud = create_buffer(
                    &device,
                    D3D12_HEAP_TYPE_UPLOAD,
                    (crate::hud::TOTAL_WORDS * 4) as u64,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                )?;
                let mut hud_mapped: *mut c_void = std::ptr::null_mut();
                hud.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut hud_mapped))?;
                std::ptr::write_bytes(hud_mapped as *mut u32, 0, crate::hud::TOTAL_WORDS);
                slots.push(FrameSlot {
                    allocator,
                    cb,
                    cb_ptr: cb_mapped as *mut FrameParams,
                    hud,
                    hud_ptr: hud_mapped as *mut u32,
                    irr_cb,
                    irr_cb_ptr: irr_cb_mapped as *mut FrameParams,
                    fence_value: 0,
                });
            }

            let cmd_list: ID3D12GraphicsCommandList = device.CreateCommandList(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                &slots[0].allocator,
                None::<&ID3D12PipelineState>,
            )?;
            cmd_list.Close()?;

            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let fence_event = CreateEventW(None, false, false, None)?;
            #[cfg(dev_tools)]
            let diag = crate::gpu_diag::GpuDiag::new(&device, &queue, FRAME_COUNT)?;

            let cpu_heap: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: (TEX_COUNT * 2 + 2) as u32,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })?;
            let gpu_heap: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: GPU_HEAP_SIZE * FRAME_COUNT + VOL_DESC_COUNT,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
            let desc_inc =
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);

            let vol_sdf = create_volume(&device, DXGI_FORMAT_R16_FLOAT, [VOL_W, VOL_H, VOL_D])?;
            let vol_sky = create_volume(&device, DXGI_FORMAT_R8_UNORM, [VOL_W, VOL_H, VOL_D])?;
            // 3 sets x 3 channels x 128 x 96 x 128 x 8 bytes: 113 MB (37.7 MB a set)
            let irr = (0..IRR_SETS * 3)
                .map(|_| create_volume(&device, DXGI_FORMAT_R16G16B16A16_FLOAT, [IRR_W, IRR_H, IRR_D]))
                .collect::<Result<Vec<_>>>()?;

            let mut r = Renderer {
                device,
                queue,
                swap_chain,
                back_buffers: Vec::new(),
                tearing_supported,
                root_sig,
                cmd_list,
                fence,
                fence_event,
                fence_value: 0,
                slots,
                slot: 0,
                cpu_heap,
                gpu_heap,
                desc_inc,
                gpu_cursor: 0,
                targets: Vec::new(),
                uav_dirty: [false; TEX_COUNT],
                out_w: 0,
                out_h: 0,
                internal_w: 0,
                internal_h: 0,
                vol_sdf,
                vol_sky,
                vols_readable: false,
                irr,
                irr_srv: [false; IRR_SETS],
                irr_display: (0, 0),
                #[cfg(dev_tools)]
                diag,
            };
            r.create_null_descriptors();
            r.create_volume_descriptors();
            r.acquire_back_buffers()?;
            r.create_targets(width, height)?;
            Ok(r)
        }
    }

    fn swap_flags(tearing: bool) -> DXGI_SWAP_CHAIN_FLAG {
        if tearing {
            DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
        } else {
            DXGI_SWAP_CHAIN_FLAG(0)
        }
    }

    /// Debug builds: drain and return D3D12 debug-layer messages (validation output).
    #[cfg(debug_assertions)]
    pub fn drain_debug_messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        unsafe {
            let Ok(q) = self.device.cast::<ID3D12InfoQueue>() else {
                out.push("[warning] ID3D12InfoQueue unavailable: debug layer not active".into());
                return out;
            };
            let n = q.GetNumStoredMessages();
            for i in 0..n {
                let mut len = 0usize;
                if q.GetMessage(i, None, &mut len).is_err() || len == 0 {
                    continue;
                }
                let mut buf = vec![0u64; len.div_ceil(8)];
                let msg = buf.as_mut_ptr() as *mut D3D12_MESSAGE;
                if q.GetMessage(i, Some(msg), &mut len).is_ok() {
                    let m = &*msg;
                    let bytes = std::slice::from_raw_parts(
                        m.pDescription,
                        m.DescriptionByteLength.saturating_sub(1),
                    );
                    let text = String::from_utf8_lossy(bytes);
                    out.push(format!("[severity {}] [id {}] {}", m.Severity.0, m.ID.0, text));
                }
            }
            q.ClearStoredMessages();
        }
        out
    }

    /// Upload the HUD font into every slot's HUD buffer (once, before the first frame).
    pub fn write_hud_font(&mut self, words: &[u32]) {
        assert!(words.len() <= crate::hud::FONT_WORDS);
        for s in &self.slots {
            unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), s.hud_ptr, words.len()) };
        }
    }

    pub fn create_pipeline(&self, dxil: &[u8]) -> Result<ID3D12PipelineState> {
        unsafe {
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root_sig),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: dxil.as_ptr() as *const c_void,
                    BytecodeLength: dxil.len(),
                },
                ..Default::default()
            };
            self.device.CreateComputePipelineState(&desc)
        }
    }

    fn cpu_handle(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let base = unsafe { self.cpu_heap.GetCPUDescriptorHandleForHeapStart() };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + (index * self.desc_inc) as usize }
    }

    fn null_srv_index() -> u32 {
        (TEX_COUNT * 2) as u32
    }
    fn null_uav_index() -> u32 {
        (TEX_COUNT * 2 + 1) as u32
    }

    fn create_null_descriptors(&self) {
        unsafe {
            self.device.CreateShaderResourceView(
                None::<&ID3D12Resource>,
                Some(&srv_desc(DXGI_FORMAT_R16G16B16A16_FLOAT)),
                self.cpu_handle(Self::null_srv_index()),
            );
            self.device.CreateUnorderedAccessView(
                None::<&ID3D12Resource>,
                None::<&ID3D12Resource>,
                Some(&uav_desc(DXGI_FORMAT_R16G16B16A16_FLOAT)),
                self.cpu_handle(Self::null_uav_index()),
            );
        }
    }

    /// CPU / GPU handles of persistent descriptor `i` in the shader-visible heap
    fn vol_desc(&self, i: u32) -> (D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE) {
        let idx = VOL_DESC_BASE + i;
        unsafe {
            let c = self.gpu_heap.GetCPUDescriptorHandleForHeapStart();
            let g = self.gpu_heap.GetGPUDescriptorHandleForHeapStart();
            (
                D3D12_CPU_DESCRIPTOR_HANDLE { ptr: c.ptr + (idx * self.desc_inc) as usize },
                D3D12_GPU_DESCRIPTOR_HANDLE { ptr: g.ptr + (idx * self.desc_inc) as u64 },
            )
        }
    }

    fn create_volume_descriptors(&self) {
        let irr_fmt = DXGI_FORMAT_R16G16B16A16_FLOAT;
        let srv = |res: &ID3D12Resource, fmt, i| unsafe {
            self.device.CreateShaderResourceView(res, Some(&srv_desc_3d(fmt)), self.vol_desc(i).0)
        };
        let uav = |res: &ID3D12Resource, fmt, depth, i| unsafe {
            self.device.CreateUnorderedAccessView(
                res,
                None::<&ID3D12Resource>,
                Some(&uav_desc_3d(fmt, depth)),
                self.vol_desc(i).0,
            )
        };
        let null_uav = |i| unsafe {
            self.device.CopyDescriptorsSimple(
                1,
                self.vol_desc(i).0,
                self.cpu_handle(Self::null_uav_index()),
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            )
        };
        for cur in 0..IRR_SETS {
            for next in 0..IRR_SETS {
                let base = DESC_FRONT + (cur * IRR_SETS + next) as u32 * VOL_TABLE_SIZE;
                srv(&self.vol_sdf, DXGI_FORMAT_R16_FLOAT, base);
                srv(&self.vol_sky, DXGI_FORMAT_R8_UNORM, base + 1);
                for c in 0..3 {
                    srv(&self.irr[cur * 3 + c], irr_fmt, base + 2 + c as u32);
                    srv(&self.irr[next * 3 + c], irr_fmt, base + 5 + c as u32);
                }
            }
        }
        // UAV tables are u0..u4: pad with null descriptors
        uav(&self.vol_sdf, DXGI_FORMAT_R16_FLOAT, VOL_D, DESC_BAKE_SDF);
        uav(&self.vol_sky, DXGI_FORMAT_R8_UNORM, VOL_D, DESC_BAKE_SKY);
        for k in 1..UAV_TABLE_SIZE {
            null_uav(DESC_BAKE_SDF + k);
            null_uav(DESC_BAKE_SKY + k);
        }
        for set in 0..IRR_SETS {
            let base = DESC_WRITE + set as u32 * UAV_TABLE_SIZE;
            for c in 0..3 {
                uav(&self.irr[set * 3 + c], irr_fmt, IRR_D, base + c as u32);
            }
            for k in 3..UAV_TABLE_SIZE {
                null_uav(base + k);
            }
        }
    }

    /// GPU handle of the t9..t16 table: volumes, irradiance set `cur` and set `next`
    fn front_table(&self, cur: usize, next: usize) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        self.vol_desc(DESC_FRONT + (cur * IRR_SETS + next) as u32 * VOL_TABLE_SIZE).1
    }

    /// Put irradiance set `set` in the shader-resource (`srv`) or unordered-access state
    fn irr_state(&mut self, set: usize, srv: bool, out: &mut Vec<D3D12_RESOURCE_BARRIER>) {
        if self.irr_srv[set] != srv {
            let (a, b) = (D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let (before, after) = if srv { (b, a) } else { (a, b) };
            for c in 0..3 {
                out.push(transition_barrier(&self.irr[set * 3 + c], before, after));
            }
            self.irr_srv[set] = srv;
        } else if !srv {
            // written again while still a UAV (the next chunk / stage): order the writes
            for c in 0..3 {
                out.push(uav_barrier(&self.irr[set * 3 + c]));
            }
        }
    }

    /// Record one chunk of an irradiance build stage (irradiance.rs): reads set `read`
    /// (t11..t13), writes the chunk of set `write`. The bound constants (root b0) are the
    /// caller's: the sun and sky of the time of day being built. `whole`: a world-load bake
    /// stage over the whole volume (the per-probe gather kernel, faster at that size).
    unsafe fn record_irr_chunk(&mut self, pipes: &IrrPipelines, c: &crate::irradiance::Chunk, whole: bool) {
        let mut barriers = Vec::with_capacity(6);
        self.irr_state(c.read, true, &mut barriers);
        self.irr_state(c.write, false, &mut barriers);
        let cl = &self.cmd_list;
        cl.ResourceBarrier(&barriers);
        let per_ray = c.stage.kernel == crate::irradiance::Kernel::Update && !whole;
        cl.SetPipelineState(match c.stage.kernel {
            crate::irradiance::Kernel::Update if whole => &pipes.bake,
            crate::irradiance::Kernel::Update => &pipes.update,
            crate::irradiance::Kernel::Smooth => &pipes.smooth,
        });
        let consts = c.consts();
        cl.SetComputeRoot32BitConstants(1, 4, consts.as_ptr() as *const c_void, 0);
        cl.SetComputeRootDescriptorTable(5, self.front_table(c.read, c.read));
        cl.SetComputeRootDescriptorTable(3, self.vol_desc(DESC_WRITE + c.write as u32 * UAV_TABLE_SIZE).1);
        if per_ray {
            // a group of 64 threads (one per ray) per probe, or per 4 probes along X
            cl.Dispatch(c.nx * c.stage.rays() / 64, IRR_H, c.nz);
        } else {
            cl.Dispatch(c.nx / VOL_GROUP, IRR_H / VOL_GROUP, c.nz / VOL_GROUP);
        }
    }

    /// Per frame (after begin_frame, before the raymarch): this frame's chunk of the
    /// background build, if any (with `build_params`, the constants of the time of day being
    /// built), then bind the sets the shading reads (`display`: cur faded toward next, the
    /// weight is in the frame constants). Always closes a timing segment.
    pub fn irradiance_work(
        &mut self,
        pipes: &IrrPipelines,
        work: Option<(crate::irradiance::Chunk, &FrameParams)>,
        display: crate::irradiance::Display,
    ) {
        unsafe {
            if let Some((chunk, build_params)) = work {
                let s = &self.slots[self.slot];
                std::ptr::write(s.irr_cb_ptr, *build_params);
                let (irr_cb, cb) = (s.irr_cb.GetGPUVirtualAddress(), s.cb.GetGPUVirtualAddress());
                self.cmd_list.SetComputeRootConstantBufferView(0, irr_cb);
                self.record_irr_chunk(pipes, &chunk, false);
                self.cmd_list.SetComputeRootConstantBufferView(0, cb);
            }
            let mut barriers = Vec::new();
            self.irr_state(display.cur, true, &mut barriers);
            self.irr_state(display.next, true, &mut barriers);
            if !barriers.is_empty() {
                self.cmd_list.ResourceBarrier(&barriers);
            }
            self.irr_display = (display.cur, display.next);
            self.cmd_list.SetComputeRootDescriptorTable(5, self.front_table(display.cur, display.next));
        }
        #[cfg(dev_tools)]
        self.diag.stamp(&self.cmd_list, self.slot);
    }

    /// Bake the terrain volumes for the world described by `params` (terrain type,
    /// iterations, voxel size, the time of day's sun and sky): CSBakeSdf, CSBakeSkyVis reading
    /// the fresh SDF, then the irradiance volume built whole (every stage of irradiance.rs at
    /// once) into sets 0 / 1. Runs at start-up and on a world switch; waits for the GPU (a
    /// short hitch) and records the kernels' GPU times in `bake_ms` / `bake_irr_ms`.
    /// Returns the set holding the finished irradiance volume.
    pub fn bake_volumes(
        &mut self,
        sdf_pso: &ID3D12PipelineState,
        sky_pso: &ID3D12PipelineState,
        irr: &IrrPipelines,
        params: &FrameParams,
    ) -> Result<usize> {
        self.wait_idle()?;
        let groups = [VOL_W / VOL_GROUP, VOL_H / VOL_GROUP, VOL_D / VOL_GROUP];
        unsafe {
            let s = &self.slots[self.slot];
            std::ptr::write(s.cb_ptr, *params);
            s.allocator.Reset()?;
            self.cmd_list.Reset(&s.allocator, None::<&ID3D12PipelineState>)?;
            let cl = &self.cmd_list;
            cl.SetComputeRootSignature(&self.root_sig);
            cl.SetDescriptorHeaps(&[Some(self.gpu_heap.clone())]);
            cl.SetComputeRootConstantBufferView(0, s.cb.GetGPUVirtualAddress());
            cl.SetComputeRootShaderResourceView(4, s.hud.GetGPUVirtualAddress());
            // (CSBakeSkyVis reads the fresh SDF through t9)
            cl.SetComputeRootDescriptorTable(5, self.front_table(0, 0));
            #[cfg(dev_tools)]
            self.diag.bake_stamp(cl, self.slot, 0);
            let srv = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
            let uav = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            if self.vols_readable {
                cl.ResourceBarrier(&[
                    transition_barrier(&self.vol_sdf, srv, uav),
                    transition_barrier(&self.vol_sky, srv, uav),
                ]);
            }
            cl.SetPipelineState(sdf_pso);
            cl.SetComputeRootDescriptorTable(3, self.vol_desc(DESC_BAKE_SDF).1);
            cl.Dispatch(groups[0], groups[1], groups[2]);
            #[cfg(dev_tools)]
            self.diag.bake_stamp(cl, self.slot, 1);
            cl.ResourceBarrier(&[transition_barrier(&self.vol_sdf, uav, srv)]);
            cl.SetPipelineState(sky_pso);
            cl.SetComputeRootDescriptorTable(3, self.vol_desc(DESC_BAKE_SKY).1);
            cl.Dispatch(groups[0], groups[1], groups[2]);
            #[cfg(dev_tools)]
            self.diag.bake_stamp(cl, self.slot, 2);
            cl.ResourceBarrier(&[transition_barrier(&self.vol_sky, uav, srv)]);
        }
        // Irradiance: the whole build at once (one whole-volume chunk per stage), sets 0 / 1
        let mut shown = 0;
        unsafe {
            for (stage, (x0, nx, z0, nz)) in crate::irradiance::build_chunks(crate::irradiance::COLUMNS) {
                let write = stage % 2;
                let chunk = crate::irradiance::Chunk {
                    stage: crate::irradiance::STAGES[stage],
                    step: stage,
                    read: 1 - write,
                    write,
                    x0,
                    nx,
                    z0,
                    nz,
                    phase: 0,
                };
                self.record_irr_chunk(irr, &chunk, true);
                shown = write;
            }
            let mut barriers = Vec::new();
            self.irr_state(shown, true, &mut barriers);
            self.cmd_list.ResourceBarrier(&barriers);
            self.irr_display = (shown, shown);
            let cl = &self.cmd_list;
            #[cfg(dev_tools)]
            self.diag.bake_stamp(cl, self.slot, 3);
            cl.Close()?;
            let list: ID3D12CommandList = cl.cast()?;
            self.queue.ExecuteCommandLists(&[Some(list)]);
        }
        self.wait_idle()?;
        self.vols_readable = true;
        #[cfg(dev_tools)]
        self.diag.read_bake(self.slot);
        Ok(shown)
    }
    fn acquire_back_buffers(&mut self) -> Result<()> {
        self.back_buffers.clear();
        for i in 0..FRAME_COUNT {
            self.back_buffers.push(unsafe { self.swap_chain.GetBuffer(i)? });
        }
        Ok(())
    }

    fn create_targets(&mut self, out_w: u32, out_h: u32) -> Result<()> {
        let (iw, ih) = internal_size(out_w, out_h);
        self.out_w = out_w;
        self.out_h = out_h;
        self.internal_w = iw;
        self.internal_h = ih;
        self.targets.clear();
        self.uav_dirty = [false; TEX_COUNT];

        for (i, t) in Tex::ALL.iter().enumerate() {
            let (w, h) = t.size((out_w, out_h), (iw, ih));
            let state = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
            let res = create_texture(&self.device, w, h, t.format(), state)?;
            unsafe {
                self.device.CreateShaderResourceView(
                    &res,
                    Some(&srv_desc(t.format())),
                    self.cpu_handle(i as u32 * 2),
                );
                self.device.CreateUnorderedAccessView(
                    &res,
                    None::<&ID3D12Resource>,
                    Some(&uav_desc(t.format())),
                    self.cpu_handle(i as u32 * 2 + 1),
                );
            }
            self.targets.push(Texture { res, state, w, h });
        }
        Ok(())
    }

    /// Recreate swap chain buffers and all targets. Caller must skip when w or h is 0.
    pub fn resize(&mut self, out_w: u32, out_h: u32) -> Result<()> {
        if out_w == 0 || out_h == 0 || (out_w == self.out_w && out_h == self.out_h) {
            return Ok(());
        }
        self.wait_idle()?;
        self.back_buffers.clear();
        self.targets.clear();
        unsafe {
            self.swap_chain.ResizeBuffers(
                FRAME_COUNT,
                out_w,
                out_h,
                DXGI_FORMAT_UNKNOWN,
                Self::swap_flags(self.tearing_supported),
            )?;
        }
        self.acquire_back_buffers()?;
        self.create_targets(out_w, out_h)
    }

    /// Full GPU sync: every submitted frame (both slots) has finished.
    pub fn wait_idle(&mut self) -> Result<()> {
        unsafe {
            self.fence_value += 1;
            self.queue.Signal(&self.fence, self.fence_value)?;
            self.wait_fence(self.fence_value)
        }
    }

    unsafe fn wait_fence(&self, value: u64) -> Result<()> {
        if self.fence.GetCompletedValue() < value {
            self.fence.SetEventOnCompletion(value, self.fence_event)?;
            WaitForSingleObject(self.fence_event, INFINITE);
        }
        Ok(())
    }

    /// Start recording a frame: wait only for the frame that last used this slot,
    /// then upload this frame's constants and HUD text into the slot's buffers.
    pub fn begin_frame(&mut self, params: &FrameParams, hud_text: &[u32]) -> Result<()> {
        assert!(crate::hud::FONT_WORDS + hud_text.len() <= crate::hud::TOTAL_WORDS);
        unsafe {
            self.wait_fence(self.slots[self.slot].fence_value)?;
            // the slot's previous frame is complete: its timestamps / exposure are readable now
            #[cfg(dev_tools)]
            self.diag.collect(self.slot);

            let s = &self.slots[self.slot];
            std::ptr::write(s.cb_ptr, *params);
            std::ptr::copy_nonoverlapping(
                hud_text.as_ptr(),
                s.hud_ptr.add(crate::hud::FONT_WORDS),
                hud_text.len(),
            );

            s.allocator.Reset()?;
            self.cmd_list.Reset(&s.allocator, None::<&ID3D12PipelineState>)?;
            self.cmd_list.SetComputeRootSignature(&self.root_sig);
            self.cmd_list.SetDescriptorHeaps(&[Some(self.gpu_heap.clone())]);
            self.cmd_list
                .SetComputeRootConstantBufferView(0, s.cb.GetGPUVirtualAddress());
            self.cmd_list
                .SetComputeRootShaderResourceView(4, s.hud.GetGPUVirtualAddress());
            self.cmd_list.SetComputeRootDescriptorTable(5, self.front_table(self.irr_display.0, self.irr_display.1));
        }
        #[cfg(dev_tools)]
        self.diag.frame_start(&self.cmd_list, self.slot);
        self.gpu_cursor = self.slot as u32 * GPU_HEAP_SIZE;
        self.uav_dirty = [false; TEX_COUNT];
        Ok(())
    }

    fn transition(&mut self, t: Tex, after: D3D12_RESOURCE_STATES, out: &mut Vec<D3D12_RESOURCE_BARRIER>) {
        let tex = &mut self.targets[t as usize];
        if tex.state != after {
            out.push(transition_barrier(&tex.res, tex.state, after));
            tex.state = after;
            self.uav_dirty[t as usize] = false;
        } else if after == D3D12_RESOURCE_STATE_UNORDERED_ACCESS && self.uav_dirty[t as usize] {
            // UAV -> UAV across dispatches (no transition in between): order the writes
            out.push(uav_barrier(&tex.res));
        }
    }

    /// Bind `srvs` to t0.., `uavs` to u0.., the 4 root constants to b1, and dispatch
    /// enough 8x8 groups to cover the internal or full resolution.
    /// Barriers: SRV <-> UAV transitions (which also order the previous writes), plus a
    /// per-resource UAV barrier only when a texture is written again while still a UAV.
    pub fn dispatch(
        &mut self,
        pso: &ID3D12PipelineState,
        srvs: &[Tex],
        uavs: &[Tex],
        pass_consts: [u32; 4],
    ) {
        assert!(srvs.len() <= SRV_TABLE_SIZE as usize && uavs.len() <= UAV_TABLE_SIZE as usize);
        let table_size = SRV_TABLE_SIZE + UAV_TABLE_SIZE;
        let slot_end = (self.slot as u32 + 1) * GPU_HEAP_SIZE;
        assert!(self.gpu_cursor + table_size <= slot_end, "descriptor ring overflow");

        let mut barriers = Vec::with_capacity(srvs.len() + uavs.len());
        for &t in srvs {
            self.transition(t, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, &mut barriers);
        }
        for &t in uavs {
            self.transition(t, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, &mut barriers);
        }

        unsafe {
            let gpu_cpu_base = self.gpu_heap.GetCPUDescriptorHandleForHeapStart();
            let gpu_gpu_base = self.gpu_heap.GetGPUDescriptorHandleForHeapStart();
            let base = self.gpu_cursor;
            for i in 0..table_size {
                let src = if i < SRV_TABLE_SIZE {
                    srvs.get(i as usize)
                        .map(|&t| t as u32 * 2)
                        .unwrap_or(Self::null_srv_index())
                } else {
                    uavs.get((i - SRV_TABLE_SIZE) as usize)
                        .map(|&t| t as u32 * 2 + 1)
                        .unwrap_or(Self::null_uav_index())
                };
                let dst = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: gpu_cpu_base.ptr + ((base + i) * self.desc_inc) as usize,
                };
                self.device.CopyDescriptorsSimple(
                    1,
                    dst,
                    self.cpu_handle(src),
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                );
            }
            self.gpu_cursor += table_size;

            let srv_table = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: gpu_gpu_base.ptr + (base * self.desc_inc) as u64,
            };
            let uav_table = D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: gpu_gpu_base.ptr + ((base + SRV_TABLE_SIZE) * self.desc_inc) as u64,
            };

            if !barriers.is_empty() {
                self.cmd_list.ResourceBarrier(&barriers);
            }
            self.cmd_list.SetPipelineState(pso);
            self.cmd_list.SetComputeRoot32BitConstants(
                1,
                4,
                pass_consts.as_ptr() as *const c_void,
                0,
            );
            self.cmd_list.SetComputeRootDescriptorTable(2, srv_table);
            self.cmd_list.SetComputeRootDescriptorTable(3, uav_table);

            // one thread per texel of the first UAV
            let (w, h) = {
                let t = &self.targets[uavs[0] as usize];
                (t.w, t.h)
            };
            self.cmd_list.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
        }
        #[cfg(dev_tools)]
        self.diag.stamp(&self.cmd_list, self.slot); // per-pass GPU time
        for &t in uavs {
            self.uav_dirty[t as usize] = true;
        }
    }

    /// Development builds: the gated passes of the frame being recorded (the title's per-pass
    /// times)
    #[cfg(dev_tools)]
    pub fn set_pass_layout(&mut self, layout: crate::gpu_diag::PassLayout) {
        self.diag.set_layout(self.slot, layout);
    }

    /// Development builds: copy the auto-exposure state `t` (just written) into this slot's
    /// read-back buffer; it is read when the slot comes round again (`diag.exposure_state`)
    #[cfg(dev_tools)]
    pub fn readback_exposure(&mut self, t: Tex) {
        let mut barriers = Vec::with_capacity(1);
        self.transition(t, D3D12_RESOURCE_STATE_COPY_SOURCE, &mut barriers);
        unsafe { self.cmd_list.ResourceBarrier(&barriers) };
        self.diag.copy_exposure(&self.cmd_list, self.slot, &self.targets[t as usize].res);
    }

    /// Copy `Output` to the current back buffer, submit and present. Does not wait:
    /// the next `begin_frame` only waits for the frame that used its slot two frames ago.
    pub fn end_frame(&mut self, vsync: bool) -> Result<()> {
        unsafe {
            let idx = self.swap_chain.GetCurrentBackBufferIndex() as usize;
            let bb = self.back_buffers[idx].clone();

            let mut barriers = Vec::with_capacity(2);
            self.transition(Tex::Output, D3D12_RESOURCE_STATE_COPY_SOURCE, &mut barriers);
            barriers.push(transition_barrier(
                &bb,
                D3D12_RESOURCE_STATE_PRESENT,
                D3D12_RESOURCE_STATE_COPY_DEST,
            ));
            self.cmd_list.ResourceBarrier(&barriers);

            self.cmd_list
                .CopyResource(&bb, &self.targets[Tex::Output as usize].res);

            self.cmd_list.ResourceBarrier(&[transition_barrier(
                &bb,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_PRESENT,
            )]);

            #[cfg(dev_tools)]
            self.diag.frame_end(&self.cmd_list, self.slot);
            self.cmd_list.Close()?;
            let list: ID3D12CommandList = self.cmd_list.cast()?;
            self.queue.ExecuteCommandLists(&[Some(list)]);

            let (interval, flags) = if vsync {
                (1, DXGI_PRESENT(0))
            } else if self.tearing_supported {
                (0, DXGI_PRESENT_ALLOW_TEARING)
            } else {
                (0, DXGI_PRESENT(0))
            };
            self.swap_chain.Present(interval, flags).ok()?;

            self.fence_value += 1;
            self.queue.Signal(&self.fence, self.fence_value)?;
        }
        self.slots[self.slot].fence_value = self.fence_value;
        self.slot = (self.slot + 1) % FRAME_COUNT as usize;
        Ok(())
    }
}

impl Drop for Renderer {
    fn drop(&mut self) {
        let _ = self.wait_idle();
        unsafe {
            for s in &self.slots {
                s.cb.Unmap(0, None);
                s.hud.Unmap(0, None);
            }
            let _ = CloseHandle(self.fence_event);
        }
    }
}

fn srv_desc(format: DXGI_FORMAT) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            },
        },
    }
}

fn uav_desc(format: DXGI_FORMAT) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
        },
    }
}

fn srv_desc_3d(format: DXGI_FORMAT) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE3D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture3D: D3D12_TEX3D_SRV { MostDetailedMip: 0, MipLevels: 1, ResourceMinLODClamp: 0.0 },
        },
    }
}

fn uav_desc_3d(format: DXGI_FORMAT, depth: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE3D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture3D: D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: depth },
        },
    }
}

/// 3D volume of `dims`, created in the UAV state for the first bake / update
fn create_volume(device: &ID3D12Device, format: DXGI_FORMAT, dims: [u32; 3]) -> Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE3D,
        Width: dims[0] as u64,
        Height: dims[1],
        DepthOrArraySize: dims[2] as u16,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut res: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            None,
            &mut res,
        )?;
    }
    Ok(res.unwrap())
}

fn create_texture(
    device: &ID3D12Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: w as u64,
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let mut res: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut res)?;
    }
    Ok(res.unwrap())
}

pub(crate) fn create_buffer(
    device: &ID3D12Device,
    heap_type: D3D12_HEAP_TYPE,
    size: u64,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: heap_type,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut res: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            state,
            None,
            &mut res,
        )?;
    }
    Ok(res.unwrap())
}

/// Slot 0: CBV b0, Slot 1: 4 root constants b1, Slot 2: SRV table t0..t7,
/// Slot 3: UAV table u0..u4, Slot 4: root SRV t8 (HUD buffer), Slot 5: SRV table t9..t16
/// (baked terrain volumes + the irradiance sets on screen). Static samplers: s0 linear clamp,
/// s1 linear, XZ wrap / Y clamp.
fn create_root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let srv_range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: SRV_TABLE_SIZE,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let uav_range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: UAV_TABLE_SIZE,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let vol_range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: VOL_TABLE_SIZE,
        BaseShaderRegister: 9,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 1,
                    RegisterSpace: 0,
                    Num32BitValues: 4,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &srv_range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &uav_range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 8, RegisterSpace: 0 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &vol_range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 0,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MinLOD: 0.0,
        MaxLOD: D3D12_FLOAT32_MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    // s1: terrain volumes repeat every 256 m in X / Z (wrap), Y is bounded (clamp)
    let vol_sampler = D3D12_STATIC_SAMPLER_DESC {
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        ShaderRegister: 1,
        ..sampler
    };
    let samplers = [sampler, vol_sampler];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        let mut err: Option<ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, Some(&mut err))?;
        let blob = blob.unwrap();
        let bytes = std::slice::from_raw_parts(
            blob.GetBufferPointer() as *const u8,
            blob.GetBufferSize(),
        );
        device.CreateRootSignature(0, bytes)
    }
}
