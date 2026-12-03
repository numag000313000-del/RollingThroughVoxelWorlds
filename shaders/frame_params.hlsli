// Shared per-frame constants. Must match `FrameParams` in src/d3d12.rs byte-for-byte.
// Conventions: left-handed world/view (+X right, +Y up, +Z forward),
// NDC y up (+1 = top of screen), z in [0, 1], pixel (0,0) = top-left.
// Matrices are column_major (HLSL default) and used as mul(M, v).
#ifndef FRAME_PARAMS_HLSLI
#define FRAME_PARAMS_HLSLI

cbuffer FrameParams : register(b0)
{
    float4x4 _InvViewProj;
    float4x4 _PrevViewProj;
    float4x4 _PrevInvViewProj;
    float4   _ScreenSize;  // internal res: x w, y h, z 1/w, w 1/h
    float4   _OutputSize;  // full res:     x w, y h, z 1/w, w 1/h
    float4   _SunDir;
    float4   _SkyZenithColor;
    float4   _SkyHorizonColor;
    float4   _AbyssFogColor;

    int   _TerrainType;
    float _VoxelSize;
    float _MaxDistance;
    float _LodDistance;

    int   _FractalIterations;
    int   _FrameIndex;
    int   _ResetHistory;
    int   _EnableGI;

    float _GIIntensity;
    float _FogDensity;
    float _VolumetricIntensity;
    float _ShadowSharpness;

    float _SharpenStrength;
    int   _RenderSky;
    float _TimeSec;
    float _FramePad;           // explicit padding: the float4 rows below start where Rust puts them

    // ---- Phase 3a: dynamic objects ----
    float4 _PlayerPosRadius;   // xyz centre, w radius (0 = hidden)
    float4 _PlayerState;       // x charge 0..1, y speed ratio, z ball visible (0 = hidden), w energy
    float4 _PlayerRotQuat;     // ball orientation (x, y, z, w)
    float4 _ShardBase[4];      // xyz ground pos (beam base), w active
    float4 _ShardCrystal[4];   // xyz crystal centre
    float4 _ShardRot[4];       // crystal orientation quaternion

    // ---- Post ----
    float4 _PostParams;        // x exposure, y speed effect 0..1, z F8 debug view (ENABLE_DEBUG_VIEWS builds)
    float4 _IrrParams;         // x crossfade weight of the next irradiance volume (t14..t16)
    float4 _ExposureParams;    // auto exposure: x dt (0 paused), y reset, z reference exposed log2 luminance, w the world's daylight scene log2 (Purkinje)

    // ---- Dynamic point lights (exp/point-lights; CSResolve, additive, no shadows) ----
    float4 _DynLightPosRad[8]; // xyz position, w radius R (the light ends there)
    float4 _DynLightColor[8];  // rgb linear colour x intensity (w 0)
    uint   _DynLightCount;     // lights in use (0..8; 0 skips them all)
    uint3  _DynLightPad;       // explicit padding: the float4 rows below start at 912, as in Rust

    // ---- Dreamy look (exp/dreamy-post; src/look.rs): every field 0 = the v1.1.0 image ----
    float4 _LookBloom;         // CSToneMap: x narrow-band soft focus weight, y depth-linked wide-band weight (far), z its start (m), w 1 / its distance scale (1/m)
    float4 _LookHalo;          // rgb soft-focus tint - 1 (halation; luminance-neutral), w CSCAS: sharpening fade over bright neighbourhoods 0..1
    float4 _LookSplit;         // CSToneMap: Oklab (a, b) added to the shadows (xy) and to the highlights of their own hue (zw)
    float4 _LookTone;          // CSToneMap: x chroma gain - 1, y shadow deepening 0..1, w grade on (> 0.5); CSCAS: z grain amplitude (display units)
    float4 _LookSky;           // CSResolve sky: rgb clear-sky tint toward the zenith - 1, w radians per internal pixel (the moon's edge)
    float4 _LookFog;           // CSResolve: rgb open-air fog colour tint - 1, w unused
    float4 _MoonDirAmt;        // CSResolve sky: xyz unit direction of the full moon, w its strength (0: none)
    float4 _LookLight;         // CSResolve: rgb direct sunlight tint - 1, w ambient darkening deep underground (World 1) 0..1
    float4 _LookGlow;          // CSBloomDown / CSToneMap: x share of a near sunlit highlight given to the glow (0: none), y where it starts (exposed luminance), z 1 / its ramp width; CSToneMap grade: w hue gate of the shade tint 0..1 (0: every hue)

    // ---- Light shafts (exp/cave-lightshafts; src/shaft.rs): _ShaftTint.w 0 = none ----
    float4 _ShaftSun;          // CSShaftBlur: the direction to the sun in clip space (x, y, w; z unused), the homogeneous point the streaks run from
    float4 _ShaftTint;         // CSToneMap: rgb tint (linear, luminance 1), w strength x gate (0: the shaft passes did not run this frame)

    // ---- Still water on World 1's lowest floor (exp/w1-underground-water; src/water.rs) ----
    float4 _WaterParams;       // CSWater: x gate (blend weight; 0: CSWater did not run and the later passes read Resolved), y ripple time (s, wraps every 100 s, held by F7), z the reflection's share by the eye height over the water (0 at the surface), w the shallow-water waves' weight (0: CSWaterSim holds no state yet)
    // Shallow-water waves (CSWaterSim; src/water.rs). Rows of zeros while the gate is shut
    float4 _WaterGrid;         // CSWaterSim / CSWater: xy the grid's origin cell (x, z: whole cells of WATER_SIM_DX, texel (0, 0)), z steps this frame, w the time since the last step (s: CSWater carries the heights ahead by it)
    float4 _WaterSeg;          // CSWaterSim: the ball's path over this frame's steps (xz from, xz to; m)
    float4 _WaterSrc;          // CSWaterSim: x wake amplitude (m; 0: none), y its width (m), z ring amplitude (m, signed: < 0 a crater), w ring width (m)
    float4 _WaterRing;         // CSWaterSim: xy the ring's centre (x, z; m; the first step of a frame whose flags hold the ring), zw unused
};

// Per-pass root constants (4 x 32-bit)
cbuffer PassParams : register(b1)
{
    int  _StepSize;
    int3 _PassPad;
};

SamplerState s_LinearClamp : register(s0);

// pixel (0,0) = top-left; ro = near-plane point, rd = unit direction
void GetPrimaryRayM(uint2 pixel, float4x4 invViewProj, out float3 ro, out float3 rd)
{
    float2 uv  = (float2(pixel) + 0.5) * _ScreenSize.zw;
    float2 ndc = float2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    float4 pNear = mul(invViewProj, float4(ndc, 0.0, 1.0)); pNear /= pNear.w;
    float4 pFar  = mul(invViewProj, float4(ndc, 1.0, 1.0)); pFar  /= pFar.w;
    ro = pNear.xyz;
    rd = normalize(pFar.xyz - pNear.xyz);
}

void GetPrimaryRay(uint2 pixel, out float3 ro, out float3 rd)
{
    GetPrimaryRayM(pixel, _InvViewProj, ro, rd);
}

// world position -> previous-frame uv (top-left origin)
float2 ReprojectToPrevUv(float3 worldPos)
{
    float4 prevClip = mul(_PrevViewProj, float4(worldPos, 1.0));
    float2 prevNdc  = prevClip.xy / prevClip.w;
    return float2(prevNdc.x * 0.5 + 0.5, 0.5 - prevNdc.y * 0.5);
}

#endif
