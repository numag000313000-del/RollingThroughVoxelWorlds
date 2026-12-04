// =========================================================================
// Fractal Voxel renderer (D3D12 / DXC cs_6_0 port of Unity FractalVoxelRaymarch.compute)
// GENERATED BODY: helpers between the markers are copied verbatim from the Unity source.
// Conventions (see frame_params.hlsli): left-handed world, pixel (0,0) = top-left.
// =========================================================================
#include "frame_params.hlsli"

// ---- CSRaymarch outputs ----
RWTexture2D<float4> _DirectAOOut    : register(u0); // rgb: direct + sky specular, a: AO
RWTexture2D<float4> _RawGIOut       : register(u1); // rgb: 1spp GI irradiance
RWTexture2D<float4> _AlbedoOut      : register(u2); // rgb: albedo, a: hitT (<= 0 sky)
RWTexture2D<float4> _NormalDepthOut : register(u3); // rgb: world normal, a: hitT

// ---- CSTemporal ----
Texture2D<float4>   _RawGIIn           : register(t0);
Texture2D<float4>   _NormalDepthIn     : register(t1); // also CSAtrous t1
Texture2D<float4>   _PrevNormalDepthIn : register(t2);
Texture2D<float4>   _PrevHistoryIn     : register(t3);
RWTexture2D<float4> _HistoryOut        : register(u0);

// ---- CSAtrous ----
Texture2D<float4>   _FilterIn  : register(t0);
RWTexture2D<float4> _FilterOut : register(u0);

// ---- CSResolve (linear HDR out) ----
Texture2D<float4>   _DirectAOIn       : register(t0); // rgb: sun light w/o soft shadow, a: AO
Texture2D<float4>   _GIIn             : register(t1); // rgb: ambient (RawGI)
Texture2D<float4>   _AlbedoIn         : register(t2);
Texture2D<float4>   _ShadowIn         : register(t3); // r: denoised sun-disk soft shadow
Texture2D<float4>   _ResolveNormalIn  : register(t4); // rgb: this frame's normal (dynamic lights)
RWTexture2D<float4> _PreSharpColorOut : register(u0);

// ---- CSBloomDown / CSBloomUp / CSToneMap ----
Texture2D<float4>   _BloomSrc : register(t0);
Texture2D<float4>   _BloomAdd : register(t1);
RWTexture2D<float4> _BloomOut : register(u0);

// ---- Irradiance volume (L1 SH: one RGBA16F texture per colour channel, c0 cx cy cz) ----
// t11..t13: the volume on screen (or, for the build kernels, the previous build stage);
// t14..t16: the next time of day's finished volume, cross-faded in by _IrrParams.x
Texture3D<float4>   _IrrR : register(t11);
Texture3D<float4>   _IrrG : register(t12);
Texture3D<float4>   _IrrB : register(t13);
Texture3D<float4>   _IrrNextR : register(t14);
Texture3D<float4>   _IrrNextG : register(t15);
Texture3D<float4>   _IrrNextB : register(t16);
RWTexture3D<float4> _IrrOutR : register(u0);
RWTexture3D<float4> _IrrOutG : register(u1);
RWTexture3D<float4> _IrrOutB : register(u2);

// ---- CSAutoExposure (one group): the linear HDR image and the exposure state, ping-pong ----
Texture2D<float4>   _AEHdrIn  : register(t0);
Texture2D<float4>   _AEPrevIn : register(t1);
Texture2D<float4>   _AEAlbedoIn : register(t2); // a: hit distance (<= 0: sky)
RWTexture2D<float4> _AEOut    : register(u0);
// ---- CSBloomDown / CSToneMap: the exposure state of this frame ----
Texture2D<float4>   _ExposureIn : register(t2);
// ---- CSToneMap: the bands of the bloom chain (never overwritten after the up passes) for the
// exp/dreamy-post optical veil ----
Texture2D<float4>   _BloomNarrow1 : register(t3); // Bloom1: 1/2, above-threshold light
Texture2D<float4>   _BloomNarrow2 : register(t4); // Bloom2: 1/4
Texture2D<float4>   _BloomWide    : register(t5); // BloomUp3: 1/8 + 1/16 (two levels)
// ---- Light shafts (exp/cave-lightshafts): CSShaftMask / CSShaftBlur at 1/4 resolution, then CSToneMap ----
Texture2D<float4>   _ShaftHdrIn    : register(t0); // CSShaftMask: Resolved (linear HDR)
Texture2D<float4>   _ShaftAlbedoIn : register(t1); // CSShaftMask: a hit distance (<= 0: sky)
Texture2D<float>    _ShaftSrc      : register(t0); // CSShaftBlur: the previous stage
RWTexture2D<float>  _ShaftOut      : register(u0); // CSShaftMask / CSShaftBlur
Texture2D<float>    _ShaftIn       : register(t6); // CSToneMap: the finished shafts (Shaft1)
Texture2D<float4>   _ShaftDepthIn  : register(t7); // CSToneMap: Albedo (a: hit distance, <= 0 sky)
// ---- Still water on World 1's lowest floor (exp/w1-underground-water): CSWater, after CSResolve ----
Texture2D<float4>   _WaterHdrIn    : register(t0); // Resolved (linear HDR, a: the veil's distance weight)
Texture2D<float4>   _WaterAlbedoIn : register(t1); // Albedo (rgb exactly 1: ball / crystal; a: hit distance, <= 0 sky)
Texture2D<float4>   _WaterNormalIn : register(t2); // NormalDepth of this frame (rgb: the surface normal)
RWTexture2D<float4> _WaterOut      : register(u0); // WaterHdr: the image every later pass reads

// ---- CSCAS (full resolution) ----
Texture2D<float4>   _PreSharpColorIn : register(t0);
RWTexture2D<float4> _ResultColorOut  : register(u0);

// ---- Baked terrain volumes (CSBakeSdf / CSBakeSkyVis at start-up and world switch) ----
// The terrain is static and repeats every 256 m in X / Z, so one 256 x 192 x 256 volume of
// 1 m texels covers it: x, z in [0, 256) wrapped by s1, y in [VOL_Y0, VOL_Y0 + 192] clamped.
// Floating-origin shifts are whole 256 m periods in X / Z only, so the wrap stays seamless.
Texture3D<float>   _SdfVol    : register(t9);  // conservative distance to the terrain (m)
Texture3D<float>   _SkyVisVol : register(t10); // share of the upper hemisphere open to the sky
RWTexture3D<float> _SdfVolOut    : register(u0); // CSBakeSdf
RWTexture3D<float> _SkyVisVolOut : register(u0); // CSBakeSkyVis
SamplerState       s_VolWrap  : register(s1);
static const float3 VOL_SIZE = float3(256.0, 192.0, 256.0);
static const float  VOL_Y0 = -136.0;

float3 VolUvw(float3 p) { return float3(p.x, p.y - VOL_Y0, p.z) / VOL_SIZE; }
// Trilinear: within ~0.9 m of a surface the value is blurred; used where that does not
// matter (fog sun visibility, the sky-visibility bake).
float SampleSdfVol(float3 p) { return _SdfVol.SampleLevel(s_VolWrap, VolUvw(p), 0.0); }
float SampleSkyVis(float3 p) { return _SkyVisVol.SampleLevel(s_VolWrap, VolUvw(p), 0.0); }
// Openness of the air at p from the baked sky visibility: 1 open sky, 0 enclosed (caves, the
// Menger interior, deep shafts) - decides which fog layer the air belongs to
float AirOpenness(float3 p) { return smoothstep(0.10, 0.85, SampleSkyVis(p)); }

static const float SKYVIS_LOOKUP_OFFSET = 0.75; // m along the normal, outside the surface blur
static const float SKY_AMBIENT_FLOOR = 0.12;    // share of the sky light that always remains
static const float LOD_SECANT_BAND = 8.0;       // World 2 / 3 LOD: secant steps toward a surface
static const float LOD_SECANT_MAX = 8.0;        //   within this x eps, at most this x eps long
static const float LOD_HOLE_PROBE = 0.3;        // m behind a Menger LOD face: air there = a hole
static const float LOD_HOLE_AO = 0.32;          // AO of a bridged Menger hole
static const float LOD_HOLE_RING_NEAR = 0.8;    // m along the face: wall probes around a hole
static const float LOD_HOLE_RING_FAR = 1.6;     //   (the finest window is 1.58 m, its ring too)
// (1.8 / 2.0 measured slightly further from a brute-force per-pixel GI reference)
static const float IRR_NORMAL_OFFSET = 1.6;     // m off the surface for irradiance lookups
static const float IRR_VIEW_OFFSET = 0.25;      // m toward the viewer (light-leak guard)
static const float IRR_FLOOR = 0.04;            // share of the zenith sky that always remains
                                                // (of the old 0.34-scaled sky light)
static const float SUN_DISK_TAN = 0.0314;       // tan(1.8 deg): sun-disk half angle for shadows
static const float SHADOW_HISTORY_MAX = 16.0;   // temporal accumulation of the soft shadow
static const float SHADOW_HISTORY_MIN_ALPHA = 0.1;

// GTAO multi-bounce approximation (Jimenez et al. 2016): visibility -> visibility including
// the light inter-reflected by surfaces of the given albedo
float MultiBounceVisibility(float v, float3 albedo)
{
    float3 a = 2.0404 * albedo - 0.3324;
    float3 b = -4.7951 * albedo + 0.6417;
    float3 c = 2.7552 * albedo + 0.6903;
    float3 m = max(float3(v, v, v), ((v * a + b) * v + c) * v);
    return saturate(dot(m, float3(0.2126, 0.7152, 0.0722)));
}
// Smooth worlds: voxel-specific shading fades with the distance from the ball (m)
static const float NEAR_BALL_FULL = 45.0;
static const float NEAR_BALL_ZERO = 90.0;
// 3D-DDA hard shadows only cover the stair steps right next to a face; anything further
// (overhangs, arches, ridges) is left to the smooth soft shadow
static const float DDA_SHADOW_REACH = 3.5; // voxels

// ===== BEGIN copied helpers (Unity FractalVoxelRaymarch.compute) =====
static const float MENGER_CELL_SIZE = 128.0;
static const float MENGER_HALF_CELL = 64.0;
static const float WORLD_REPEAT = 256.0;
static const float PI_VAL = 3.14159265;
static const float TWO_PI_VAL = 6.28318530718;
static const float GYROID_K1 = TWO_PI_VAL * 2.0 / WORLD_REPEAT;
static const float GYROID_K2 = TWO_PI_VAL * 5.0 / WORLD_REPEAT;
static const float GYROID_K3 = TWO_PI_VAL * 11.0 / WORLD_REPEAT;
static const float CANYON_K1 = TWO_PI_VAL * 1.0 / WORLD_REPEAT;
static const float CANYON_K2 = TWO_PI_VAL * 3.0 / WORLD_REPEAT;
static const float CANYON_K3 = TWO_PI_VAL * 7.0 / WORLD_REPEAT;
static const float BRIDGE_K  = TWO_PI_VAL / 128.0;


float LuminanceRGB(float3 c)
{
    return dot(c, float3(0.2126, 0.7152, 0.0722));
}

float RepeatCentered(float v, float period)
{
    float halfP = period * 0.5;
    float t = v + halfP;
    return t - period * floor(t / period) - halfP;
}

float SmoothMin(float a, float b, float k)
{
    float h = saturate(0.5 + 0.5 * (b - a) / k);
    return lerp(b, a, h) - k * h * (1.0 - h);
}

float sdBox(float3 p, float3 b)
{
    float3 q = abs(p) - b;
    return length(max(q, 0.0)) + min(max(q.x, max(q.y, q.z)), 0.0);
}

float Gyroid(float3 p)
{
    return dot(sin(p), cos(p.yzx));
}

float EvaluateMengerLod(float3 worldPos, float lodFade)
{
    float floorDist = worldPos.y + MENGER_CELL_SIZE;

    float3 p;
    p.x = RepeatCentered(worldPos.x + 32.0, MENGER_CELL_SIZE);
    p.z = RepeatCentered(worldPos.z + 32.0, MENGER_CELL_SIZE);
    p.y = worldPos.y + MENGER_HALF_CELL;

    float3 q = p / MENGER_HALF_CELL;
    float d = sdBox(q, float3(1.0, 1.0, 1.0));

    float s = 1.0;
    float dCoarse = d;
    [loop]
    for (int m = 0; m < _FractalIterations; m++)
    {
        float3 a = abs(q * s);
        a = 1.0 - abs(a - 2.0 * floor(a * 0.5) - 1.0);

        s *= 3.0;
        float3 r = abs(1.0 - 3.0 * a);
        float da = max(r.x, r.y);
        float db = max(r.y, r.z);
        float dc = max(r.z, r.x);
        float c = (min(da, min(db, dc)) - 1.0) / s;
        dCoarse = d;
        d = max(d, c);
    }
    // lodFade 1: the finest hole level closed (shrinks smoothly from 0 to 1)
    d = lerp(d, dCoarse, lodFade);

    float mengerDist = d * MENGER_HALF_CELL;
    return min(mengerDist, floorDist);
}

// Size of the finest Menger holes (m)
float MengerFinestHole() { return MENGER_CELL_SIZE / pow(3.0, (float)_FractalIterations); }

// Primary-ray LOD of the Menger (iteration cut-off): holes of the finest level are faded
// shut once they shrink below ~1 pixel - there they are only sub-pixel noise. (Fading them
// at 2-3 px already erased the window pattern of the walls: the far blocks read as flat.)
float MengerLodFade(float t, float pixelAngle)
{
    return 1.0 - smoothstep(0.7, 1.4, MengerFinestHole() / max(t * pixelAngle, 1e-5));
}

// Axis-aligned normal for a Menger LOD hit: the dominant axis of the SDF gradient, skipping
// an axis whose face would look away from the viewer (it cannot be the face the ray hit).
// The 4-tap gradient taken on the hit shell rounds every corner and hole edge into a
// diagonal normal; the Menger is made of boxes, so its faces are only ever +-X / +-Y / +-Z.
float3 SnapToMajorAxis(float3 n, float3 rd)
{
    float3 s = float3(n.x >= 0.0 ? 1.0 : -1.0, n.y >= 0.0 ? 1.0 : -1.0, n.z >= 0.0 ? 1.0 : -1.0);
    float3 score = abs(n) * lerp(float3(0.01, 0.01, 0.01), float3(1.0, 1.0, 1.0), step(s * rd, float3(0.0, 0.0, 0.0)));
    if (score.x >= score.y && score.x >= score.z) return float3(s.x, 0.0, 0.0);
    if (score.y >= score.z) return float3(0.0, s.y, 0.0);
    return float3(0.0, 0.0, s.z);
}

// World 2: Terraced Sandstone Canyon + Sweeping Natural Arch Bridges
float EvaluateSandstoneCanyon(float3 worldPos)
{
    float floorDist = worldPos.y + 128.0;

    float x = worldPos.x;
    float z = worldPos.z;

    float h1 = sin(x * CANYON_K1) * cos(z * CANYON_K1) * 24.0;
    float h2 = (1.0 - abs(sin(x * CANYON_K2 + z * CANYON_K1 + 1.1) + cos(z * CANYON_K2 - x * CANYON_K1 + 0.7)) * 0.5) * 20.0;
    float h3 = sin(x * CANYON_K3 - z * CANYON_K2) * cos(z * CANYON_K3 + x * CANYON_K2) * 4.5;
    float baseH = h1 + h2 + h3 - 10.0;

    float tStep = baseH / 8.0;
    float fStep = tStep - floor(tStep);
    float terracedH = (floor(tStep) + smoothstep(0.18, 0.82, fStep)) * 8.0;
    float finalH = lerp(baseH, terracedH, 0.55);

    float terrainDist = (worldPos.y - finalH) * 0.26;

    float bx = RepeatCentered(x, 128.0);
    float bz = RepeatCentered(z + 32.0, 128.0);
    float bridgeZ = bz - 14.0 * sin(bx * BRIDGE_K);
    float bridgeY = worldPos.y - (14.0 * cos(bx * BRIDGE_K) + 12.0);

    float2 q = float2(abs(bridgeZ) - 6.5, abs(bridgeY) - 2.6);
    float bridgeDist = (length(max(q, 0.0)) + min(max(q.x, q.y), 0.0)) * 0.55;

    float combined = SmoothMin(terrainDist, bridgeDist, 5.5);
    return min(combined, floorDist);
}

float EvaluateGyroidCavern(float3 worldPos)
{
    float floorDist = worldPos.y + 128.0;

    float g1 = Gyroid(worldPos * GYROID_K1);
    float g2 = Gyroid(worldPos * GYROID_K2 + float3(1.7, 3.1, 2.3)) * 0.32;
    float g3 = Gyroid(worldPos * GYROID_K3 + float3(4.2, -1.9, 0.8)) * 0.10;

    float g = g1 + g2 + g3;
    float caveDist = (g + 0.28) / 0.24;

    float topClip = worldPos.y - 36.0;
    float terrainDist = max(caveDist, topClip);

    return min(terrainDist, floorDist);
}

// Analytical Fractal SDF (exact match with FractalField.cs). lodFade: Menger primary-ray LOD
// (the finest hole level faded shut, MengerLodFade); 0 everywhere else.
float FractalSDFLod(float3 worldPos, float lodFade)
{
    float result = 0.0;
    [branch]
    if (_TerrainType == 1)
    {
        result = EvaluateSandstoneCanyon(worldPos);
    }
    else
    {
        [branch]
        if (_TerrainType == 2)
        {
            result = EvaluateGyroidCavern(worldPos);
        }
        else
        {
            result = EvaluateMengerLod(worldPos, lodFade);
        }
    }
    return result;
}
float FractalSDF(float3 worldPos) { return FractalSDFLod(worldPos, 0.0); }

float3 CalcSDFNormalLod(float3 p, float eps, float lodFade)
{
    float2 e = float2(eps, -eps);
    return normalize(
        e.xyy * FractalSDFLod(p + e.xyy, lodFade) +
        e.yyx * FractalSDFLod(p + e.yyx, lodFade) +
        e.yxy * FractalSDFLod(p + e.yxy, lodFade) +
        e.xxx * FractalSDFLod(p + e.xxx, lodFade));
}

float3 CalcSDFNormal(float3 p, float eps)
{
    float2 e = float2(eps, -eps);
    return normalize(
        e.xyy * FractalSDF(p + e.xyy) +
        e.yyx * FractalSDF(p + e.yyx) +
        e.yxy * FractalSDF(p + e.yxy) +
        e.xxx * FractalSDF(p + e.xxx)
    );
}

bool IsVoxelSolid(int3 cell, float voxelSize)
{
    float3 center = (float3(cell) + 0.5) * voxelSize;
    return FractalSDF(center) <= 0.0;
}

float IGN(float2 p)
{
    return frac(52.9829189 * frac(dot(p, float2(0.06711056, 0.00583715))));
}

float2 SpatiotemporalNoise(uint2 pixel, int frame, int salt)
{
    float2 p = float2(pixel) + float2(salt * 17.3, salt * 31.7);
    float f = float(frame & 1023);
    float n1 = IGN(p + float2(f * 5.588238, f * 3.141592));
    float n2 = IGN(p.yx + float2(f * 2.718281, f * 6.283185) + 19.19);
    float r1 = frac(n1 + f * 0.7548776662);
    float r2 = frac(n2 + f * 0.5698402909);
    return float2(r1, r2);
}

static const float2x2 CLOUD_ROT2 = float2x2(0.80, -0.60, 0.60, 0.80);
static const float3x3 CLOUD_ROT3 = float3x3(
     0.00,  0.80,  0.60,
    -0.80,  0.36, -0.48,
    -0.60, -0.48,  0.64
);

static const float EARTH_RADIUS_KM = 6371.0;
static const float CLOUD_BOTTOM_KM = 1.6;
static const float CLOUD_TOP_KM    = 3.8;
static const float CIRRUS_ALT_KM   = 9.0;

uint HashUInt(uint x)
{
    x ^= x >> 16;
    x *= 0x7feb352du;
    x ^= x >> 15;
    x *= 0x846ca68bu;
    x ^= x >> 16;
    return x;
}

float Hash31(float3 p)
{
    int3 c = (int3)floor(p);
    uint h = HashUInt((uint)c.x * 374761393u ^ (uint)c.y * 668265263u ^ (uint)c.z * 2147483647u);
    return (float)(h & 0x00FFFFFFu) * (1.0 / 16777216.0);
}

float2 Grad2D(int2 cell)
{
    uint h = HashUInt((uint)cell.x * 374761393u ^ (uint)cell.y * 668265263u);
    float angle = (float)(h & 0xFFFFu) * (TWO_PI_VAL / 65536.0);
    return float2(cos(angle), sin(angle));
}

// Integer-hashed 2D Gradient Noise (eliminates grid creases and blocky edges)
float ValueNoise2D(float2 p)
{
    float2 fl = floor(p);
    int2 i = (int2)fl;
    float2 f = p - fl;
    float2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    float n00 = dot(Grad2D(i + int2(0, 0)), f - float2(0.0, 0.0));
    float n10 = dot(Grad2D(i + int2(1, 0)), f - float2(1.0, 0.0));
    float n01 = dot(Grad2D(i + int2(0, 1)), f - float2(0.0, 1.0));
    float n11 = dot(Grad2D(i + int2(1, 1)), f - float2(1.0, 1.0));

    float nx0 = lerp(n00, n10, u.x);
    float nx1 = lerp(n01, n11, u.x);
    return saturate(lerp(nx0, nx1, u.y) * 0.72 + 0.5);
}

float Hash31Int(int3 cell)
{
    uint h = HashUInt((uint)cell.x * 374761393u ^ (uint)cell.y * 668265263u ^ (uint)cell.z * 2147483647u);
    return (float)(h & 0x00FFFFFFu) * (1.0 / 16777216.0);
}

float ValueNoise3D(float3 p)
{
    float3 fl = floor(p);
    int3 i = (int3)fl;
    float3 f = p - fl;
    float3 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);

    float n000 = Hash31Int(i + int3(0, 0, 0));
    float n100 = Hash31Int(i + int3(1, 0, 0));
    float n010 = Hash31Int(i + int3(0, 1, 0));
    float n110 = Hash31Int(i + int3(1, 1, 0));
    float n001 = Hash31Int(i + int3(0, 0, 1));
    float n101 = Hash31Int(i + int3(1, 0, 1));
    float n011 = Hash31Int(i + int3(0, 1, 1));
    float n111 = Hash31Int(i + int3(1, 1, 1));

    float nx00 = lerp(n000, n100, u.x);
    float nx10 = lerp(n010, n110, u.x);
    float nx01 = lerp(n001, n101, u.x);
    float nx11 = lerp(n011, n111, u.x);

    float nxy0 = lerp(nx00, nx10, u.y);
    float nxy1 = lerp(nx01, nx11, u.y);
    return lerp(nxy0, nxy1, u.z);
}

// The material patterns over world x / z repeat over WORLD_REPEAT, the floating origin's shift
// (whole 256 m periods), or a shift swapped them under the unchanged ground: n whole lattice
// cells per period, wrapped there (y never shifts and keeps its own scale), and whole sine
// cycles per period (MAT_CYCLE)
static const float MAT_CYCLE = TWO_PI_VAL / WORLD_REPEAT;   // rad / m: one cycle per period

int WrapCell(int i, int n)
{
    int m = i % n;
    return (m < 0) ? m + n : m;
}

// ValueNoise2D at xz * n / WORLD_REPEAT + offset, its lattice wrapped every n cells
float PatternNoise2D(float2 xz, int n, float offset)
{
    float2 p = xz * ((float)n / WORLD_REPEAT) + offset;
    float2 fl = floor(p);
    int2 i = (int2)fl;
    float2 f = p - fl;
    float2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    int x0 = WrapCell(i.x, n);
    int z0 = WrapCell(i.y, n);
    int x1 = (x0 + 1 == n) ? 0 : x0 + 1;
    int z1 = (z0 + 1 == n) ? 0 : z0 + 1;

    float n00 = dot(Grad2D(int2(x0, z0)), f - float2(0.0, 0.0));
    float n10 = dot(Grad2D(int2(x1, z0)), f - float2(1.0, 0.0));
    float n01 = dot(Grad2D(int2(x0, z1)), f - float2(0.0, 1.0));
    float n11 = dot(Grad2D(int2(x1, z1)), f - float2(1.0, 1.0));
    return saturate(lerp(lerp(n00, n10, u.x), lerp(n01, n11, u.x), u.y) * 0.72 + 0.5);
}

// ValueNoise3D at (x n / WORLD_REPEAT, y, z n / WORLD_REPEAT) + offset, x / z wrapped every n cells
float PatternNoise3D(float3 p, int n, float y, float offset)
{
    float3 q = float3(p.x * ((float)n / WORLD_REPEAT), y, p.z * ((float)n / WORLD_REPEAT)) + offset;
    float3 fl = floor(q);
    int3 i = (int3)fl;
    float3 f = q - fl;
    float3 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    int x0 = WrapCell(i.x, n);
    int z0 = WrapCell(i.z, n);
    int x1 = (x0 + 1 == n) ? 0 : x0 + 1;
    int z1 = (z0 + 1 == n) ? 0 : z0 + 1;

    float nx00 = lerp(Hash31Int(int3(x0, i.y, z0)), Hash31Int(int3(x1, i.y, z0)), u.x);
    float nx10 = lerp(Hash31Int(int3(x0, i.y + 1, z0)), Hash31Int(int3(x1, i.y + 1, z0)), u.x);
    float nx01 = lerp(Hash31Int(int3(x0, i.y, z1)), Hash31Int(int3(x1, i.y, z1)), u.x);
    float nx11 = lerp(Hash31Int(int3(x0, i.y + 1, z1)), Hash31Int(int3(x1, i.y + 1, z1)), u.x);
    return lerp(lerp(nx00, nx10, u.y), lerp(nx01, nx11, u.y), u.z);
}

float CloudFBM2D(float2 p)
{
    float v = 0.0;
    float amp = 0.5;
    for (int i = 0; i < 4; i++)
    {
        v += amp * ValueNoise2D(p);
        p = mul(CLOUD_ROT2, p) * 2.04 + float2(17.3, 9.2);
        amp *= 0.5;
    }
    return v;
}

float CloudDetail3D(float3 p)
{
    // Smooth 2-octave billowy noise without sharp abs-fold creases
    float n0 = ValueNoise3D(p);
    float b0 = smoothstep(0.15, 0.85, n0);
    p = mul(CLOUD_ROT3, p) * 2.12 + float3(11.7, 5.3, 19.1);
    float n1 = ValueNoise3D(p);
    float b1 = smoothstep(0.15, 0.85, n1);
    return b0 * 0.65 + b1 * 0.35;
}

// Precision-safe distance (km) from Earth surface to atmospheric shell at altKm
float RaySphereShellKm(float rdY, float altKm)
{
    float r = EARTH_RADIUS_KM;
    float b = r * rdY;
    float num = 2.0 * r * altKm + altKm * altKm;
    float disc = sqrt(b * b + num);
    return num / max(disc + b, 1e-4);
}

// Rotated + domain-warped cumulus coverage field in km coordinates
float SampleCloudCoverage(float2 posKm)
{
    float2 wind = float2(_TimeSec * 0.018, _TimeSec * 0.008);
    float2 q = posKm * 0.14 + wind;

    float2 warp = float2(
        ValueNoise2D(q * 0.85 + float2(3.1, 7.4)),
        ValueNoise2D(q * 0.85 + float2(11.7, 2.3))
    ) - 0.5;

    float baseNoise = CloudFBM2D(q + warp * 0.75);
    return smoothstep(0.47, 0.78, baseNoise);
}

// 3D volumetric cumulus density at world position (km)
float SampleCumulusDensity(float3 posKm, float heightFrac, bool highDetail)
{
    float coverage = SampleCloudCoverage(posKm.xz);
    if (coverage <= 0.002) return 0.0;

    // Flat cumulus base + rounded anvil/dome top
    float hProfile = smoothstep(0.0, 0.16, heightFrac) * smoothstep(1.0, 0.30, heightFrac);
    float density = coverage * hProfile;
    if (density <= 0.002) return 0.0;

    if (highDetail)
    {
        float3 wind3 = float3(_TimeSec * 0.022, 0.0, _TimeSec * 0.010);
        float detail = CloudDetail3D(posKm * 0.58 + wind3);
        float erodeStrength = lerp(0.28, 0.62, heightFrac);
        density = saturate(density - (1.0 - detail) * erodeStrength * 0.75);
    }

    return density * 1.15;
}

// Cloud shadows projected from the cumulus layer onto world geometry
float EvaluateCloudShadow(float3 worldPos, float3 sunDir)
{
    float denom = max(sunDir.y, 0.20);
    float cloudAltMeters = CLOUD_BOTTOM_KM * 1000.0;
    float2 projectedKm = (worldPos.xz + sunDir.xz * ((cloudAltMeters - worldPos.y) / denom)) * 0.001;
    float density = SampleCloudCoverage(projectedKm);
    return lerp(1.0, 0.42, density);
}

void BuildOrthonormalBasis(float3 n, out float3 t, out float3 b)
{
    float3 up = abs(n.y) < 0.99 ? float3(0.0, 1.0, 0.0) : float3(1.0, 0.0, 0.0);
    t = normalize(cross(up, n));
    b = cross(n, t);
}

float HenyeyGreenstein(float cosTheta, float g)
{
    float g2 = g * g;
    float denom = max(1.0 + g2 - 2.0 * g * cosTheta, 1e-4);
    return (1.0 - g2) / (4.0 * PI_VAL * pow(denom, 1.5));
}

// Physically-motivated atmospheric transmittance for sun color (Rayleigh + Ozone)
float3 EvaluateSunColor(float3 sunDir)
{
    float elev = saturate(sunDir.y);
    float opticalDepth = 1.0 / (elev + 0.13);
    float3 extinction = float3(0.11, 0.27, 0.58);
    float3 transmittance = exp(-extinction * (opticalDepth - 0.85) * 0.74);
    // High sun: barely any extinction, so noon sand blew out to white next to deep shadow.
    // Roll the intensity off toward the zenith (~0.8 at HIGH NOON) - a camera exposing
    // for the bright midday scene.
    float highSun = 1.0 - 0.22 * smoothstep(0.6, 0.95, elev);
    return saturate(transmittance) * float3(1.90, 1.80, 1.68) * highSun;
}

float3 EvaluateTwilightStars(float3 dir, float3 sunDir)
{
    float twilight = 1.0 - smoothstep(0.03, 0.17, sunDir.y);
    float absY = abs(dir.y);
    if (twilight <= 0.001 || absY <= 0.05) return float3(0.0, 0.0, 0.0);

    float3 cell = floor(dir * 240.0);
    float rnd = Hash31(cell);
    float star = smoothstep(0.9965, 0.9998, rnd);
    float3 starTint = lerp(float3(0.75, 0.85, 1.0), float3(1.0, 0.88, 0.72), frac(rnd * 97.3));
    float horizonMask = smoothstep(0.05, 0.35, absY);
    return starTint * (star * twilight * horizonMask * 1.4);
}

// The clear sky of the time of day at elevation mu (0 horizon .. 1 zenith): zenith -> horizon
// colour by the Rayleigh air mass, with the low-sun ozone tint - no sun glow of any kind
float3 SkyClearColor(float mu, float3 sunDir)
{
    float airMass = 1.0 / (mu + 0.09);
    float rayleighT = 1.0 - exp(-0.18 * (airMass - 0.92));
    float lowSun = 1.0 - smoothstep(0.05, 0.42, saturate(sunDir.y));
    float3 ozoneZenith = _SkyZenithColor.rgb * lerp(float3(1.0, 1.0, 1.0), float3(0.72, 0.80, 1.12), lowSun * 0.65);
    return lerp(ozoneZenith, _SkyHorizonColor.rgb, saturate(rayleighT));
}

// World 2: dry desert air - few large aerosols, so the white Mie halo around the sun is
// smaller (the sky here, and the haze that blends into it at the horizon)
static const float W2_MIE_SCALE = 0.5;

float3 EvaluateAtmosphere(float3 dir, float3 sunDir, bool includeSunDisk, bool includeClouds)
{
    float cosTheta = dot(dir, sunDir);
    float sunElev = saturate(sunDir.y);
    float3 sunTint = EvaluateSunColor(sunDir);

    float3 horizon = _SkyHorizonColor.rgb;

    // Continuous full-sphere air mass (no seam at dir.y == 0)
    float mu = saturate(abs(dir.y));
    float horizonBand = pow(saturate(1.0 - mu), 4.5);

    float lowSun = 1.0 - smoothstep(0.05, 0.42, sunElev);
    float3 sky = SkyClearColor(mu, sunDir);

    // Gentle nadir depth tint on lower hemisphere while staying continuous at horizon
    float lowerMask = saturate(-dir.y * 1.4);
    float3 lowerTint = lerp(float3(1.0, 1.0, 1.0), float3(0.86, 0.90, 0.96), lowerMask);
    sky *= lowerTint;

    // Warm forward scatter glow along solar azimuth near horizon
    float sunAzimuth = pow(saturate(cosTheta * 0.5 + 0.5), 3.0);
    sky += sunTint * (horizonBand * sunAzimuth * lerp(0.18, 0.48, lowSun));

    // Belt of Venus (soft pink-violet anti-solar band at sunset/twilight)
    float antiSun = pow(saturate(-cosTheta * 0.5 + 0.5), 2.0);
    float venusBand = smoothstep(0.0, 0.14, mu) * (1.0 - smoothstep(0.14, 0.42, mu));
    sky += float3(0.42, 0.20, 0.34) * (venusBand * antiSun * lowSun * 0.28);

    // Subtle horizon atmospheric haze
    sky = lerp(sky, horizon * 1.06, horizonBand * 0.22);

    // Multi-scale Mie forward scattering around the sun
    float mieCore  = HenyeyGreenstein(cosTheta, 0.90);
    float mieTight = HenyeyGreenstein(cosTheta, 0.76);
    float mieBroad = HenyeyGreenstein(cosTheta, 0.38);
    sky += sunTint * ((mieCore * 0.045 + mieTight * 0.14 + mieBroad * 0.10) * ((_TerrainType == 1) ? W2_MIE_SCALE : 1.0));

    if (includeSunDisk)
    {
        sky += EvaluateTwilightStars(dir, sunDir);

        float disk = smoothstep(0.99925, 0.99975, cosTheta);
        float limb = lerp(0.72, 1.0, smoothstep(0.99925, 0.99995, cosTheta));
        sky += sunTint * (disk * limb * 5.2);
    }

    return max(sky, 0.0);
}

// Full-sphere high-altitude wispy cirrus layer
void BlendCirrusClouds(float3 rd, float3 sunDir, inout float3 skyColor)
{
    float absY = abs(rd.y);
    if (absY <= 0.015) return;

    float tCirrus = RaySphereShellKm(absY, CIRRUS_ALT_KM);
    float2 hemiOffset = (rd.y < 0.0) ? float2(37.4, -21.8) : float2(0.0, 0.0);
    float2 p = (rd.xz * tCirrus) * 0.045 + float2(_TimeSec * 0.005, -_TimeSec * 0.002) + hemiOffset;

    float2 stretched = mul(CLOUD_ROT2, p) * float2(1.0, 2.6);
    float2 warp = float2(
        ValueNoise2D(stretched * 0.7 + float2(5.2, 1.3)),
        ValueNoise2D(stretched * 0.7 + float2(2.8, 8.9))
    ) - 0.5;

    float c1 = CloudFBM2D(stretched + warp * 1.15);
    float c2 = ValueNoise2D(stretched * 3.1 - warp * 0.8);
    float density = smoothstep(0.54, 0.84, c1 * 0.78 + c2 * 0.22);

    float horizonFade = smoothstep(0.015, 0.14, absY);
    float lowerFade = (rd.y < 0.0) ? 0.75 : 1.0;
    float alpha = density * horizonFade * lowerFade * 0.42;
    if (alpha <= 0.001) return;

    float cosTheta = dot(rd, sunDir);
    float3 sunTint = EvaluateSunColor(sunDir);
    float phase = 0.55 + HenyeyGreenstein(cosTheta, 0.65) * 1.4;
    float3 cirrusAmbient = lerp(_SkyZenithColor.rgb, _SkyHorizonColor.rgb, 0.6) * 0.55;
    float3 cirrusColor = sunTint * (0.45 * phase) + cirrusAmbient;

    skyColor = lerp(skyColor, cirrusColor, alpha);
}

// Polarizing filter look on the clear sky: Rayleigh light is most strongly polarised 90 deg
// from the sun, so a polariser deepens the blue there (and high up) and leaves the sun, its
// glow and the bright horizon alone. Weaker with a low sun, so the warm late-day skies keep
// their brightness. Clear sky only (the clouds are drawn over it unchanged).
static const float POLARIZER_DARKEN = 0.11;   // luminance at full effect: -11 %
static const float POLARIZER_SATURATE = 0.10; // saturation at full effect: +10 %
float PolarizerAmount(float3 rd, float3 sunDir)
{
    float c = dot(rd, sunDir);
    return (1.0 - c * c) * smoothstep(0.0, 0.35, rd.y) * smoothstep(0.08, 0.45, sunDir.y);
}
float3 ApplySkyPolarizer(float3 sky, float3 rd, float3 sunDir)
{
    float a = PolarizerAmount(rd, sunDir);
    float luma = LuminanceRGB(sky);
    return max(lerp(float3(luma, luma, luma), sky, 1.0 + POLARIZER_SATURATE * a), 0.0) * (1.0 - POLARIZER_DARKEN * a);
}

// ---- Full moon (exp/dreamy-post; BLUE HOUR, direction and strength from src/look.rs) ----
// An analytic disk in the displayed sky only (behind the clouds, never in the lighting): an
// ivory disk darkened toward its limb under two aureoles of forward scattering in the air - a
// narrow ring just outside the rim (exponential) and a wide, faint halo (inverse square) that
// turns from the disk's warm white next to it to a cool white out in the sky - so the moon sits
// in the twilight instead of on it. The disk stays just under the tone map's shoulder at the
// blue hour's exposure, so its tint and limb show (at twice this it came out a flat white), and
// covers most of the twilight behind it (added in full, the violet sky turned the ivory a cold
// lavender white). Its edge is anti-aliased over MOON_EDGE_PX internal pixels of angle (the
// chord |rd - moon| is the angle to well under a pixel at this size), so a slow camera turn
// moves it smoothly instead of flipping whole pixels. Branch-free and a few instructions (none
// with strength 0: the sky passes unchanged): a branch or noise here, before the cloud march,
// cost the whole resolve ~0.1 ms in a sky view even when not taken.
static const float  MOON_RADIUS = 0.0155;          // rad (0.89 deg; an artistic, telephoto-like size)
static const float  MOON_EDGE_PX = 1.75;           // anti-aliased edge width (internal pixels)
static const float  MOON_LUMINANCE = 1.3;          // linear HDR of the disk centre at full strength
static const float3 MOON_TINT = float3(1.0, 0.92, 0.78); // ivory
static const float  MOON_COVER = 0.8;              // share of the sky behind the disk it hides
static const float  MOON_LIMB = 0.6;               // limb darkening: 1 - this at the rim (the tone map's shoulder flattens it: 0.45 showed ~2 %)
static const float  MOON_RING = 0.14;              // narrow aureole: share of the centre's radiance at the rim ...
static const float  MOON_RING_WIDTH = 0.007;       // ... falling off over this angle (rad)
static const float  MOON_HALO = 0.045;             // wide halo: share at the rim ...
static const float  MOON_HALO_WIDTH = 0.07;        // ... half of that this far out (rad)
static const float3 MOON_HALO_COOL = float3(0.80, 0.90, 1.0); // the halo's tint out in the sky (next to the disk: MOON_TINT)
float3 MoonOverSky(float3 sky, float3 rd)
{
    float chord = length(rd - _MoonDirAmt.xyz);
    float edge = max(MOON_EDGE_PX * _LookSky.w, 1e-5); // (finite with the look off: x 0 below)
    float disk = 1.0 - smoothstep(MOON_RADIUS - 0.5 * edge, MOON_RADIUS + 0.5 * edge, chord);
    // limb darkening: the chord over the radius is the distance from the disk centre
    float r = saturate(chord * (1.0 / MOON_RADIUS));
    float limb = 1.0 - MOON_LIMB * (1.0 - sqrt(1.0 - r * r));
    // the two aureoles, from the rim out
    float x = max(chord - MOON_RADIUS, 0.0);
    float ring = exp(-x * (1.0 / MOON_RING_WIDTH));
    float halo = MOON_HALO / (1.0 + x * x * (1.0 / (MOON_HALO_WIDTH * MOON_HALO_WIDTH)));
    float3 glow = MOON_TINT * (MOON_RING * ring) + lerp(MOON_HALO_COOL, MOON_TINT, ring) * halo;
    float amt = _MoonDirAmt.w;
    return sky * (1.0 - MOON_COVER * disk * saturate(amt)) + (MOON_LUMINANCE * amt) * lerp(glow, MOON_TINT * limb, disk);
}

// Full-sphere 3D volumetric cumulus raymarching
float3 EvaluateSkyWithClouds(float3 rd, float3 sunDir, uint2 pixel)
{
    float3 skyColor = EvaluateAtmosphere(rd, sunDir, true, false);
    skyColor = ApplySkyPolarizer(skyColor, rd, sunDir);
    // exp/dreamy-post: the time of day's tint of the clear sky toward the zenith (a deeper
    // cobalt over World 1 at midday, a royal blue at the blue hour; 0 = none), then the moon -
    // both behind the clouds
    skyColor *= lerp(float3(1.0, 1.0, 1.0), 1.0 + _LookSky.rgb, smoothstep(0.02, 0.40, rd.y));
    skyColor = MoonOverSky(skyColor, rd);
    BlendCirrusClouds(rd, sunDir, skyColor);

    float absY = abs(rd.y);
    if (absY <= 0.008) return skyColor;

    bool isLower = (rd.y < 0.0);
    float3 marchDir = float3(rd.x, absY, rd.z);
    float3 hemiShift = isLower ? float3(19.3, 0.0, -13.7) : float3(0.0, 0.0, 0.0);

    float tStart = RaySphereShellKm(absY, CLOUD_BOTTOM_KM);
    float tEnd   = RaySphereShellKm(absY, CLOUD_TOP_KM);
    float marchDist = min(tEnd - tStart, 24.0);
    if (marchDist <= 0.05) return skyColor;

    const int STEPS = 12;
    float stepLen = marchDist / float(STEPS);

    float jitter = IGN(float2(pixel));
    float t = tStart + jitter * stepLen;

    float cosTheta = dot(rd, sunDir);
    float phaseFwd  = HenyeyGreenstein(cosTheta, 0.74);
    float phaseBack = HenyeyGreenstein(cosTheta, -0.25);
    float phaseIso  = 1.0 / (4.0 * PI_VAL);
    float phase = lerp(lerp(phaseFwd, phaseBack, 0.24), phaseIso, 0.22) * 3.8;

    float3 sunColor = EvaluateSunColor(sunDir) * 1.55;
    float3 ambientTop = lerp(_SkyZenithColor.rgb, _SkyHorizonColor.rgb, 0.45) * 0.78;
    float3 ambientBot = lerp(_SkyZenithColor.rgb * 0.48, _SkyHorizonColor.rgb * 0.52, 0.42);

    float transmittance = 1.0;
    float3 scattered = float3(0.0, 0.0, 0.0);
    float weightedDist = 0.0;
    float weightSum = 0.0;

    float3 sunStepDir = normalize(float3(sunDir.x, max(sunDir.y, 0.12), sunDir.z));

    [loop]
    for (int i = 0; i < STEPS; i++)
    {
        if (transmittance < 0.03) break;

        float3 posKm = marchDir * t;
        float altKm = length(posKm + float3(0.0, EARTH_RADIUS_KM, 0.0)) - EARTH_RADIUS_KM;
        float hFrac = saturate((altKm - CLOUD_BOTTOM_KM) / (CLOUD_TOP_KM - CLOUD_BOTTOM_KM));

        float density = SampleCumulusDensity(posKm + hemiShift, hFrac, true);
        if (density > 0.004)
        {
            float sunOd = 0.0;
            float3 sp0 = posKm + sunStepDir * 0.35;
            float sAlt0 = length(sp0 + float3(0.0, EARTH_RADIUS_KM, 0.0)) - EARTH_RADIUS_KM;
            if (sAlt0 <= CLOUD_TOP_KM)
            {
                float sH0 = saturate((sAlt0 - CLOUD_BOTTOM_KM) / (CLOUD_TOP_KM - CLOUD_BOTTOM_KM));
                sunOd += SampleCumulusDensity(sp0 + hemiShift, sH0, false) * 0.55;
            }

            float3 sp1 = posKm + sunStepDir * 1.05;
            float sAlt1 = length(sp1 + float3(0.0, EARTH_RADIUS_KM, 0.0)) - EARTH_RADIUS_KM;
            if (sAlt1 <= CLOUD_TOP_KM)
            {
                float sH1 = saturate((sAlt1 - CLOUD_BOTTOM_KM) / (CLOUD_TOP_KM - CLOUD_BOTTOM_KM));
                sunOd += SampleCumulusDensity(sp1 + hemiShift, sH1, false) * 1.15;
            }

            float ms0 = exp(-sunOd * 1.55);
            float ms1 = exp(-sunOd * 0.42) * 0.58;
            float ms2 = exp(-sunOd * 0.11) * 0.24;
            float directAtten = max(ms0, max(ms1, ms2));

            float powder = 1.0 - 0.55 * exp(-density * 3.2);
            float directEnergy = directAtten * lerp(1.0, powder, saturate(0.75 - cosTheta * 0.45));

            float3 directLight = sunColor * (directEnergy * phase);
            float3 ambientLight = lerp(ambientBot, ambientTop, 0.22 + 0.78 * hFrac) * lerp(0.55, 1.0, exp(-density * 1.4));

            float sigmaT = density * 1.40;
            float3 stepRadiance = (directLight + ambientLight) * sigmaT;
            float stepTrans = exp(-sigmaT * stepLen);
            float3 integ = (stepRadiance - stepRadiance * stepTrans) / max(sigmaT, 1e-4);

            scattered += transmittance * integ;
            weightedDist += t * (1.0 - stepTrans) * transmittance;
            weightSum += (1.0 - stepTrans) * transmittance;
            transmittance *= stepTrans;
        }

        t += stepLen;
    }

    if (weightSum > 1e-4)
    {
        float avgDistKm = weightedDist / weightSum;
        float cloudAlpha = 1.0 - transmittance;
        float horizonFade = smoothstep(0.008, 0.085, absY);
        float aerialFade = exp(-avgDistKm * 0.015) * horizonFade;

        float3 cloudOnly = scattered / max(cloudAlpha, 1e-4);
        float3 horizonTint = EvaluateAtmosphere(normalize(float3(rd.x, (isLower ? -1.0 : 1.0) * max(absY, 0.03), rd.z)), sunDir, false, false);
        cloudOnly = lerp(horizonTint, cloudOnly, aerialFade);

        skyColor = lerp(skyColor, cloudOnly, cloudAlpha * horizonFade);
    }

    return max(skyColor, 0.0);
}

// Sky light as a share of the displayed sky's radiance (it was a fixed 0.34). Daylight
// (MORNING LIGHT / HIGH NOON): the full sky - the shade of the references sits at ~1/4 of the
// sunlit side, and with a third of the sky as fill the white plaster shade was a dull grey
// and the low-albedo red sandstone shade went near-black on red-on-red bounce alone. Low sun
// (late afternoon .. blue hour): back to 0.40, or the bright sunset horizon presets lit
// everything like an overcast noon (washed-out late afternoon, a floating blue hour).
float GISkyFill(float3 sunDir) { return lerp(0.40, 1.0, smoothstep(0.40, 0.62, sunDir.y)); }

// Smooth full-sphere sky for 1spp GI and diffuse reflections
float3 EvaluateGISky(float3 dir, float3 sunDir)
{
    float3 zenith  = _SkyZenithColor.rgb;
    float3 horizon = _SkyHorizonColor.rgb;

    float h = pow(saturate(1.0 - abs(dir.y)), 2.2);
    float3 sky = lerp(zenith, horizon, h);
    if (dir.y < 0.0)
    {
        sky *= lerp(1.0, 0.80, saturate(-dir.y * 1.4));
    }

    float sunAlign = saturate(dot(dir, sunDir) * 0.5 + 0.5);
    sky += EvaluateSunColor(sunDir) * (sunAlign * sunAlign * 0.08);

    // sky light: 55% of the sky's saturation (was 42%) so the shade reads as a clear blue
    // against the warm sun, at GISkyFill of the displayed sky's radiance (70% also tinted the
    // sunlit white at noon a lavender blue)
    float luma = LuminanceRGB(sky);
    float3 muted = lerp(float3(luma, luma, luma), sky, 0.55);
    return max(muted * GISkyFill(sunDir), 0.0);
}

// =========================================================================
// Material colour: albedo only (normals stay the geometric ones; no isotropic noise on the
// white surfaces). The height palette, the World 1 voxel checker and the old strata / moss
// terms are replaced by the per-world materials below. MaterialBaseColour is the cheap
// low-frequency part, shared by the pixels and the irradiance probes (so the bounce light
// takes the colour of the surfaces); MaterialColour adds the distance-faded detail. Both
// work on the world position, the smooth normal and the baked sky visibility only (plus
// the voxel face up close, converging on the smooth basis well before the 100 m LOD
// switch), so voxel and LOD hits get the same colour at the boundary.
// =========================================================================
// World 1: clean white lime plaster; treads / floors a light grey, soffits near white
static const float3 W1_WALL    = float3(0.85, 0.86, 0.87);
static const float3 W1_FLOOR   = float3(0.66, 0.67, 0.68);
static const float3 W1_CEILING = float3(0.80, 0.81, 0.83);
// World 2: saturated terracotta / red-brown sandstone, wind-blown red sand on the ledges.
// (G / B lifted by 0.015-0.02 over the first guide values: with G / B of 0.016-0.05 the
// shaded risers and arch undersides sank to a black-red (63, 14, 2))
static const float3 W2_IRON       = float3(0.24, 0.068, 0.036);
static const float3 W2_TERRACOTTA = float3(0.48, 0.135, 0.055);
static const float3 W2_ORANGE     = float3(0.62, 0.225, 0.085);
static const float3 W2_OCHRE      = float3(0.70, 0.335, 0.135);
static const float3 W2_SAND       = float3(0.60, 0.235, 0.09);
static const float  W2_SAND_COVER = 0.38;
// World 3: white chalk, vivid grass on the lit up-facing ground, damp limestone in the caves
static const float3 W3_CHALK     = float3(0.82, 0.83, 0.80);
static const float3 W3_DAMP      = float3(0.26, 0.28, 0.29);
// (blue a little above the spec's guide values: the tone curve's toe crushed 0.02-0.03 to
// almost nothing and the greens read as neon)
static const float3 W3_GRASS_SUN = float3(0.21, 0.48, 0.045);
static const float3 W3_GRASS     = float3(0.095, 0.31, 0.034);
static const float3 W3_MOSS      = float3(0.032, 0.14, 0.022);
static const float3 W3_SOIL_TINT = float3(1.15, 1.0, 0.78); // (0.24, 0.20, 0.14) / its luma
static const float  W3_GRASS_LO  = 0.56;                    // grass mask edge (narrow: sharp)
static const float  W3_GRASS_HI  = 0.61;

float3 W1Colour(float3 n)
{
    float floorW = smoothstep(0.35, 0.65, n.y);
    float ceilW = smoothstep(0.35, 0.65, -n.y);
    return W1_WALL + (W1_FLOOR - W1_WALL) * floorW + (W1_CEILING - W1_WALL) * ceilW;
}

// Horizontal strata: the layer height is warped by +-4.5 m of low-frequency noise and three
// band frequencies (9 m, 3 m, 1.3 m) pick the colour; terracotta dominates, iron-red and
// burnt-orange layers on either side, a thin ochre accent band now and then
float3 W2StrataColour(float3 p)
{
    float warp = (PatternNoise2D(p.xz, 4, 0.0) - 0.5) * 9.0 + (PatternNoise2D(p.xz, 13, 31.7) - 0.5) * 2.6;
    float h = p.y + warp;
    float band = 0.5 + 0.5 * (0.55 * sin(h * 0.70) + 0.30 * sin(h * 2.05 + 1.3) + 0.15 * sin(h * 4.9 + 0.7));
    float3 c = lerp(W2_IRON, W2_TERRACOTTA, smoothstep(0.04, 0.34, band));
    c = lerp(c, W2_ORANGE, smoothstep(0.66, 0.97, band));
    float accent = smoothstep(0.955, 0.99, 0.5 + 0.5 * sin(h * 0.37 + 2.1));
    return lerp(c, W2_OCHRE, accent * 0.85);
}

// (cave share from 0.48 down: the wide Gyroid caverns sit at a sky visibility of 0.2-0.45
// and stayed white chalk with the old 0.28 .. 0.06; grass needs more light than before, so
// the dim cave floors stay rock instead of a flat dark-green sheet)
float W3CaveShare(float skyVis) { return 1.0 - smoothstep(0.12, 0.48, skyVis); }
float W3LightShare(float skyVis) { return smoothstep(0.22, 0.44, skyVis); }
// The baked sky visibility of the big, connected Gyroid caverns stays at ~0.45 even 120 m
// down (long rays through the cave system count as partly open), so the cave floors kept
// their grass and the walls their white chalk. World 3's material / indirect-light tests
// take it scaled down with the depth below the plateau (x0.55 by y -90): the floor of a
// deep cavern reads as one, spots right under an opening (sky visibility ~0.9) stay lit.
float W3EffectiveSkyVis(float skyVis, float y) { return skyVis * lerp(1.0, 0.55, smoothstep(-10.0, -90.0, y)); }

// n: smooth normal (World 1: the exact axis normal), skyVis: baked sky visibility just off
// the surface (World 3 only)
float3 MaterialBaseColour(float3 p, float3 n, float skyVis)
{
    if (_TerrainType == 0) return W1Colour(n);
    if (_TerrainType == 1)
    {
        return lerp(W2StrataColour(p), W2_SAND, smoothstep(0.66, 0.80, n.y) * W2_SAND_COVER);
    }
    skyVis = W3EffectiveSkyVis(skyVis, p.y);
    float3 rock = lerp(W3_CHALK, W3_DAMP, W3CaveShare(skyVis));
    float grass = smoothstep(W3_GRASS_LO, W3_GRASS_HI, n.y * W3LightShare(skyVis));
    return lerp(rock, W3_GRASS, grass);
}

// faceN: the voxel face normal (0 for LOD hits); faceW: weight of the face-based terms
// (1 - normalBlend: 1 near the ball, 0 from NEAR_BALL_ZERO on)
float3 MaterialColour(float3 p, float3 n, float3 faceN, float faceW, float hitT, float skyVis)
{
    if (_TerrainType == 0) return W1Colour(n);
    float fade = 1.0 - smoothstep(40.0, 120.0, hitT); // fine detail: no moire in the distance
    bool riser = faceW > 0.0 && abs(faceN.y) < 0.5;
    if (_TerrainType == 1)
    {
        float3 c = W2StrataColour(p);
        // vertical erosion streaks / desert varnish on steep ground and on the voxel risers:
        // noise stretched ~16x along Y, 10-18% darker and a little more saturated
        float steep = 1.0 - smoothstep(0.56, 0.72, n.y);
        float streakW = lerp(steep, max(steep, riser ? 1.0 : 0.0), faceW);
        [branch]
        if (streakW > 0.001)
        {
            // (the coarse streaks, ~1.8 m wide, stay out to ~260 m: within ~45 m of the ball
            // the voxel stair shading hides them, they read on the smooth slopes beyond)
            float s1 = PatternNoise3D(p, 141, p.y * 0.032, 0.0);
            float s2 = PatternNoise3D(p, 333, p.y * 0.06, 7.3);
            float coarseFade = 1.0 - smoothstep(150.0, 260.0, hitT);
            float s = lerp(0.5, s1, coarseFade) * 0.62 + lerp(0.5, s2, fade) * 0.38;
            float streak = smoothstep(0.42, 0.72, s) * streakW;
            c *= lerp(float3(1.0, 1.0, 1.0), float3(0.86, 0.79, 0.77), streak);
        }
        // red sand on the ledges: the voxel treads up close (not on cliffs), the up-facing
        // smooth ground further out
        float upFace = (faceN.y > 0.5) ? smoothstep(0.30, 0.55, n.y) : 0.0;
        float up = lerp(smoothstep(0.66, 0.80, n.y), upFace, faceW);
        // the sand varies very gently (three oblique waves of 11-18 m: about +-7% brightness
        // and a slight warmer / cooler shift): the wide flats no longer read as one plastic
        // orange sheet. (Sines, not value noise: two 3D noise lookups here cost W2 +0.55 ms.)
        float v = sin(dot(p.xz, float2(13.0, 7.0) * MAT_CYCLE) + 1.3) * 0.5
                + sin(dot(p.xz, float2(-5.0, 17.0) * MAT_CYCLE) + 4.1) * 0.3
                + sin(dot(p.xz, float2(19.0, -12.0) * MAT_CYCLE) + 2.6) * 0.2;
        float b = saturate(v * 0.75 + 0.5);
        float3 sand = W2_SAND * (lerp(0.93, 1.07, b) * lerp(float3(0.97, 1.0, 1.05), float3(1.03, 0.99, 0.95), b));
        return lerp(c, sand, up * W2_SAND_COVER);
    }

    // World 3
    skyVis = W3EffectiveSkyVis(skyVis, p.y);
    float3 rock = lerp(W3_CHALK, W3_DAMP, W3CaveShare(skyVis));
    // fine vertical cracks in the chalk cliffs: thin iso-lines of noise stretched along Y
    float steep = 1.0 - smoothstep(0.56, 0.72, n.y);
    // (main cracks ~0.2 m wide, ~2 m apart: still a couple of pixels at 100 m; the fine set
    // fades out early)
    float crackFade = 1.0 - smoothstep(60.0, 140.0, hitT);
    [branch]
    if (steep * crackFade > 0.001)
    {
        float k1 = PatternNoise3D(p, 128, p.y * 0.04, 0.0);
        float k2 = PatternNoise3D(p, 410, p.y * 0.08, 3.1);
        float fineFade = 1.0 - smoothstep(25.0, 60.0, hitT);
        float crack = max(1.0 - smoothstep(0.02, 0.09, abs(k1 - 0.5)), (1.0 - smoothstep(0.0, 0.05, abs(k2 - 0.5))) * 0.6 * fineFade);
        rock *= 1.0 - crack * lerp(0.08, 0.14, k2) * steep * crackFade;
    }
    // grass: only where light reaches (sky visibility) and on up-facing ground; voxel treads
    // up close a little more, risers not at all (white chalk steps). Narrow edge = sharp.
    // (riser: -0.14 on the mid slopes, the full -0.35 only toward the steep cliffs - with
    // -0.35 everywhere the green slopes were dotted with small white step faces)
    float slopeBase = n.y;
    float riserBias = -lerp(0.35, 0.14, smoothstep(0.58, 0.72, n.y));
    if (faceW > 0.0) slopeBase += faceW * ((faceN.y > 0.5) ? 0.06 : (riser ? riserBias : 0.0));
    float edgeFade = 1.0 - smoothstep(60.0, 160.0, hitT);
    float m = slopeBase * W3LightShare(skyVis);
    // the edge noise (+-0.0525) only matters near the grass / soil thresholds (0.47 .. 0.61)
    [branch]
    if (abs(m - 0.54) < 0.14 && edgeFade > 0.001)
    {
        m += ((PatternNoise3D(p, 90, p.y * 0.35, 0.0) - 0.5) * 0.07 + (PatternNoise3D(p, 282, p.y * 1.1, 5.3) - 0.5) * 0.035) * edgeFade;
    }
    float grass = smoothstep(W3_GRASS_LO, W3_GRASS_HI, m);
    // thin dark soil line right below the grass edge (the grass mat's thickness)
    float soil = smoothstep(W3_GRASS_LO - 0.09, W3_GRASS_LO - 0.06, m) * (1.0 - smoothstep(W3_GRASS_LO - 0.02, W3_GRASS_LO + 0.01, m));
    rock = lerp(rock, rock * 0.80 * lerp(float3(1.0, 1.0, 1.0), W3_SOIL_TINT, 0.5), soil * 0.85);
    if (grass <= 0.001) return rock;
    // green variation: deep moss in the shade / at cave openings, vivid green in the open,
    // bright yellow-green on the sunny high ground
    // (t: 0 moss, 0.5 the standard green, 1 the sunny yellow-green; no flat plateau, so the
    // noise always shows)
    // (value noise over xz: the gradient noise varied too little to show)
    // (6-18 m waves only, 1.5x the amplitude: broad sunny / deeper patches, no fine grain)
    float gn = PatternNoise3D(p, 15, 3.7, 0.0) * 0.55
             + PatternNoise3D(p, 36, 9.1, 0.0) * 0.45;
    float sunny = smoothstep(0.45, 0.95, skyVis) * smoothstep(-20.0, 25.0, p.y);
    float shade = 1.0 - smoothstep(0.30, 0.70, skyVis);
    float t = saturate(0.45 + (gn - 0.5) * 3.3 + (sunny - 0.5) * 0.12 - shade * 0.45);
    float3 g = lerp(W3_MOSS, W3_GRASS, smoothstep(0.0, 0.5, t));
    g = lerp(g, W3_GRASS_SUN, smoothstep(0.5, 1.0, t));
    return lerp(rock, g, grass);
}


// GGX microfacet specular + Burley diffuse modifier
float DistributionGGX(float ndoth, float roughness)
{
    float a = roughness * roughness;
    float a2 = a * a;
    float d = ndoth * ndoth * (a2 - 1.0) + 1.0;
    return a2 / max(PI_VAL * d * d, 1e-4);
}

float GeometrySmithApprox(float ndotv, float ndotl, float roughness)
{
    float r = roughness + 1.0;
    float k = (r * r) / 8.0;
    float gv = ndotv / max(ndotv * (1.0 - k) + k, 1e-4);
    float gl = ndotl / max(ndotl * (1.0 - k) + k, 1e-4);
    return gv * gl;
}


bool TracePrimary(float3 ro, float3 rd, float maxDist, float voxelSize, float lodDist, float pixelAngle,
                  out float hitT, out float3 hitNormal, out int3 hitCell, out bool hitVoxel)
{
    hitT = 0.0;
    hitNormal = float3(0.0, 1.0, 0.0);
    hitCell = int3(0, 0, 0);
    hitVoxel = true;

    float t = 0.0;
    float prevT = 0.0;
    float prevLodDist = -1.0; // World 2 / 3 LOD: the previous sample's distance (< 0: none yet)
    float lastDist = 1e6;
    float enterBand = voxelSize * 1.45;
    float exitBand  = voxelSize * 2.8;

    float3 safeRd = float3(
        abs(rd.x) < 1e-6 ? (rd.x >= 0.0 ? 1e-6 : -1e-6) : rd.x,
        abs(rd.y) < 1e-6 ? (rd.y >= 0.0 ? 1e-6 : -1e-6) : rd.y,
        abs(rd.z) < 1e-6 ? (rd.z >= 0.0 ? 1e-6 : -1e-6) : rd.z
    );
    float3 invRd = 1.0 / safeRd;

    int3 stepDir = int3(
        rd.x >= 0.0 ? 1 : -1,
        rd.y >= 0.0 ? 1 : -1,
        rd.z >= 0.0 ? 1 : -1
    );
    float3 stepOffset = float3(
        stepDir.x > 0 ? 1.0 : 0.0,
        stepDir.y > 0 ? 1.0 : 0.0,
        stepDir.z > 0 ? 1.0 : 0.0
    );
    float3 tDelta = abs(voxelSize * invRd);

    [loop]
    for (int iter = 0; iter < 256; iter++)
    {
        if (t >= maxDist) return false;

        float3 pos = ro + rd * t;
        bool mengerLod = (_TerrainType == 0 && t >= lodDist);
        float lodFade = mengerLod ? MengerLodFade(t, pixelAngle) : 0.0;
        float dist = FractalSDFLod(pos, lodFade);
        lastDist = dist;

        if (t >= lodDist)
        {
            // Menger: a slightly wider hit shell closes the sub-pixel slits between blocks
            float eps = max(voxelSize * 0.45, t * (mengerLod ? 0.0025 : 0.0022));
            [branch]
            if (_TerrainType != 0)
            {
                // World 2 / 3 (r24): their fields are scaled (0.26 x the height difference, the
                // gyroid sum / 0.24; down to ~0.1 of the true distance at the surface), so the
                // eps shell (eps grows with t) the hit test accepted is metres of air at a
                // distance: it closed the gaps between facing walls and thickened ridges into
                // bridges, rings and spikes that came apart on the way in. Only a sign change is a
                // hit now, put onto the surface itself by two Illinois regula-falsi steps between
                // the last sample in the air and the first inside (topology as close up). The same
                // steps as before, but approaching a surface (within LOD_SECANT_BAND x eps, the
                // distance falling) a ray jumps toward the crossing predicted from its last two
                // samples (at most LOD_SECANT_MAX x eps): without the shell a grazing ray would
                // otherwise creep up to the surface in eps steps.
                if (dist <= 0.0)
                {
                    float a = prevT;
                    float c = t;
                    float fa = prevLodDist > 0.0 ? prevLodDist : FractalSDF(ro + rd * prevT);
                    float fc = dist;
                    [unroll]
                    for (int r = 0; r < 2; r++)
                    {
                        if (fa - fc > 1e-6)
                        {
                            float m = a + fa / (fa - fc) * (c - a);
                            float fm = FractalSDF(ro + rd * m);
                            if (fm <= 0.0) { c = m; fc = fm; fa *= 0.5; }
                            else { a = m; fa = fm; fc *= 0.5; }
                        }
                    }
                    float hi = (fa - fc > 1e-6) ? a + fa / (fa - fc) * (c - a) : c;
                    pos = ro + rd * hi;
                    hitT = hi;
                    hitNormal = CalcSDFNormalLod(pos, eps * 1.5, 0.0);
                    hitCell = int3(floor(pos / voxelSize));
                    hitVoxel = false;
                    return true;
                }
                float lodStep = max(dist * 0.85, eps);
                if (prevLodDist > dist && dist < LOD_SECANT_BAND * eps)
                {
                    float rate = (prevLodDist - dist) / max(t - prevT, 1e-4);
                    lodStep = max(lodStep, min(dist / rate * 1.1, eps * LOD_SECANT_MAX));
                }
                prevLodDist = dist;
                prevT = t;
                t += lodStep;
                continue;
            }
            if (dist <= eps)
            {
                if (dist < -eps && t > prevT)
                {
                    float lo = prevT;
                    float hi = t;
                    for (int b = 0; b < 5; b++)
                    {
                        float mid = 0.5 * (lo + hi);
                        float3 pm = ro + rd * mid;
                        if (FractalSDFLod(pm, lodFade) <= eps) hi = mid;
                        else lo = mid;
                    }
                    t = hi;
                    pos = ro + rd * t;
                }
                // the normal is computed once here and reused for the hit (the refinement only
                // moves the point by a few cm along the ray)
                float3 lodN = CalcSDFNormalLod(pos, eps * 1.5, lodFade);
                if (mengerLod)
                {
                    // Menger: axis-aligned face normal (like the voxel hits before 100 m), and
                    // the hit moved along the ray onto that face plane - the shell sits up to
                    // eps in front of it, so AO, shadows and the irradiance lookup started off
                    // the surface (whiter rims on every corner and hole edge)
                    lodN = SnapToMajorAxis(lodN, rd);
                    t += clamp(FractalSDFLod(pos, lodFade) / max(-dot(rd, lodN), 0.25), -eps, 2.0 * eps);
                }
                pos = ro + rd * t;
                hitT = t;
                hitNormal = lodN;
                hitCell = int3(floor(pos / voxelSize));
                hitVoxel = false;
                return true;
            }
            prevT = t;
            t += max(dist * 0.85, eps);
            continue;
        }

        if (dist > enterBand)
        {
            float minStep = max(voxelSize * 0.45, t * 0.0025);
            prevT = t;
            t += max(dist * 0.85 - voxelSize * 0.72, minStep);
            continue;
        }

        int3 cell = int3(floor(pos / voxelSize));

        // Overshoot recovery: bisect back into empty space before starting 3D-DDA
        if (IsVoxelSolid(cell, voxelSize) && t > prevT)
        {
            float lo = prevT;
            float hi = t;
            for (int b = 0; b < 6; b++)
            {
                float mid = 0.5 * (lo + hi);
                int3 midCell = int3(floor((ro + rd * mid) / voxelSize));
                if (IsVoxelSolid(midCell, voxelSize))
                    hi = mid;
                else
                    lo = mid;
            }
            t = lo;
            pos = ro + rd * t;
            cell = int3(floor(pos / voxelSize));
        }

        float3 nextBoundary = (float3(cell) + stepOffset) * voxelSize;
        float3 tMax = (nextBoundary - pos) * invRd;

        if (IsVoxelSolid(cell, voxelSize))
        {
            hitT = max(t, 0.001);
            hitCell = cell;
            hitNormal = CalcSDFNormal(pos, voxelSize * 0.5);
            hitVoxel = true;
            return true;
        }

        float localT = 0.0;
        [loop]
        for (int ddaStep = 0; ddaStep < 64; ddaStep++)
        {
            float3 n = float3(0.0, 0.0, 0.0);
            if (tMax.x < tMax.y)
            {
                if (tMax.x < tMax.z)
                {
                    localT = tMax.x;
                    tMax.x += tDelta.x;
                    cell.x += stepDir.x;
                    n.x = -float(stepDir.x);
                }
                else
                {
                    localT = tMax.z;
                    tMax.z += tDelta.z;
                    cell.z += stepDir.z;
                    n.z = -float(stepDir.z);
                }
            }
            else
            {
                if (tMax.y < tMax.z)
                {
                    localT = tMax.y;
                    tMax.y += tDelta.y;
                    cell.y += stepDir.y;
                    n.y = -float(stepDir.y);
                }
                else
                {
                    localT = tMax.z;
                    tMax.z += tDelta.z;
                    cell.z += stepDir.z;
                    n.z = -float(stepDir.z);
                }
            }

            if (t + localT >= maxDist) return false;

            float3 center = (float3(cell) + 0.5) * voxelSize;
            float cellDist = FractalSDF(center);
            lastDist = cellDist;

            if (cellDist <= 0.0)
            {
                hitT = t + localT;
                hitNormal = n;
                hitCell = cell;
                hitVoxel = true;
                return true;
            }

            if (cellDist > exitBand || t + localT >= lodDist)
            {
                prevT = t + localT;
                t += localT + max(voxelSize * 0.25, cellDist * 0.5);
                break;
            }

            if (ddaStep == 63)
            {
                prevT = t + localT;
                t += localT + max(voxelSize * 0.5, cellDist * 0.5);
            }
        }
    }

    if (t < maxDist && lastDist < max(voxelSize * 8.0, t * 0.06))
    {
        float3 endPos = ro + rd * t;
        hitT = t;
        hitNormal = CalcSDFNormal(endPos, max(voxelSize, t * 0.004));
        if (_TerrainType == 0) hitNormal = SnapToMajorAxis(hitNormal, rd);
        hitCell = int3(floor(endPos / voxelSize));
        hitVoxel = false;
        return true;
    }

    return false;
}

// Highest solid point of each world + 0.5 m (checked against the CPU SDF over a full
// repeat period by sdf::tests::terrain_stays_below_shader_ceilings). A ray that climbs
// above it cannot hit anything any more.
float TerrainCeilingY()
{
    return (_TerrainType == 0) ? 0.5 : ((_TerrainType == 1) ? 42.0 : 36.5);
}
// Rising ray this far above the ceiling: done (the margin keeps the soft-shadow penumbra
// of the highest ridges)
static const float CEILING_EXIT_MARGIN = 2.0;
// Menger roof (y = 0) minus a margin: a shadow ray ending below it is still inside
static const float MENGER_ROOF_Y = -0.5;

// ---- Irradiance volume: L1 SH, probes every 2 m over the SDF volume's range ----
static const float SH_Y0 = 0.282095;
static const float SH_Y1 = 0.488603;

// Irradiance from L1 SH coefficients (Lambert-convolved: pi * Y0 * c0 + 2pi/3 * Y1 * c1 . n),
// clamped at 0 against L1 ringing, divided by pi: the engine lights a surface as
// albedo * irradiance / pi, so a uniform sky of radiance L gives exactly L.
float3 IrradianceFromSH(float4 r, float4 g, float4 b, float3 n)
{
    float4 basis = float4(0.886227, 1.023327 * n);
    return max(float3(dot(r, basis), dot(g, basis), dot(b, basis)), 0.0) * (1.0 / PI_VAL);
}

float3 SampleIrradiance(float3 p, float3 n)
{
    float3 uvw = VolUvw(p);
    float3 e = IrradianceFromSH(
        _IrrR.SampleLevel(s_VolWrap, uvw, 0.0),
        _IrrG.SampleLevel(s_VolWrap, uvw, 0.0),
        _IrrB.SampleLevel(s_VolWrap, uvw, 0.0), n);
    // Time-of-day change: the next phase's volume (built in the background, never shown
    // half-done) fades in over the whole screen at once. 0 in steady play and in the build
    // kernels: the second lookup is skipped (uniform branch).
    [branch]
    if (_IrrParams.x > 0.0)
    {
        float3 next = IrradianceFromSH(
            _IrrNextR.SampleLevel(s_VolWrap, uvw, 0.0),
            _IrrNextG.SampleLevel(s_VolWrap, uvw, 0.0),
            _IrrNextB.SampleLevel(s_VolWrap, uvw, 0.0), n);
        e = lerp(e, next, _IrrParams.x);
    }
    return e;
}

// Uniformly distributed direction inside the sun disk around s (u in [0, 1)^2)
float3 SunDiskDirection(float3 s, float2 u)
{
    float3 t, b;
    BuildOrthonormalBasis(s, t, b);
    float r = sqrt(u.x) * SUN_DISK_TAN;
    float a = u.y * TWO_PI_VAL;
    return normalize(s + (t * cos(a) + b * sin(a)) * r);
}

float TraceSoftShadow(float3 ro, float3 rd, float maxDist, float k)
{
    // If the biased shadow origin itself is inside solid geometry, keep it shadowed
    if (FractalSDF(ro) <= 0.0) return 0.0;

    float res = 1.0;
    float t = 0.04;
    float lastH = 1.0;
    float exitY = TerrainCeilingY() + CEILING_EXIT_MARGIN;

    [loop]
    for (int i = 0; i < 36; i++)
    {
        float3 p = ro + rd * t;
        if (rd.y > 0.0 && p.y > exitY) return smoothstep(0.0, 1.0, saturate(res));
        if (t >= maxDist) return (_TerrainType == 0 && p.y < MENGER_ROOF_Y) ? 0.0 : smoothstep(0.0, 1.0, saturate(res));
        // Exact SDF all the way. (The baked volume was tried here: once it is strictly
        // conservative it equals this field beyond 2 m, so it took no bigger steps and its
        // texture fetches measured slower than the analytic SDF.)
        float h = FractalSDF(p);
        lastH = h;
        if (h < 0.008) return 0.0;

        res = min(res, k * h / t);
        if (res < 1e-3) return 0.0; // fully in shadow already
        t += clamp(h * 0.82, max(0.035, t * 0.008), 14.0);
    }

    // Prevent grazing rays that exhaust iterations inside deep shafts from leaking light
    if (lastH < 0.12) return 0.0;
    // Menger: still under the roof (the sponge is endless sideways) -> it never got out:
    // a low sun must not shine through kilometres of underground corridors
    if (_TerrainType == 0 && (ro + rd * t).y < MENGER_ROOF_Y) return 0.0;
    float progress = smoothstep(0.0, maxDist * 0.65, t);
    return smoothstep(0.0, 1.0, saturate(res * progress));
}

float ComputeHighFreqAO(float3 pos, float3 normal)
{
    float occ = 0.0;
    float weight = 1.0;
    for (int i = 1; i <= 3; i++)
    {
        float h = _VoxelSize * (0.75 * float(i) * float(i) + 0.25);
        float d = FractalSDF(pos + normal * h);
        occ += max(0.0, h - d) * weight / h;
        weight *= 0.55;
    }
    return clamp(1.0 - occ * 0.58, 0.26, 1.0);
}

bool TraceSecondarySDF(float3 ro, float3 rd, float maxDist, out float hitT, out float hitD)
{
    hitT = 0.0;
    hitD = 0.0;
    float t = _VoxelSize * 0.45;
    float exitY = TerrainCeilingY();
    [loop]
    for (int i = 0; i < 20; i++)
    {
        float3 p = ro + rd * t;
        if (t >= maxDist || (rd.y > 0.0 && p.y > exitY)) return false;
        // Exact SDF all the way: the conservative baked volume found more far bounce hits,
        // but each pays for its shading (+1.5 ms in the canyon) for little visible gain now
        // that sky light comes from the baked sky visibility. A ray that runs out of steps
        // adds nothing (it does not count as sky).
        float d = FractalSDF(p);
        if (d < max(0.04, t * 0.012))
        {
            hitT = t;
            hitD = d;
            return true;
        }
        t += max(d * 0.82, _VoxelSize * 0.35);
    }
    return false;
}

// NaN-safe 3-tap forward-difference normal
float3 CalcBounceNormal(float3 p, float centerD, float eps, float3 fallbackNormal)
{
    float3 g = float3(
        FractalSDF(p + float3(eps, 0.0, 0.0)) - centerD,
        FractalSDF(p + float3(0.0, eps, 0.0)) - centerD,
        FractalSDF(p + float3(0.0, 0.0, eps)) - centerD
    );
    float lenSq = dot(g, g);
    return (lenSq > 1e-10) ? (g * rsqrt(lenSq)) : fallbackNormal;
}

// Sun visibility of a probe ray's hit point (the sunlit first bounce): the exact SDF for the
// first metre (thin walls), then the conservative baked volume with metre-scale steps up to
// the terrain ceiling. (The former 10 exact-SDF steps covered only a few metres on the
// scaled canyon / gyroid fields, and the closing smoothstep(0, 24, t) then took the sun
// bounce away almost everywhere: World 2's hollows and risers were lit by the sky alone.)
float EstimateBounceSunVis(float3 p, float3 sunDir)
{
    if (FractalSDF(p) <= 0.0) return 0.0;

    float t = _VoxelSize * 0.35;
    float vis = 1.0;
    float exitY = TerrainCeilingY() + CEILING_EXIT_MARGIN;

    [loop]
    for (int i = 0; i < 24; i++)
    {
        float3 q = p + sunDir * t;
        if (sunDir.y > 0.0 && q.y > exitY) return vis;
        bool nearField = t < 1.0;
        float d = nearField ? FractalSDF(q) : SampleSdfVol(q);
        if (d < (nearField ? 0.015 : 0.05)) return 0.0;
        vis = min(vis, saturate(d / (0.18 * t)));
        t += nearField ? clamp(d * 0.82, _VoxelSize * 0.35, 1.0) : clamp(d * 0.9, 0.5, 16.0);
        if (t > 140.0) break;
    }
    // out of steps / range among the terrain: the Menger roof covers everything below it,
    // elsewhere the end point must be open air
    float3 e = p + sunDir * t;
    if (_TerrainType == 0 && e.y < MENGER_ROOF_Y) return 0.0;
    return vis * AirOpenness(e);
}

float TraceVolumetricSunVis(float3 p, float3 sunDir, float jitter)
{
    // above every terrain (and above the baked volume, whose clamped edge would read as
    // rock): nothing can shadow the fog there - no stray shafts high in the sky
    if (p.y > TerrainCeilingY() + CEILING_EXIT_MARGIN || p.y > VOL_Y0 + VOL_SIZE.y - 1.0) return 1.0;
    float t = 1.5 + jitter * 2.0; // per-pixel start (IGN): no banding from the coarse steps
    float vis = 1.0;
    float exitY = TerrainCeilingY() + CEILING_EXIT_MARGIN;
    [loop]
    for (int i = 0; i < 10; i++)
    {
        if (sunDir.y > 0.0 && p.y + sunDir.y * t > exitY) return vis; // left the terrain: lit
        float d = SampleSdfVol(p + sunDir * t); // fog shafts: the baked volume is plenty
        if (d < 0.05) return 0.0;
        vis = min(vis, saturate(d / (0.20 * t)));
        t += clamp(d * 0.90, 2.0, 26.0);
        if (t > 140.0) break;
    }
    // Out of steps / range while still among the terrain. Before, this counted as lit, so a
    // sample deep in the Menger interior that found a long horizontal tunnel glowed toward
    // the sun through the walls. The Menger roof covers everything below it (the soft-shadow
    // rule); elsewhere the end point must be open air.
    float3 e = p + sunDir * t;
    if (_TerrainType == 0 && e.y < MENGER_ROOF_Y) return 0.0;
    return vis * AirOpenness(e);
}

// Openness of the air at fraction u of a ray from the four taps at u = 1/8, 3/8, 5/8, 7/8
// (piecewise linear, held at the ends)
float TapOpenness(float4 taps, float u)
{
    float x = saturate((u - 0.125) / 0.75) * 3.0;
    float i = min(floor(x), 2.0);
    float a = (i < 0.5) ? taps.x : ((i < 1.5) ? taps.y : taps.z);
    float b = (i < 0.5) ? taps.y : ((i < 1.5) ? taps.z : taps.w);
    return lerp(a, b, x - i);
}

// openTaps: AirOpenness at 1/8, 3/8, 5/8, 7/8 of tapLen along the ray (shared with the fog
// layers in CSResolve). sunAir: how much of the air along the ray is open and sunlit (0..1),
// for the sun glare of the aerial haze.
float3 ComputeVolumetricFog(float3 ro, float3 rd, float hitT, float3 sunDir, uint2 pixel, float4 openTaps, float tapLen, out float sunAir)
{
    sunAir = 1.0;
    if (_VolumetricIntensity <= 0.001) return float3(0.0, 0.0, 0.0);

    float maxTrace = min(hitT, 180.0);
    if (maxTrace < 2.0) return float3(0.0, 0.0, 0.0);

    const int STEPS = 6;
    float jitter = IGN(float2(pixel));
    float cosTheta = dot(rd, sunDir);
    // forward lobe limited (g 0.68, peak clamp): a low sun no longer draws thin searchlight beams.
    // World 2: the dry air scatters closer to Rayleigh - far less of a forward lobe (no white
    // glare toward the sun)
    float phase = min(lerp(HenyeyGreenstein(cosTheta, 0.68), HenyeyGreenstein(cosTheta, 0.25), (_TerrainType == 1) ? 0.80 : 0.30), 1.0);

    float3 sunColor = EvaluateSunColor(sunDir);
    float rayCloudShadow = EvaluateCloudShadow(ro + rd * (maxTrace * 0.45), sunDir);

    float3 scatter = float3(0.0, 0.0, 0.0);
    float prevT = 0.0;
    float sunAirSum = 0.0;
    float dtSum = 0.0;

    [loop]
    for (int i = 0; i < STEPS; i++)
    {
        float u0 = (float(i) + jitter) / float(STEPS);
        float u1 = float(i + 1) / float(STEPS);
        float tSample = maxTrace * (u0 * u0 * 0.75 + u0 * 0.25);
        float nextT   = maxTrace * (u1 * u1 * 0.75 + u1 * 0.25);
        float dt = max(nextT - prevT, 0.5);
        prevT = nextT;

        float3 p = ro + rd * tSample;
        // denser low down, but bounded (the reference height is clamped at -20 m): deep shafts
        // and caves no longer collect 3.7x the in-scatter of the open air
        float heightDensity = 0.35 + 0.95 * saturate((12.0 - max(p.y, -20.0)) / 110.0);
        // sun visibility of the sample x the openness of its air (baked sky visibility): the
        // enclosed air of caves / the Menger interior never scatters sunlight at the viewer.
        // (r18's World 3 cave mist + hard-tested god rays were taken out in r19: with 6 steps
        // per pixel they read as dithered fog blobs with straight cut edges in the caverns.)
        float vis = TraceVolumetricSunVis(p, sunDir, frac(jitter + float(i) * 0.618034)) * rayCloudShadow * TapOpenness(openTaps, tSample / tapLen);
        float transmittance = exp(-tSample * _FogDensity * 1.2);

        scatter += sunColor * (vis * phase * heightDensity * transmittance * dt);
        sunAirSum += vis * dt;
        dtSum += dt;
    }

    sunAir = sunAirSum / max(dtSum, 1e-3);
    return scatter * (_FogDensity * 1.20 * _VolumetricIntensity);
}

// Tetrahedron 4-tap smooth SDF normal + free mean curvature estimate
float3 CalcSmoothSdfNormalAndCurvature(
    float3 p,
    float eps,
    float3 fallbackNormal,
    out float curvature,
    out float centerSdf,
    out float metricDist)
{
    centerSdf = FractalSDF(p);
    const float2 k = float2(1.0, -1.0);
    float d0 = FractalSDF(p + k.xyy * eps);
    float d1 = FractalSDF(p + k.yyx * eps);
    float d2 = FractalSDF(p + k.yxy * eps);
    float d3 = FractalSDF(p + k.xxx * eps);

    float3 n = k.xyy * d0 + k.yyx * d1 + k.yxy * d2 + k.xxx * d3;
    float lenSq = dot(n, n);
    float3 normal = (lenSq > 1e-10) ? (n * rsqrt(lenSq)) : fallbackNormal;
    // The natural-world SDFs are not metric (canyon x0.26, gyroid /0.24): the tetrahedron
    // sum is 4 * eps * grad, so sdf / |grad| estimates the true distance to the surface.
    float gradLen = sqrt(lenSq) / (4.0 * eps);
    metricDist = (gradLen > 1e-4) ? clamp(centerSdf / gradLen, -2.0 * eps, 2.0 * eps) : centerSdf;

    // Positive on convex ridges, negative inside concave crevices
    float avgD = (d0 + d1 + d2 + d3) * 0.25;
    curvature = clamp(((avgD - centerSdf) / max(eps, 1e-4)) * 4.0, -1.0, 1.0);
    return normal;
}

// Medium-to-large scale AO for smooth natural worlds (same 3-tap cost as ComputeHighFreqAO)
float ComputeSmoothCavityAO(float3 pos, float3 normal)
{
    float occ = 0.0;
    float h0 = _VoxelSize * 2.5;
    float h1 = _VoxelSize * 7.5;
    float h2 = _VoxelSize * 18.0;

    occ += max(0.0, h0 - FractalSDF(pos + normal * h0)) / h0 * 0.50;
    occ += max(0.0, h1 - FractalSDF(pos + normal * h1)) / h1 * 0.35;
    occ += max(0.0, h2 - FractalSDF(pos + normal * h2)) / h2 * 0.25;

    return clamp(pow(saturate(1.0 - occ * 1.10), 1.45), 0.14, 1.0);
}

// Procedural strata (World 2) & sharp ridged cavern rock (World 3) micro-detail
void ApplySmoothSurfaceDetail(
    float3 pos,
    float hitT,
    int terrainType,
    inout float3 detailNormal,
    inout float roughness)
{
    if (terrainType == 1)
    {
        float detailFade = 1.0 - smoothstep(40.0, 110.0, hitT);

        // World 2: Sandstone sedimentary strata (the colour is MaterialColour's now: the
        // albedo factor that was here is gone, roughness and the gentle bump stay)
        float warp = ValueNoise3D(pos * 0.14) * 2.2;
        float strataCoord = pos.y * 1.85 + warp;
        float strataFine = ValueNoise3D(float3(pos.x * 0.35, strataCoord * 1.4, pos.z * 0.35));

        roughness = lerp(0.74, 0.44, strataFine);

        if (detailFade > 0.01)
        {
            float3 sp = float3(pos.x * 0.65, pos.y * 2.3, pos.z * 0.65);
            float e = 0.08;
            float c0 = ValueNoise3D(sp);
            float3 grad = float3(
                ValueNoise3D(sp + float3(e, 0.0, 0.0)) - c0,
                ValueNoise3D(sp + float3(0.0, e, 0.0)) - c0,
                ValueNoise3D(sp + float3(0.0, 0.0, e)) - c0
            ) / e;
            grad -= detailNormal * dot(grad, detailNormal);
            detailNormal = normalize(detailNormal - grad * (0.07 * detailFade));
        }
    }
    else
    {
        // World 3: Natural multi-octave rock relief (no abs-fold maze pattern)
        float detailFade = 1.0 - smoothstep(60.0, 180.0, hitT);

        float3 p0 = pos * 0.22;
        float3 p1 = mul(CLOUD_ROT3, pos * 0.72) + float3(11.3, 5.7, 19.1);

        // (the isotropic albedo blotches 0.72..1.16 that were here are gone: on the white
        // chalk they read as a foam-like skin; the colour is MaterialColour's)
        float nMacro = ValueNoise3D(p0);
        float nMid   = ValueNoise3D(p1);
        roughness = lerp(0.74, 0.30, saturate(nMacro * 0.6 + nMid * 0.4));

        if (detailFade > 0.01)
        {
            float3 sp = p1 * 1.15;
            float e = 0.09;
            float c0 = ValueNoise3D(sp) * 0.65 + ValueNoise3D(sp * 2.1) * 0.35;
            float cx = ValueNoise3D(sp + float3(e, 0.0, 0.0)) * 0.65 + ValueNoise3D((sp + float3(e, 0.0, 0.0)) * 2.1) * 0.35;
            float cy = ValueNoise3D(sp + float3(0.0, e, 0.0)) * 0.65 + ValueNoise3D((sp + float3(0.0, e, 0.0)) * 2.1) * 0.35;
            float cz = ValueNoise3D(sp + float3(0.0, 0.0, e)) * 0.65 + ValueNoise3D((sp + float3(0.0, 0.0, e)) * 2.1) * 0.35;

            float3 grad = float3(cx - c0, cy - c0, cz - c0) / e;
            grad -= detailNormal * dot(grad, detailNormal);
            detailNormal = normalize(detailNormal - grad * (0.065 * detailFade));
        }
    }
}
// ===== END copied helpers =====

// =========================================================================
// Voxel-consistent shading helpers (normal / AO / shadow that match the 3D-DDA boxes)
// =========================================================================

// Axis-aligned normal of the voxel face the primary ray entered (slab method: the face
// whose plane the ray crosses last when entering the cell's box). Picking the face from
// the hit position alone is ambiguous along cell edges and produced 1-px lines.
int3 VoxelFaceNormal(float3 ro, float3 rd, int3 cell, float hitT, float3 fallbackN)
{
    float3 safeRd = float3(
        abs(rd.x) < 1e-6 ? (rd.x >= 0.0 ? 1e-6 : -1e-6) : rd.x,
        abs(rd.y) < 1e-6 ? (rd.y >= 0.0 ? 1e-6 : -1e-6) : rd.y,
        abs(rd.z) < 1e-6 ? (rd.z >= 0.0 ? 1e-6 : -1e-6) : rd.z);
    float3 entryPlane = (float3(cell) + float3(rd.x < 0.0 ? 1.0 : 0.0, rd.y < 0.0 ? 1.0 : 0.0, rd.z < 0.0 ? 1.0 : 0.0)) * _VoxelSize;
    float3 tEnter = (entryPlane - ro) / safeRd;
    // A face can only be the entry face if the ray reaches its plane by the hit distance;
    // rays nearly parallel to a plane otherwise yield huge bogus entry times.
    float limit = hitT + 1e-3 * hitT + 1e-3;
    tEnter = float3(tEnter.x <= limit ? tEnter.x : -1e30,
                    tEnter.y <= limit ? tEnter.y : -1e30,
                    tEnter.z <= limit ? tEnter.z : -1e30);
    int3 sgn = int3(rd.x < 0.0 ? 1 : -1, rd.y < 0.0 ? 1 : -1, rd.z < 0.0 ? 1 : -1);
    if (max(tEnter.x, max(tEnter.y, tEnter.z)) <= -1e29)
    {
        float3 a = abs(fallbackN);
        if (a.x >= a.y && a.x >= a.z) return int3(fallbackN.x >= 0.0 ? 1 : -1, 0, 0);
        if (a.y >= a.z) return int3(0, fallbackN.y >= 0.0 ? 1 : -1, 0);
        return int3(0, 0, fallbackN.z >= 0.0 ? 1 : -1);
    }
    if (tEnter.x >= tEnter.y && tEnter.x >= tEnter.z) return int3(sgn.x, 0, 0);
    if (tEnter.y >= tEnter.z) return int3(0, sgn.y, 0);
    return int3(0, 0, sgn.z);
}
// World-space size of one internal-resolution pixel per metre of distance
float PixelAngle()
{
    uint2 c = uint2(_ScreenSize.xy * 0.5);
    float3 o0, d0, o1, d1;
    GetPrimaryRay(c, o0, d0);
    GetPrimaryRay(c + uint2(0, 1), o1, d1);
    return length(d1 - d0);
}
// Classic voxel vertex AO for one face corner: 3 (open) .. 0 (fully occluded)
float VertexAO(bool side1, bool side2, bool corner)
{
    if (side1 && side2) return 0.0;
    return 3.0 - (float(side1) + float(side2) + float(corner));
}

// Voxel corner AO: occupancy of the 8 cells around the face (one cell in front of it),
// per-vertex AO bilinearly interpolated across the face. Range [0.35, 1].
float VoxelCornerAO(float3 hitPos, int3 cell, int3 n, float minAO)
{
    int3 t1 = (n.x != 0) ? int3(0, 1, 0) : int3(1, 0, 0);
    int3 t2 = (n.z != 0) ? int3(0, 1, 0) : int3(0, 0, 1);
    float3 local = hitPos / _VoxelSize - float3(cell);
    float u = saturate(dot(local, float3(t1)));
    float w = saturate(dot(local, float3(t2)));

    int3 f = cell + n;
    bool sU0 = IsVoxelSolid(f - t1, _VoxelSize);
    bool sU1 = IsVoxelSolid(f + t1, _VoxelSize);
    bool sW0 = IsVoxelSolid(f - t2, _VoxelSize);
    bool sW1 = IsVoxelSolid(f + t2, _VoxelSize);
    bool c00 = IsVoxelSolid(f - t1 - t2, _VoxelSize);
    bool c10 = IsVoxelSolid(f + t1 - t2, _VoxelSize);
    bool c01 = IsVoxelSolid(f - t1 + t2, _VoxelSize);
    bool c11 = IsVoxelSolid(f + t1 + t2, _VoxelSize);

    float a00 = VertexAO(sU0, sW0, c00);
    float a10 = VertexAO(sU1, sW0, c10);
    float a01 = VertexAO(sU0, sW1, c01);
    float a11 = VertexAO(sU1, sW1, c11);
    float ao = lerp(lerp(a00, a10, u), lerp(a01, a11, u), w) / 3.0;
    return lerp(minAO, 1.0, ao);
}

// Sun visibility from a voxel face: exact 3D-DDA through the first cells (the voxelized
// surface), then the SDF soft shadow from there on. Starting the SDF trace on the face
// itself caused the contour stripes (the face can sit slightly inside the SDF surface).
#ifdef ENABLE_DEBUG_VIEWS
static float3 g_dbgShadow = float3(1.0, 1.0, 1.0); // debug view 7: which shadow path decided
#define DBG_SHADOW(c) g_dbgShadow = (c)
#else
#define DBG_SHADOW(c)
#endif
// Returns the soft part (SDF shadow beyond the first cells, traced along rdSoft, the
// sun-disk-jittered direction); hardVis gets the 3D-DDA occlusion of the first cells
// (0 / 1, along the true sun direction rd). Blocked by a voxel: soft is neutral (1).
float VoxelHybridShadow(float3 hitPos, int3 faceN, float3 rd, float3 rdSoft, float maxDist, float k, out float hardVis)
{
    hardVis = 1.0;
    const int DDA_STEPS = 7; // ~2-3 voxels: covers the stair step next to the face
    float3 p0 = hitPos + float3(faceN) * (_VoxelSize * 0.04);

    float3 safeRd = float3(
        abs(rd.x) < 1e-6 ? (rd.x >= 0.0 ? 1e-6 : -1e-6) : rd.x,
        abs(rd.y) < 1e-6 ? (rd.y >= 0.0 ? 1e-6 : -1e-6) : rd.y,
        abs(rd.z) < 1e-6 ? (rd.z >= 0.0 ? 1e-6 : -1e-6) : rd.z);
    float3 invRd = 1.0 / safeRd;
    int3 stepDir = int3(rd.x >= 0.0 ? 1 : -1, rd.y >= 0.0 ? 1 : -1, rd.z >= 0.0 ? 1 : -1);
    float3 stepOffset = float3(stepDir.x > 0 ? 1.0 : 0.0, stepDir.y > 0 ? 1.0 : 0.0, stepDir.z > 0 ? 1.0 : 0.0);
    float3 tDelta = abs(_VoxelSize * invRd);

    int3 cell = int3(floor(p0 / _VoxelSize)); // the empty cell in front of the face
    float3 tMax = ((float3(cell) + stepOffset) * _VoxelSize - p0) * invRd;
    float t = 0.0;

    [loop]
    for (int i = 0; i < DDA_STEPS; i++)
    {
        if (min(tMax.x, min(tMax.y, tMax.z)) > _VoxelSize * DDA_SHADOW_REACH) break;
        if (tMax.x < tMax.y && tMax.x < tMax.z)
        {
            t = tMax.x; tMax.x += tDelta.x; cell.x += stepDir.x;
        }
        else if (tMax.y < tMax.z)
        {
            t = tMax.y; tMax.y += tDelta.y; cell.y += stepDir.y;
        }
        else
        {
            t = tMax.z; tMax.z += tDelta.z; cell.z += stepDir.z;
        }
        if (IsVoxelSolid(cell, _VoxelSize)) { DBG_SHADOW(float3(0.0, 0.0, 0.0)); hardVis = 0.0; return 1.0; }
    }

    // Hand over to the SDF soft shadow. Voxel-empty cells can still sit in the thin
    // negative band of the SDF: step out of it (bounded) before tracing.
    float3 p1 = p0 + rd * t;
    float d = FractalSDF(p1);
    [loop]
    for (int j = 0; j < 6 && d <= 0.0; j++)
    {
        p1 += rd * (max(-d, _VoxelSize * 0.25) + 0.01);
        d = FractalSDF(p1);
    }
    if (d <= 0.0) { DBG_SHADOW(float3(1.0, 0.0, 0.0)); return 0.0; }
    float s = TraceSoftShadow(p1, rdSoft, maxDist - t, k);
    DBG_SHADOW(float3(0.2, 0.2 + 0.8 * s, 0.2 + 0.8 * s));
    return s;
}

// Smooth worlds (canyon, cavern): the voxels stair-step a smooth SDF surface. 3D-DDA
// through the first cells keeps the exact voxel hard shadows, but a blocking cell only
// counts at any distance if it rises above the local smooth surface (tangent plane through
// surfPos + margin): ridges, overhangs, terraces, the other side of a valley. Cells at or
// below the plane are the slope's own one-voxel stair steps; at a grazing sun they shadow
// part of every tread, which reads as rows of black triangles once voxels are small on
// screen, so they cast only while voxels are large (microKeep 1 -> 0 from ~22 px to ~10 px).
// Beyond the first cells: SDF soft shadow from the biased smooth surface point (like the
// distant path), never from a point on the voxel face, so no self-shadow acne.
static const float SLOPE_SHADOW_PLANE_MARGIN = 0.35; // voxels above the tangent plane

// Returns the voxel-step visibility factor (0 / 1 - microKeep / 1); the caller multiplies
// it with the shared SDF soft shadow.
float VoxelSlopeOcclusion(float3 hitPos, int3 faceN, float3 rd, float3 surfPos, float3 smoothN, float microKeep)
{
    const int DDA_STEPS = 7;
    float3 p0 = hitPos + float3(faceN) * (_VoxelSize * 0.04);
    float3 safeRd = float3(
        abs(rd.x) < 1e-6 ? (rd.x >= 0.0 ? 1e-6 : -1e-6) : rd.x,
        abs(rd.y) < 1e-6 ? (rd.y >= 0.0 ? 1e-6 : -1e-6) : rd.y,
        abs(rd.z) < 1e-6 ? (rd.z >= 0.0 ? 1e-6 : -1e-6) : rd.z);
    float3 invRd = 1.0 / safeRd;
    int3 stepDir = int3(rd.x >= 0.0 ? 1 : -1, rd.y >= 0.0 ? 1 : -1, rd.z >= 0.0 ? 1 : -1);
    float3 stepOffset = float3(stepDir.x > 0 ? 1.0 : 0.0, stepDir.y > 0 ? 1.0 : 0.0, stepDir.z > 0 ? 1.0 : 0.0);
    float3 tDelta = abs(_VoxelSize * invRd);
    int3 cell = int3(floor(p0 / _VoxelSize));
    float3 tMax = ((float3(cell) + stepOffset) * _VoxelSize - p0) * invRd;

    float micro = 1.0;
    [loop]
    for (int i = 0; i < DDA_STEPS; i++)
    {
        if (min(tMax.x, min(tMax.y, tMax.z)) > _VoxelSize * DDA_SHADOW_REACH) break;
        if (tMax.x < tMax.y && tMax.x < tMax.z) { tMax.x += tDelta.x; cell.x += stepDir.x; }
        else if (tMax.y < tMax.z) { tMax.y += tDelta.y; cell.y += stepDir.y; }
        else { tMax.z += tDelta.z; cell.z += stepDir.z; }
        if (IsVoxelSolid(cell, _VoxelSize))
        {
            float3 c = (float3(cell) + 0.5) * _VoxelSize;
            if (dot(c - surfPos, smoothN) > _VoxelSize * SLOPE_SHADOW_PLANE_MARGIN)
            {
                DBG_SHADOW(float3(1.0, 0.0, 1.0)); // magenta: occluder above the slope
                return 0.0;
            }
            micro = 1.0 - microKeep;
            DBG_SHADOW(float3(0.0, 0.0, 1.0) * micro); // blue: stair micro-relief
            break;
        }
    }
    if (micro >= 1.0) { DBG_SHADOW(float3(0.2, 1.0, 1.0)); } // cyan: no voxel occluder
    return micro;
}

// Colored multi-bounce AO (Jimenez et al. 2016): the occlusion of the indirect light, with
// the light inter-reflected inside the corner by surfaces of this albedo added back - white
// corners stay a clean light blue-white, red sandstone hollows a deep red-brown, grass
// shade a deep green instead of a grey / charcoal smudge
float3 MultiBounceAO(float ao, float3 albedo)
{
    float3 a = 2.0404 * albedo - 0.3324;
    float3 b = -4.7951 * albedo + 0.6417;
    float3 c = 2.7552 * albedo + 0.6903;
    return max(float3(ao, ao, ao), ((ao * a + b) * ao + c) * ao);
}
// Aerial perspective (open air): haze density a * exp(-f * h) with h = max(y, 0) - it thins
// with altitude above the reference height y = 0 and stays at the ground-level value below
// it. (The previous exp(-f * y) was not clamped: it grew 17x by y = -128, so every view ray
// that dropped into a Menger shaft or a cave turned white - the high-altitude streaks and the
// underground white-out.) Counted from AERIAL_START on: the near field stays crisp and the
// haze builds up from ~150 m into the far distance.
static const float AERIAL_FALLOFF = 1.0 / 80.0; // 1/m
static const float AERIAL_DENSITY_SCALE = 1.8;  // x the world's fog density
static const float AERIAL_MIN_FOG = 0.0009;     // clean-air worlds still show depth from above
static const float AERIAL_START = 50.0;         // m
// Haze of enclosed air (caves, the Menger interior, deep shafts): dark (abyss colour), never
// lit by the sun or the sky. Its density still grows with depth like the old haze did, but at
// ~30% of it and capped (~40-47% of the old haze at 60 m, y = -10 .. -128): x the open-air
// density at y = 0.
static const float CAVE_HAZE_SCALE = 0.30;
static const float CAVE_HAZE_MAX = 3.2;
static const float CAVE_HAZE_FALLOFF = 1.0 / 45.0; // 1/m of depth below y = 0
static const float CAVE_HAZE_SKY = 0.5;            // share of the time-of-day sky in its colour
// World 1 underground (reference: deep, clean darks with the light cutting in, not a milky
// veil): thinner and darker haze there; World 3 caves a little darker too
static const float CAVE_HAZE_W1_DENSITY = 0.6;
static const float CAVE_HAZE_W1_SKY = 0.2;
static const float CAVE_HAZE_W3_DENSITY = 0.8;
static const float CAVE_HAZE_W3_SKY = 0.25;

// World 2: dry, clear canyon air - Rayleigh scattering (short wavelengths) dominates over the
// white Mie haze of dust and moisture, so the far arches and ridges recede into a clean blue
// instead of washing out pale (r17-r19 pulled the haze 80% toward an apricot dust tint). The
// haze takes the hue of the time-of-day sky well above the horizon (W2_HAZE_MU: the clear
// blue at MORNING / HIGH NOON, the sky's own warmer / violet tones late in the day) at the
// brightness of the haze it replaces (so the far shade does not sink into a dark violet), and
// hands over to the actual horizon sky as the haze saturates in the far distance (the terrain
// still dissolves into the sky seamlessly at the far fade).
static const float W2_HAZE_MU = 0.30;          // elevation of the sky the haze hue comes from
static const float W2_RAYLEIGH_SHARE = 0.65;   // of the haze colour, before it saturates
static const float W2_HAZE_GLARE = 0.35;       // sun glare of the haze (x the other worlds')
static const float W2_RAYLEIGH_SAT = 0.8;      // of the sky hue: a blue-grey, not a deep violet
float3 W2HazeColor(float3 skyHorizon, float3 sunDir, float fogOpen)
{
    float3 mid = SkyClearColor(W2_HAZE_MU, sunDir);
    float lumMid = max(LuminanceRGB(mid), 1e-4);
    // the hue of the sky above, at the brightness of the haze it replaces (the horizon sky in
    // the view direction, with W2's smaller sun halo): the far shade keeps its brightness
    float3 hue = lerp(float3(1.0, 1.0, 1.0), mid / lumMid, W2_RAYLEIGH_SAT);
    float3 rayleigh = hue * LuminanceRGB(skyHorizon);
    return lerp(skyHorizon, rayleigh, W2_RAYLEIGH_SHARE * (1.0 - smoothstep(0.45, 0.98, fogOpen)));
}

float AerialDensity() { return max(_FogDensity, AERIAL_MIN_FOG) * AERIAL_DENSITY_SCALE; }

float CaveHazeDensity(float y)
{
    float depthGain = min(CAVE_HAZE_SCALE * exp(min(max(-y, 0.0) * CAVE_HAZE_FALLOFF, 10.0)), CAVE_HAZE_MAX);
    float worldScale = (_TerrainType == 0) ? CAVE_HAZE_W1_DENSITY : ((_TerrainType == 2) ? CAVE_HAZE_W3_DENSITY : 1.0);
    return (_FogDensity * 0.35 + AerialDensity() * depthGain) * worldScale;
}

// integral over s in [0, s1] of exp(-f * max(y0 + k s, 0)): exact, bounded by s1
float ClampedHeightIntegral(float y0, float k, float s1)
{
    float f = AERIAL_FALLOFF;
    if (abs(k) < 1e-3) return s1 * exp(-f * max(y0 + k * s1 * 0.5, 0.0));
    float sc = clamp(-y0 / k, 0.0, s1);   // where the ray crosses y = 0
    float sa0 = (k > 0.0) ? sc : 0.0;     // the part above y = 0
    float sa1 = (k > 0.0) ? s1 : sc;
    float above = (exp(-f * max(y0 + k * sa0, 0.0)) - exp(-f * max(y0 + k * sa1, 0.0))) / (f * k);
    return (s1 - (sa1 - sa0)) + max(above, 0.0);
}

float AerialOpticalDepth(float3 ro, float3 rd, float t)
{
    float s0 = min(t, AERIAL_START);
    return AerialDensity() * max(ClampedHeightIntegral(ro.y, rd.y, t) - ClampedHeightIntegral(ro.y, rd.y, s0), 0.0);
}

// =========================================================================
// Dynamic objects (Phase 3a): player ball, Light Shard crystals, light beams
// =========================================================================
// Ball.mat (URP Lit): _BaseColor sRGB (0.201, 0.236, 0.227) -> linear, metallic 0.697, smoothness 0.916
static const float3 BALL_BASE_COLOR = float3(0.0335, 0.0453, 0.0422);
static const float  BALL_METALLIC = 0.697;
static const float  BALL_ROUGHNESS = 0.084;
// Not in Unity (plain ball): faint seams so rolling is visible. 0 = off.
static const float  BALL_SEAM_STRENGTH = 0.30;

// LightShardManager: crystal = cube scaled (0.85, 1.25, 0.85), unlit HDR (2.4, 2.0, 1.1)
static const float3 CRYSTAL_HALF = float3(0.425, 0.625, 0.425);
static const float3 CRYSTAL_EMISSION = float3(2.4, 2.0, 1.1);
// beam = cylinder scale (0.28, 45, 0.28) -> radius 0.14, height 90, additive (1.6, 1.8, 2.4) * a 0.32
static const float3 BEAM_COLOR = float3(1.6, 1.8, 2.4) * 0.32;
static const float  BEAM_RADIUS = 0.14;
static const float  BEAM_HEIGHT = 90.0;

static const float NO_HIT = 1e30;

float3 QuatRotate(float4 q, float3 v)
{
    float3 t = 2.0 * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

float3 QuatRotateInv(float4 q, float3 v)
{
    return QuatRotate(float4(-q.xyz, q.w), v);
}

// Nearest positive hit of a ray with a sphere, or NO_HIT
float RaySphereHit(float3 ro, float3 rd, float3 c, float r)
{
    float3 oc = ro - c;
    float b = dot(oc, rd);
    float h = b * b - (dot(oc, oc) - r * r);
    if (h < 0.0) return NO_HIT;
    h = sqrt(h);
    float t = -b - h;
    if (t > 0.0) return t;
    t = -b + h; // origin inside the sphere
    return (t > 0.0) ? 0.0 : NO_HIT;
}

// Soft occlusion of a ray (toward the sun) by the player ball
float BallShadow(float3 ro, float3 rd)
{
    float r = _PlayerPosRadius.w;
    if (r <= 0.0) return 1.0;
    float3 oc = _PlayerPosRadius.xyz - ro;
    float tc = dot(oc, rd);
    if (tc <= 0.0) return 1.0;
    float d = length(oc - rd * tc);
    float penumbra = 0.0175 * tc + 0.03; // ~sun angular size + a little softness
    return smoothstep(0.0, 1.0, saturate((d - r) / penumbra + 0.5));
}

float CrystalSDF(float3 p, int i)
{
    float3 lp = QuatRotateInv(_ShardRot[i], p - _ShardCrystal[i].xyz);
    return sdBox(lp, CRYSTAL_HALF);
}

// Sphere-trace the active crystals up to tMax. Returns hit distance or NO_HIT.
float TraceCrystals(float3 ro, float3 rd, float tMax, out float3 hitN)
{
    hitN = float3(0.0, 1.0, 0.0);
    float best = NO_HIT;
    [loop]
    for (int i = 0; i < 4; i++)
    {
        if (_ShardBase[i].w < 0.5) continue;
        float tb = RaySphereHit(ro, rd, _ShardCrystal[i].xyz, 0.80);
        if (tb >= min(tMax, best)) continue;

        float t = tb;
        [loop]
        for (int s = 0; s < 32; s++)
        {
            float d = CrystalSDF(ro + rd * t, i);
            if (d < 1e-3)
            {
                if (t < min(tMax, best))
                {
                    best = t;
                    float3 p = ro + rd * t;
                    const float e = 1e-3;
                    hitN = normalize(float3(
                        CrystalSDF(p + float3(e, 0, 0), i) - CrystalSDF(p - float3(e, 0, 0), i),
                        CrystalSDF(p + float3(0, e, 0), i) - CrystalSDF(p - float3(0, e, 0), i),
                        CrystalSDF(p + float3(0, 0, e), i) - CrystalSDF(p - float3(0, 0, e), i)));
                }
                break;
            }
            t += d;
            if (t > tb + 1.7) break;
        }
    }
    return best;
}

// Additive light beams along the ray segment [0, tEnd] (occluded by whatever is at tEnd)
float3 BeamGlow(float3 ro, float3 rd, float tEnd)
{
    float3 glow = float3(0.0, 0.0, 0.0);
    // Angle between two vertically adjacent pixel rays at the screen centre
    // (= world-space pixel footprint per metre), used to anti-alias the thin beams.
    uint2 c = uint2(_ScreenSize.xy * 0.5);
    float3 o0, d0, o1, d1;
    GetPrimaryRay(c, o0, d0);
    GetPrimaryRay(c + uint2(0, 1), o1, d1);
    float pixelAngle = length(d1 - d0);
    [loop]
    for (int i = 0; i < 4; i++)
    {
        if (_ShardBase[i].w < 0.5) continue;
        float3 b = _ShardBase[i].xyz;
        float2 o = ro.xz - b.xz;
        float2 d = rd.xz;
        float a = dot(d, d);
        if (a < 1e-6) continue;
        float tc = clamp(-dot(o, d) / a, 0.0, tEnd);
        float dist = length(o + d * tc);
        float y = ro.y + rd.y * tc - b.y;
        if (y < 0.0 || y > BEAM_HEIGHT) continue;

        float rEff = max(BEAM_RADIUS, tc * pixelAngle * 0.75);
        float cov = (1.0 - smoothstep(rEff * 0.5, rEff, dist)) * (BEAM_RADIUS / rEff);
        float heightFade = 1.0 - smoothstep(BEAM_HEIGHT * 0.75, BEAM_HEIGHT, y);
        float flicker = 0.9 + 0.1 * sin(_TimeSec * 3.0 + float(i) * 1.7 + y * 0.05);
        glow += BEAM_COLOR * (cov * heightFade * flicker);
    }
    return glow;
}

// Writes all CSRaymarch outputs for a ball hit. Resolve computes albedo * (direct + gi),
// so albedo is 1 and the material colour is folded into direct / gi here.
void ShadeBall(uint2 px, float3 ro, float3 rd, float t)
{
    float3 p = ro + rd * t;
    float3 n = normalize(p - _PlayerPosRadius.xyz);
    float3 v = -rd;
    float3 sunDir = normalize(_SunDir.xyz);
    float3 sunColor = EvaluateSunColor(sunDir);

    float3 diffAlbedo = BALL_BASE_COLOR * (1.0 - BALL_METALLIC);
    float3 f0 = lerp(float3(0.04, 0.04, 0.04), BALL_BASE_COLOR, BALL_METALLIC);

    if (BALL_SEAM_STRENGTH > 0.0)
    {
        float3 ln = QuatRotateInv(_PlayerRotQuat, n);
        float seam = max(1.0 - smoothstep(0.025, 0.06, abs(ln.y)), 1.0 - smoothstep(0.025, 0.06, abs(ln.x)));
        diffAlbedo = lerp(diffAlbedo, float3(0.30, 0.32, 0.32), seam * BALL_SEAM_STRENGTH);
    }

    float ndotl = saturate(dot(n, sunDir));
    float ndotv = max(dot(n, v), 0.001);
    float shadow = 0.0;
    if (ndotl > 0.0)
    {
        float3 so = p + n * (_VoxelSize * 0.30);
        shadow = TraceSoftShadow(so, sunDir, 150.0, _ShadowSharpness) * EvaluateCloudShadow(p, sunDir);
    }

    float3 h = normalize(sunDir + v);
    float ndoth = saturate(dot(n, h));
    float vdoth = saturate(dot(v, h));
    float rough = max(BALL_ROUGHNESS, 0.12); // keep the sun highlight stable at internal resolution
    float D = DistributionGGX(ndoth, rough);
    float G = GeometrySmithApprox(ndotv, ndotl, rough);
    float3 F = f0 + (1.0 - f0) * pow(saturate(1.0 - vdoth), 5.0);
    float3 spec = min((D * G) / max(4.0 * ndotv * ndotl, 0.05), 24.0) * F * ndotl * shadow;

    // Environment reflection: sky, darkened where the reflected ray hits terrain
    float3 r = reflect(rd, n);
    float3 env = EvaluateAtmosphere(r, sunDir, false, false);
    float envHitT, envHitD;
    if (TraceSecondarySDF(p + n * (_VoxelSize * 0.5), r, 48.0, envHitT, envHitD))
    {
        env = EvaluateGISky(n, sunDir) * 0.6;
    }
    float3 fEnv = f0 + (1.0 - f0) * pow(1.0 - ndotv, 5.0);
    float3 envSpec = env * fEnv * (1.0 - BALL_ROUGHNESS);

    // Charge glow accent (rim)
    float rim = pow(1.0 - ndotv, 2.0);
    float3 glow = float3(1.0, 0.55, 0.15) * (_PlayerState.x * (0.35 + 1.6 * rim));

    float3 direct = diffAlbedo * sunColor * ndotl * shadow + spec * sunColor + envSpec + glow;
    // (the ball's own shadow is traced unjittered and folded into direct: soft channel neutral)
    float3 ballIrr = SampleIrradiance(_PlayerPosRadius.xyz + n * (_PlayerPosRadius.w + IRR_NORMAL_OFFSET), n);
    float3 gi = ballIrr * diffAlbedo * _GIIntensity;

    _DirectAOOut[px] = float4(max(direct, 0.0), 1.0);
    _RawGIOut[px] = float4(max(gi, 0.0), 1.0);
    _AlbedoOut[px] = float4(1.0, 1.0, 1.0, t);
    _NormalDepthOut[px] = float4(n, t);
}

void ShadeCrystal(uint2 px, float t, float3 n)
{
    float3 sunDir = normalize(_SunDir.xyz);
    // Unlit emissive in Unity; a touch of facet shading so the shape reads
    float3 col = CRYSTAL_EMISSION * (0.82 + 0.18 * saturate(dot(n, sunDir) * 0.5 + 0.5));
    _DirectAOOut[px] = float4(col, 1.0);
    _RawGIOut[px] = float4(0.0, 0.0, 0.0, 1.0);
    _AlbedoOut[px] = float4(1.0, 1.0, 1.0, t);
    _NormalDepthOut[px] = float4(n, t);
}

// =========================================================================
// Kernel 0: Primary Raymarch + Shading + 1spp GI
// =========================================================================
[numthreads(8, 8, 1)]
void CSRaymarch(uint3 id : SV_DispatchThreadID)
{
    uint width = (uint)_ScreenSize.x;
    uint height = (uint)_ScreenSize.y;
    if (id.x >= width || id.y >= height) return;

    float3 ro, rd;
    GetPrimaryRay(id.xy, ro, rd);

    bool smoothWorld = (_TerrainType != 0);
    // Fixed spec: voxel rendering in every world
    float effectiveLodDist = _LodDistance;

    float hitT;
    float3 hitNormal;
    int3 hitCell;
    bool hitVoxel;
    float pixAngle = PixelAngle();
    bool hit = TracePrimary(ro, rd, _MaxDistance, _VoxelSize, effectiveLodDist, pixAngle, hitT, hitNormal, hitCell, hitVoxel);

    // Dynamic objects: nearest of terrain / ball / crystals wins
    float tTerrain = hit ? hitT : NO_HIT;
    // _PlayerState.z == 0: camera so close that the near plane would cut the ball -> hide it
    float tBall = (_PlayerPosRadius.w > 0.0 && _PlayerState.z > 0.5)
        ? RaySphereHit(ro, rd, _PlayerPosRadius.xyz, _PlayerPosRadius.w)
        : NO_HIT;
    float3 crystalN;
    float tCrystal = TraceCrystals(ro, rd, min(tTerrain, tBall), crystalN);
    if (tCrystal < NO_HIT)
    {
        ShadeCrystal(id.xy, tCrystal, crystalN);
        return;
    }
    if (tBall < tTerrain)
    {
        ShadeBall(id.xy, ro, rd, tBall);
        return;
    }

    if (!hit)
    {
        _DirectAOOut[id.xy] = float4(0.0, 0.0, 0.0, 1.0);
        _RawGIOut[id.xy] = float4(0.0, 0.0, 0.0, 0.0);
        _AlbedoOut[id.xy] = float4(0.0, 0.0, 0.0, -1.0);
        _NormalDepthOut[id.xy] = float4(0.0, 0.0, 0.0, -1.0);
        return;
    }

    float3 hitPos = ro + rd * hitT;
    float3 sunDir = normalize(_SunDir.xyz);
    float3 sunColor = EvaluateSunColor(sunDir);

    // Voxel hits: exact face normal of the 3D-DDA box. Near the camera it drives shading so
    // light matches the visible voxel steps; it blends into the smooth SDF normal toward
    // _LodDistance, where voxels become sub-pixel (avoids moire and the LOD seam).
    // The blend is driven by the voxel's size on screen: fully voxel-faceted while a voxel
    // covers >= 10 internal pixels, fully smooth at <= 5 px (where the steps would only
    // read as contour stripes / moire). Normal, AO and shadow all follow the same weight.
    int3 faceN = hitVoxel ? VoxelFaceNormal(ro, rd, hitCell, hitT, hitNormal) : int3(0, 0, 0);
    // Every world: voxels are lit with their own face normal, have their corner AO and the
    // 3D-DDA step shadows over the whole near / mid range, and blend into the smooth surface
    // only over NEAR_BALL_FULL..NEAR_BALL_ZERO (45..90 m) from the ball - one wide band, no
    // island around the ball, everything smooth before the 100 m LOD switch.
    float normalBlend = 1.0;

    float3 smoothNormal = hitNormal;
    float3 shadingPos = hitPos;
    float3 surfPos = hitPos; // nearest point on the smooth SDF surface (smooth worlds)
    float curvature = 0.0;
    // Smooth worlds: every voxel-specific shading term (face normal, faceted diffuse, corner
    // AO, the steps' hard shadows) is weighted by the hit's world distance from the BALL,
    // not from the camera: full within NEAR_BALL_FULL, gone by NEAR_BALL_ZERO. Orbiting
    // the camera or a dash FOV change therefore never changes the shading of a given spot,
    // and everything voxel-specific is gone ~60 m before the LOD switch (_LodDistance 100 m),
    // so voxel and LOD hits are shaded by exactly the same terms there.
    // (Menger keeps the on-screen voxel size: its voxels are the architecture.)
    float distFromBall = length(hitPos - _PlayerPosRadius.xyz);
    float nearBall = 1.0 - smoothstep(NEAR_BALL_FULL, NEAR_BALL_ZERO, distFromBall);
    float microKeep = nearBall; // step hard shadows, corner AO depth
    float facetKeep = nearBall;
    if (hitVoxel)
    {
        normalBlend = 1.0 - nearBall;
    }

    if (smoothWorld)
    {
        float sdfAtHit = 0.0;
        float metricDist = 0.0;
        float curvEps = (_TerrainType == 2) ? (_VoxelSize * 1.9) : (_VoxelSize * 0.95);
        smoothNormal = CalcSmoothSdfNormalAndCurvature(hitPos, curvEps, hitNormal, curvature, sdfAtHit, metricDist);
        surfPos = hitPos - smoothNormal * metricDist;
        // A voxel face sits up to ~half a voxel above or below the smooth surface, varying
        // cell by cell, and an LOD hit lands anywhere within its hit tolerance. Everything
        // SDF-sampled (cavity AO, GI, sky visibility, soft shadows, cloud shadow, albedo
        // detail) starts from the smooth surface point for both kinds of hit, so they are
        // shaded identically and carry no per-cell or per-shell offset (waffle / contours).
        shadingPos = surfPos + smoothNormal * (_VoxelSize * 0.12);
    }
    float3 geomNormal = hitVoxel ? normalize(lerp(float3(faceN), smoothNormal, normalBlend)) : smoothNormal;

    // Material colour. World 1: wall / floor / soffit by the exact axis normal (the voxel
    // face, the axis-snapped normal of an LOD hit). Smooth worlds: the slope of the terrain
    // and the sky visibility at the smooth surface point, plus the voxel face up close.
    float3 matN = smoothWorld ? smoothNormal : (hitVoxel ? float3(faceN) : hitNormal);
    float matSkyVis = (_TerrainType == 2) ? SampleSkyVis(surfPos + smoothNormal * SKYVIS_LOOKUP_OFFSET) : 1.0;
    // tread / riser colours only while a voxel step is several pixels tall: 25 cm steps of
    // alternating colour turn into dashes and moire once they shrink toward a pixel
    float voxelPx = _VoxelSize / max(hitT * pixAngle, 1e-5);
    float faceW = hitVoxel ? (1.0 - normalBlend) * smoothstep(4.0, 9.0, voxelPx) : 0.0;
    float3 albedo = MaterialColour(smoothWorld ? surfPos : hitPos, matN, float3(faceN), faceW, hitT, matSkyVis);
    float roughness = (_TerrainType == 0) ? 0.48 : 0.62;
    float3 detailNormal = geomNormal;

    // AO: voxel corner AO (bilinear over the face, like voxel "smooth lighting") near the
    // camera; SDF AO in the distance and for LOD hits. Smooth worlds keep a light large-scale
    // cavity term on top of the voxel AO.
    float contactAO = 1.0;
    float sdfAO = 1.0;
#ifdef ENABLE_DEBUG_VIEWS
    float dbgVoxelAO = 1.0; // debug view only
#endif
    if (smoothWorld || normalBlend > 0.0 || !hitVoxel)
    {
        sdfAO = smoothWorld
            ? ComputeSmoothCavityAO(shadingPos, smoothNormal)
            : ComputeHighFreqAO(shadingPos, geomNormal);
    }
    contactAO = sdfAO;
    if (hitVoxel && normalBlend < 1.0)
    {
        // Menger corners can go deep; on the natural slopes keep step corners from turning black
        float voxelAO = VoxelCornerAO(hitPos, hitCell, faceN, smoothWorld ? 0.5 : 0.35);
        if (smoothWorld)
        {
            // stair-step corner AO: full depth up close, shallower at mid range (waffle)
            voxelAO = lerp(1.0, voxelAO, lerp(0.4, 1.0, microKeep));
        }
#ifdef ENABLE_DEBUG_VIEWS
        dbgVoxelAO = voxelAO;
#endif
        float nearAO = smoothWorld ? voxelAO * lerp(1.0, sdfAO, 0.25) : voxelAO;
        contactAO = lerp(nearAO, sdfAO, normalBlend);
    }

    // Menger LOD hits: the hit shell bridges the small holes (up to ~2 eps across), and with
    // the axis-aligned normal a bridged hole would shade like the face around it - the walls
    // lose their windows. Air right behind the face plane means the pixel looks into a hole:
    // darken it like a deep corner (the voxel hits get the same from their corner AO and
    // from the darker probes inside the hole). Applied to the light directly, not through
    // the contact AO: the colored multi-bounce AO of the resolve would lift it on the white
    // walls and the far windows would wash out.
    // Only an interior hole (a window), never the outline of a block: a hit taken on the
    // widened shell just past a block's outer edge also lands in air once projected onto the
    // face plane, and the hole darkening drew a 1-2 px black rim around every far building.
    // A window is closed by wall on both sides along both face tangents (the finest Menger
    // windows have a solid ring at least one hole wide around them: probes at 0.8 and 1.6 m
    // always find it); past a block's edge the wall lies on one side only.
    float holeAO = 1.0;
    if (_TerrainType == 0 && !hitVoxel)
    {
        float3 hq = hitPos - geomNormal * LOD_HOLE_PROBE;
        float behind = FractalSDF(hq);
        [branch]
        if (behind > 0.0)
        {
            float3 t1 = (abs(geomNormal.x) > 0.5) ? float3(0.0, 1.0, 0.0) : float3(1.0, 0.0, 0.0);
            float3 t2 = cross(geomNormal, t1);
            bool enclosed = true;
            [unroll]
            for (int k = 0; k < 4; k++)
            {
                float3 td = ((k & 2) != 0 ? t2 : t1) * ((k & 1) != 0 ? -1.0 : 1.0);
                if (min(FractalSDF(hq + td * LOD_HOLE_RING_NEAR), FractalSDF(hq + td * LOD_HOLE_RING_FAR)) >= 0.0) enclosed = false;
            }
            if (enclosed) holeAO = lerp(1.0, LOD_HOLE_AO, saturate(behind / 0.25));
        }
    }

    // (no voxel edge highlight any more: on the clean white plaster it drew a 25 cm joint grid)

    if (smoothWorld)
    {
        ApplySmoothSurfaceDetail(surfPos, hitT, _TerrainType, detailNormal, roughness);
        // Near voxel faces: keep the strata/rock detail mostly in albedo/roughness,
        // only a gentle normal bump so the box faces stay readable
        float bumpAmount = hitVoxel ? lerp(0.25, 1.0, normalBlend) : 1.0;
        detailNormal = normalize(lerp(geomNormal, detailNormal, bumpAmount));

        // Curvature contrast belongs to the smooth surface: fade it in with the normal blend
        float curvAmount = hitVoxel ? lerp(0.3, 1.0, normalBlend) : 1.0;
        float cavity = saturate(-curvature) * curvAmount;
        float ridge = saturate(curvature) * curvAmount;
        contactAO = clamp(contactAO * (1.0 - cavity * 0.20), 0.10, 1.0);
        albedo *= (1.0 + ridge * 0.16 - cavity * 0.14);
        roughness = clamp(roughness - ridge * 0.10 + cavity * 0.12, 0.24, 0.85);
    }

    // Pure voxel lighting: a face is lit by its own normal, so a
    // riser turned away from the sun is in shade as a whole and the treads carry the step
    // shadows; no partial smooth-normal blend, no band around the ball.
    float3 lightNormal = detailNormal;

    float3 viewDir = -rd;
    float ndotl = saturate(dot(lightNormal, sunDir));
    float ndotv = max(dot(detailNormal, viewDir), 0.001);

    // Sun visibility in two parts:
    //  hard: deterministic and sharp - the 3D-DDA stair steps next to the face, cloud and
    //        ball shadows; folded into the sun term here, never filtered
    //  soft: everything further away, traced toward a point on the sun disk that changes
    //        every frame; the temporal + 2-pass edge-stopping filter turns the jitter into a
    //        penumbra that widens with the occluder distance (PCSS-like), and CSResolve
    //        multiplies it in. Written raw to RawGI.a (1 where it does not matter).
    float hardVis = 0.0;
    float softRaw = 0.0;
    // a face parallel to / facing away from the sun gets no direct light: no shadow rays
    // (the bump alone must not light it, or a jittered ray grazing the face self-shadows)
    if (dot(geomNormal, sunDir) <= 0.01) ndotl = 0.0;
    if (ndotl > 0.0)
    {
        float3 sunJ = SunDiskDirection(sunDir, SpatiotemporalNoise(id.xy, _FrameIndex, 5));
        // keep the jittered direction in the face's outer hemisphere
        float jd = dot(geomNormal, sunJ);
        if (jd < 0.02) sunJ = normalize(sunJ + geomNormal * (0.02 - jd));
        float3 ballShadowOrigin = hitPos + geomNormal * (_VoxelSize * 0.1);
        float shadowBias = smoothWorld ? (_VoxelSize * 0.75) : (_VoxelSize * 0.45);
        float sunBias = smoothWorld ? (_VoxelSize * 0.35) : 0.0;
        float3 shadowOrigin = shadingPos + (smoothWorld ? smoothNormal : geomNormal) * shadowBias + sunDir * sunBias;
        bool needVoxel = hitVoxel && normalBlend < 1.0;
        bool needSmooth = normalBlend > 0.0;
        if (smoothWorld)
        {
            float micro = needVoxel ? VoxelSlopeOcclusion(hitPos, faceN, sunDir, surfPos, smoothNormal, microKeep) : 1.0;
            hardVis = lerp(micro, 1.0, normalBlend);
            // traced even where the step blocks the sun: the filter must see the true soft
            // value of every pixel (a neutral 1 there leaked light along the step edges)
            softRaw = TraceSoftShadow(shadowOrigin, sunJ, 150.0, _ShadowSharpness);
        }
        else
        {
            float ddaVis = 1.0;
            float softVoxel = 1.0;
            float softSmooth = 1.0;
            if (needVoxel) softVoxel = VoxelHybridShadow(hitPos, faceN, sunDir, sunJ, 150.0, _ShadowSharpness, ddaVis);
            if (needSmooth) softSmooth = TraceSoftShadow(shadowOrigin, sunJ, 150.0, _ShadowSharpness);
            hardVis = needVoxel ? lerp(ddaVis, 1.0, normalBlend) : 1.0;
            softRaw = needVoxel ? (needSmooth ? lerp(softVoxel, softSmooth, normalBlend) : softVoxel) : softSmooth;
            if (ddaVis <= 0.0) softRaw = TraceSoftShadow(shadowOrigin, sunJ, 150.0, _ShadowSharpness);
        }
        if (hardVis > 0.0) hardVis *= EvaluateCloudShadow(shadingPos, sunDir);
        if (hardVis > 0.0) hardVis *= BallShadow(ballShadowOrigin, sunDir);
    }

    float3 halfVec = normalize(sunDir + viewDir);
    float ndoth = saturate(dot(detailNormal, halfVec));
    float vdoth = saturate(dot(viewDir, halfVec));

    float fd90 = 0.5 + 2.0 * roughness * vdoth * vdoth;
    float fl = pow(saturate(1.0 - ndotl), 5.0);
    float fv = pow(saturate(1.0 - ndotv), 5.0);
    float burleyDiff = (1.0 + (fd90 - 1.0) * fl) * (1.0 + (fd90 - 1.0) * fv);

    float D = DistributionGGX(ndoth, roughness);
    float G = GeometrySmithApprox(ndotv, ndotl, roughness);
    float F = 0.04 + 0.96 * pow(saturate(1.0 - vdoth), 5.0);
    float spec = (D * G * F) / max(4.0 * ndotv * ndotl, 0.05);
    spec = min(spec, 1.35) * ndotl * hardVis;

    float sunGain = smoothWorld ? 1.25 : 1.0;

    float3 reflDir = reflect(rd, detailNormal);
    float skyFresnel = (0.03 + 0.18 * fv) * (1.0 - roughness * 0.55);
    // Smooth worlds: indirect light uses the smooth normal from the smooth surface point; the
    // voxel corner AO keeps the per-step contact darkening.
    // Policy A: indirect light by the face's own normal too (directional SH), so a riser
    // turned from the sun picks up the warm bounce of the sunlit treads / hollow it faces
    float3 giNormal = geomNormal;
    // Sky visibility (1 m baked volume): reflections of the sky and the fine-scale part of the
    // indirect-light occlusion
    float skyLookup = SKYVIS_LOOKUP_OFFSET + 2.0 * saturate(-giNormal.y);
    float skyVisRaw = SampleSkyVis(shadingPos + giNormal * skyLookup);
    float skyVis = max(MultiBounceVisibility(sqrt(saturate(skyVisRaw)), albedo), SKY_AMBIENT_FLOOR);
    // (resolve multiplies the ambient by the AO again: AO^2 in the smooth worlds as before)
    // (0.34 / GISkyFill: the terrain's sky sheen keeps its previous strength while the sky
    // light got stronger - no new environment specular)
    float oldSkyShare = 0.34 / GISkyFill(sunDir);
    float3 skySpec = EvaluateGISky(reflDir, sunDir) * (oldSkyShare * skyFresnel * 1.10 * skyVis * (smoothWorld ? contactAO : 1.0));

    // Sun light without the soft shadow (CSResolve multiplies the filtered one in)
    float3 sunLight = sunColor * sunGain * (ndotl * hardVis * burleyDiff + spec * 0.90);
    if (any(isinf(sunLight)))
    {
        sunLight = float3(0.0, 0.0, 0.0);
    }

    // Indirect light: the multi-bounce irradiance volume (2 m L1 SH probes, sky + bounced
    // sun light, noise-free), read a little off the surface against light leaks, times the
    // fine-scale occlusion the probes cannot resolve (how much less sky the surface sees
    // than the probe sample point). A small floor of the time-of-day sky keeps the deepest
    // caves from crushing to black without floating at blue hour.
    float3 irrPos = shadingPos + giNormal * IRR_NORMAL_OFFSET - rd * IRR_VIEW_OFFSET;
    // The probes already integrate sky visibility (2 m scale): only a shallow hint of the
    // 1 m sky visibility here; the corner AO (resolve) adds the step-scale contact shading.
    // World 3: the deep cave interior (low sky visibility) holds less of the indirect light,
    // so the cave walls fall off into darkness against the bright openings
    float microOcc = (_TerrainType == 2) ? lerp(0.55, 1.0, smoothstep(0.05, 0.45, W3EffectiveSkyVis(skyVisRaw, shadingPos.y)))
                                         : lerp(0.85, 1.0, saturate(skyVisRaw));
    float3 giIrradiance;
    if (_EnableGI != 0)
    {
        giIrradiance = SampleIrradiance(irrPos, giNormal) * (microOcc * _GIIntensity);
        giIrradiance = max(giIrradiance, EvaluateGISky(float3(0.0, 1.0, 0.0), sunDir) * (IRR_FLOOR * oldSkyShare * _GIIntensity));
    }
    else
    {
        giIrradiance = EvaluateGISky(giNormal, sunDir) * (skyVis * 0.85);
    }
    if (any(isinf(giIrradiance)) || any(isnan(giIrradiance)))
    {
        giIrradiance = float3(0.0, 0.0, 0.0);
    }
    float giLuma = LuminanceRGB(giIrradiance);
    if (giLuma > 2.0)
    {
        giIrradiance *= (2.0 / giLuma);
    }
    float3 ambientOut = (giIrradiance + skySpec) * holeAO;
    sunLight *= lerp(0.86, 1.0, holeAO);
    // back-facing pixels count as shadowed for the filter (no light bleeding past terminators)
    bool softOut = ndotl > 0.0;
#ifdef ENABLE_DEBUG_VIEWS
    // Debug view (F8, development builds only): one term as plain grey
    int debugView = (int)(_PostParams.z + 0.5);
    if (debugView != 0)
    {
        float v = 1.0;
        if (debugView == 1) v = contactAO * holeAO;
        else if (debugView == 2) v = dbgVoxelAO;
        else if (debugView == 3) v = sdfAO;
        else if (debugView == 4) v = hardVis * softRaw;
        else if (debugView == 5) v = ndotl * hardVis * softRaw;
        bool showGI = debugView == 6;
        sunLight = showGI ? float3(0.0, 0.0, 0.0) : float3(v, v, v);
        if (debugView == 7) sunLight = g_dbgShadow;
        if (debugView == 8) sunLight = hitVoxel ? float3(skyVis, skyVis, skyVis) : float3(skyVis, skyVis * 0.6, skyVis * 0.6);
        ambientOut = showGI ? giIrradiance / max(_GIIntensity, 1e-3) * 0.5 : float3(0.0, 0.0, 0.0);
        softRaw = 1.0;
        softOut = true;
        contactAO = 1.0;
        albedo = float3(1.0, 1.0, 1.0);
    }
#endif

    _DirectAOOut[id.xy] = float4(max(sunLight, 0.0), contactAO);
    _RawGIOut[id.xy] = float4(max(ambientOut, 0.0), softOut ? softRaw : 0.0);
    _AlbedoOut[id.xy] = float4(albedo, hitT);
    // guide normal of the shadow denoiser: the faceted one, so a riser's shadow is never
    // averaged with the tread next to it
    _NormalDepthOut[id.xy] = float4(geomNormal, hitT);
}

// Stochastic rounding of v >= 0 onto the fp16 grid (r uniform in [0, 1)): the result is
// exactly representable in half precision, so the RGBA16F store keeps it as it is, and its
// expected value is v. Plain rounding of the shadow history stalls: a blend step smaller
// than half an fp16 step is lost every frame, so the dark end never finishes converging.
float StochasticRoundF16(float v, float r)
{
    if (v <= 0.0) return 0.0;
    float ulp = exp2(max(floor(log2(v)), -14.0) - 10.0);
    return floor(v / ulp + r) * ulp;
}

// =========================================================================
// Kernel 1: Temporal Reprojection (sun-disk soft shadow)
// =========================================================================
[numthreads(8, 8, 1)]
void CSTemporal(uint3 id : SV_DispatchThreadID)
{
    // Kernel 1: temporal accumulation of the sun-disk soft shadow (RawGI.a). Output:
    // x = accumulated shadow, w = sample count. Reprojection with normal / position
    // rejection and a 3x3 neighbourhood clamp, so fast camera moves do not ghost.
    int width = (int)_ScreenSize.x;
    int height = (int)_ScreenSize.y;
    if ((int)id.x >= width || (int)id.y >= height) return;

    float4 currND = _NormalDepthIn.Load(int3(id.xy, 0));
    if (currND.w <= 0.0)
    {
        _HistoryOut[id.xy] = float4(1.0, 0.0, 0.0, 0.0);
        return;
    }
    float curr = saturate(_RawGIIn.Load(int3(id.xy, 0)).a);
    if (_ResetHistory != 0)
    {
        _HistoryOut[id.xy] = float4(curr, 0.0, 0.0, 1.0);
        return;
    }

    float3 ro, rd;
    GetPrimaryRay(id.xy, ro, rd);
    float3 hitPos = ro + rd * currND.w;
    float4 prevClip = mul(_PrevViewProj, float4(hitPos, 1.0));
    float2 prevUv = ReprojectToPrevUv(hitPos);
    if (prevClip.w <= 0.0001 || any(prevUv < 0.0) || any(prevUv > 1.0))
    {
        _HistoryOut[id.xy] = float4(curr, 0.0, 0.0, 1.0);
        return;
    }

    float2 prevPix = prevUv * _ScreenSize.xy - 0.5;
    int2 basePix = int2(floor(prevPix));
    float2 fracPix = prevPix - float2(basePix);
    float2 accum = float2(0.0, 0.0); // (shadow, count) weighted
    float weightSum = 0.0;
    float posThreshold = max(_VoxelSize * 1.25, currND.w * 0.02);
    for (int dy = 0; dy <= 1; dy++)
    {
        for (int dx = 0; dx <= 1; dx++)
        {
            int2 q = basePix + int2(dx, dy);
            if (q.x < 0 || q.x >= width || q.y < 0 || q.y >= height) continue;
            float4 prevND = _PrevNormalDepthIn.Load(int3(q, 0));
            if (prevND.w <= 0.0 || dot(currND.xyz, prevND.xyz) < 0.92) continue;
            float3 prevRo, prevRd;
            GetPrimaryRayM((uint2)q, _PrevInvViewProj, prevRo, prevRd);
            if (length(prevRo + prevRd * prevND.w - hitPos) > posThreshold) continue;
            float w = ((dx == 0) ? (1.0 - fracPix.x) : fracPix.x) * ((dy == 0) ? (1.0 - fracPix.y) : fracPix.y);
            float4 h = _PrevHistoryIn.Load(int3(q, 0));
            accum += float2(h.x, h.w) * w;
            weightSum += w;
        }
    }
    if (weightSum < 0.001)
    {
        _HistoryOut[id.xy] = float4(curr, 0.0, 0.0, 1.0);
        return;
    }
    float2 prevHist = accum / weightSum;

    // clamp the history to the current neighbourhood (mean +- 1.5 sigma)
    float m1 = 0.0, m2 = 0.0, n = 0.0;
    for (int ny = -1; ny <= 1; ny++)
    {
        for (int nx = -1; nx <= 1; nx++)
        {
            int2 q = clamp(int2(id.xy) + int2(nx, ny), int2(0, 0), int2(width - 1, height - 1));
            float4 nND = _NormalDepthIn.Load(int3(q, 0));
            if (nND.w <= 0.0 || dot(currND.xyz, nND.xyz) < 0.88) continue;
            float c = saturate(_RawGIIn.Load(int3(q, 0)).a);
            m1 += c;
            m2 += c * c;
            n += 1.0;
        }
    }
    float prevShadow = prevHist.x;
    if (n >= 3.0)
    {
        float mean = m1 / n;
        float sigma = sqrt(max(m2 / n - mean * mean, 0.0));
        prevShadow = clamp(prevShadow, mean - sigma * 1.5 - 0.05, mean + sigma * 1.5 + 0.05);
    }
    float count = min(prevHist.y + 1.0, SHADOW_HISTORY_MAX);
    float blended = saturate(lerp(prevShadow, curr, max(1.0 / count, SHADOW_HISTORY_MIN_ALPHA)));
    blended = StochasticRoundF16(blended, IGN(float2(id.xy) + 5.588238 * float(_FrameIndex & 63)));
    _HistoryOut[id.xy] = float4(blended, 0.0, 0.0, count);
}

// =========================================================================
// Kernel 2: edge-stopping A-Trous filter of the soft shadow (scalar in x), 2 passes,
// step = b1._StepSize (1, 2); weights from the normal and depth only, so shadow edges are
// smoothed along a surface but never across geometry edges
// =========================================================================
[numthreads(8, 8, 1)]
void CSAtrous(uint3 id : SV_DispatchThreadID)
{
    int width = (int)_ScreenSize.x;
    int height = (int)_ScreenSize.y;
    if ((int)id.x >= width || (int)id.y >= height) return;

    float4 centerND = _NormalDepthIn.Load(int3(id.xy, 0));
    float4 centerVal = _FilterIn.Load(int3(id.xy, 0));
    if (centerND.w <= 0.0)
    {
        _FilterOut[id.xy] = centerVal;
        return;
    }
    // freshly reset history (fast motion, disocclusion: few accumulated frames) -> a wider
    // footprint so the 1-spp sun-disk jitter is still smoothed; edges stay protected
    float widen = lerp(2.5, 1.0, saturate((centerVal.w - 1.0) / 6.0));
    int stepSize = max(1, (int)round(float(_StepSize) * widen));
    float depthPhi = max(_VoxelSize * 0.9, centerND.w * 0.018 * float(stepSize));
    const float kWeight[3] = { 0.25, 0.5, 0.25 };
    float sum = centerVal.x * 0.25;
    float sumWeight = 0.25;
    for (int dy = -1; dy <= 1; dy++)
    {
        for (int dx = -1; dx <= 1; dx++)
        {
            if (dx == 0 && dy == 0) continue;
            int2 q = int2(id.xy) + int2(dx, dy) * stepSize;
            if (q.x < 0 || q.x >= width || q.y < 0 || q.y >= height) continue;
            float4 sampleND = _NormalDepthIn.Load(int3(q, 0));
            if (sampleND.w <= 0.0) continue; // sky
            if (abs(centerND.w - sampleND.w) > depthPhi * 4.0) continue; // across a depth edge
            float wNormal = pow(saturate(dot(centerND.xyz, sampleND.xyz)), 48.0);
            if (wNormal < 0.001) continue;
            float wDepth = exp(-abs(centerND.w - sampleND.w) / depthPhi);
            float w = kWeight[dx + 1] * kWeight[dy + 1] * wNormal * wDepth;
            sum += _FilterIn.Load(int3(q, 0)).x * w;
            sumWeight += w;
        }
    }
    _FilterOut[id.xy] = float4(sum / max(sumWeight, 1e-5), 0.0, 0.0, centerVal.w);
}
// =========================================================================
// Display transform: exposure + Khronos PBR Neutral tone mapping + sRGB encode.
// CSResolve writes display-referred values so the final pass can run FXAA / CAS on
// perceptual colours. (The Unity build clipped linear HDR at 1.0 -> blown-out sun/slopes.)
// =========================================================================
float3 PBRNeutralToneMapping(float3 color)
{
    const float startCompression = 0.8 - 0.04;
    const float desaturation = 0.15;
    float x = min(color.r, min(color.g, color.b));
    float offset = x < 0.08 ? x - 6.25 * x * x : 0.04;
    color -= offset;
    float peak = max(color.r, max(color.g, color.b));
    if (peak < startCompression) return color;
    const float d = 1.0 - startCompression;
    float newPeak = 1.0 - d * d / (peak + d - startCompression);
    color *= newPeak / peak;
    float g = 1.0 - 1.0 / (desaturation * (peak - newPeak) + 1.0);
    return lerp(color, newPeak.xxx, g);
}

float3 LinearToSRGB(float3 c)
{
    c = saturate(c);
    float3 lo = c * 12.92;
    float3 hi = 1.055 * pow(max(c, 1e-6), 1.0 / 2.4) - 0.055;
    return lerp(hi, lo, (float3)(c <= 0.0031308));
}

// ---- Auto exposure (CSAutoExposure): a correction in EV on top of the time-of-day exposure
// (_PostParams.x, the anchor), measured against what the tuned look of this world and time of
// day has in its usual views (_ExposureParams.z), at a shallow slope and tightly clamped, so
// the art direction stays and only unusual views move: a white wall filling the screen, the
// Menger halls underground, the Gyroid caverns.
// Exposure state (1 x 1, RGBA32F): x adapted correction (EV), y this frame's target (EV),
// z smoothed scene log2 luminance (the Purkinje gate), w this frame's scene log2 luminance.
static const float AE_MIN_LOG2 = -12.0;        // histogram: 256 bins of 1/16 EV from here
static const float AE_BINS_PER_EV = 16.0;
static const float AE_LOW_CUT = 0.15;          // share of the (weighted) samples left out at
static const float AE_HIGH_CUT = 0.05;         //   the dark / bright end
// No correction within AE_DEADZONE_EV of the reference: the usual views of every world and
// time of day sit within -0.8 .. +1.1 EV of it (the spawn views, the look was tuned on, up to
// +0.93) - they keep exactly their tuned exposure. (Without it the spawn views of Worlds 1 / 2
// came out 9-14 sRGB levels darker than r20.)
static const float AE_DEADZONE_EV = 1.0;
static const float AE_CURVE = 0.40;            // EV of correction per EV beyond the dead zone
static const float AE_MIN_EV = -0.45;          // at most this much darker ...
static const float AE_MAX_EV = 0.75;           // ... or brighter than the time-of-day exposure
static const float AE_SPEED_BRIGHTER = 2.2;    // 1/s: adapting to a brighter view (eyes close fast)
static const float AE_SPEED_DARKER = 1.1;      // 1/s: adapting to a darker one
static const float AE_SCENE_SPEED = 1.5;       // 1/s: the smoothed scene level (Purkinje gate)
static const float AE_SKY_WEIGHT = 0.35;       // weight of a sky sample against terrain

// Target correction for a scene whose exposed log2 mean luminance is exposedEv
float AutoExposureTarget(float exposedEv, float refEv)
{
    float off = refEv - exposedEv;
    off = sign(off) * max(abs(off) - AE_DEADZONE_EV, 0.0);
    return clamp(AE_CURVE * off, AE_MIN_EV, AE_MAX_EV);
}
// One frame of adaptation toward the target (dt 0: paused, no change)
float AutoExposureAdapt(float prev, float target, float dt)
{
    float speed = (target < prev) ? AE_SPEED_BRIGHTER : AE_SPEED_DARKER;
    return prev + (target - prev) * (1.0 - exp(-speed * dt));
}

// This frame's exposure: the anchor x the adapted correction (F8 debug views: the anchor
// alone, so they stay comparable between builds)
float4 ExposureState() { return _ExposureIn.Load(int3(0, 0, 0)); }
// F8 debug view on screen (development builds; always false in release)
bool DebugViewActive()
{
#ifdef ENABLE_DEBUG_VIEWS
    return (int)(_PostParams.z + 0.5) != 0;
#else
    return false;
#endif
}
float ExposureNow()
{
    if (DebugViewActive()) return _PostParams.x;
    return _PostParams.x * exp2(ExposureState().x);
}

// ---- Purkinje shift: in a dark scene the eye's rods take over - colours fade and drift
// toward blue-green. Gated by how much darker the smoothed scene is than this world's
// daylight look (_ExposureParams.w, log2; an absolute level cannot tell World 1's blue hour
// from World 2's darker red rock in full daylight): from PURKINJE_DARK_FROM EV below it on,
// full at PURKINJE_DARK_FULL (the halls underground, the caverns, the blue hour) - nothing in
// daylight. And by the pixel's own exposed luminance (lit openings, Shards keep their colour).
static const float  PURKINJE_STRENGTH = 0.30;          // largest share of the rod colour
static const float  PURKINJE_DARK_FROM = 1.5;          // EV below the world's daylight: starts ...
static const float  PURKINJE_DARK_FULL = 3.5;          // ... full from here
static const float  PURKINJE_PIXEL_L0 = 0.12;          // exposed luminance scale of the pixel fade
static const float3 PURKINJE_TINT = float3(0.55, 0.75, 1.0);
float PurkinjeAmount(float darkness, float exposedLuma)
{
    float scene = smoothstep(PURKINJE_DARK_FROM, PURKINJE_DARK_FULL, darkness);
    return PURKINJE_STRENGTH * scene * exp(-exposedLuma / PURKINJE_PIXEL_L0);
}
float3 ApplyPurkinje(float3 c, float sceneLog2)
{
    float k = PurkinjeAmount(_ExposureParams.w - sceneLog2, LuminanceRGB(c));
    if (k <= 0.0) return c;
    // scotopic (rod) luminance from CIE XYZ (Jensen et al. 2001), scaled to Y for a neutral grey
    float X = dot(c, float3(0.4124, 0.3576, 0.1805));
    float Y = dot(c, float3(0.2126, 0.7152, 0.0722));
    float Z = dot(c, float3(0.0193, 0.1192, 0.9505));
    float rod = max(Y * (1.33 * (1.0 + (Y + Z) / max(X, 1e-6)) - 1.68), 0.0) / 2.31;
    float3 tint = PURKINJE_TINT / LuminanceRGB(PURKINJE_TINT);
    return lerp(c, tint * rod, k);
}

// ---- Grade (exp/dreamy-post, src/look.rs): after PBR Neutral, in its linear 0..1 output (no
// sRGB round trip), in Oklab. Split tone: a tint added to the shadows, and one to the highlights
// that already lean toward its hue (a warm sun on the rock, not the blue sky of the same
// lightness); pure black and pure white keep their colour. Plus a chroma gain over the mid
// tones and a deepening of the darkest tones (black stays black).
float3 LinearToOklab(float3 c)
{
    float l = dot(c, float3(0.4122214708, 0.5363325363, 0.0514459929));
    float m = dot(c, float3(0.2119034982, 0.6806995451, 0.1073969566));
    float s = dot(c, float3(0.0883024619, 0.2817188376, 0.6299787005));
    float3 lms = pow(max(float3(l, m, s), 0.0), 1.0 / 3.0);
    return float3(dot(lms, float3(0.2104542553, 0.7936177850, -0.0040720468)),
                  dot(lms, float3(1.9779984951, -2.4285922050, 0.4505937099)),
                  dot(lms, float3(0.0259040371, 0.7827717662, -0.8086757660)));
}
float3 OklabToLinear(float3 lab)
{
    float3 lms = float3(dot(lab, float3(1.0, 0.3963377774, 0.2158037573)),
                        dot(lab, float3(1.0, -0.1055613458, -0.0638541728)),
                        dot(lab, float3(1.0, -0.0894841775, -1.2914855480)));
    lms = lms * lms * lms;
    return float3(dot(lms, float3(4.0767416621, -3.3077115913, 0.2309699292)),
                  dot(lms, float3(-1.2684380046, 2.6097574011, -0.3413193965)),
                  dot(lms, float3(-0.0041960863, -0.7034186147, 1.7076926119)));
}
static const float GRADE_SHADOW_LO = 0.04;    // Oklab L: the shadow tint fades in from black ...
static const float GRADE_SHADOW_HI = 0.16;
static const float GRADE_SHADOW_END_LO = 0.32; // ... and out toward the mid tones
static const float GRADE_SHADOW_END_HI = 0.62;
static const float GRADE_HIGH_LO = 0.50;      // the highlight tint fades in ...
static const float GRADE_HIGH_HI = 0.80;
static const float GRADE_WHITE_LO = 0.93;     // ... and out again before white
float3 GradeOklab(float3 c)
{
    float3 lab = LinearToOklab(c);
    float L = lab.x;
    float wS = smoothstep(GRADE_SHADOW_LO, GRADE_SHADOW_HI, L) * (1.0 - smoothstep(GRADE_SHADOW_END_LO, GRADE_SHADOW_END_HI, L));
    // an opt-in hue gate on the shade tint (_LookGlow.w; 0 = every hue): colours that already
    // lean its way are spared - a cool tint then turns the warm rock in the shade slate / blue-
    // violet without saturating the blue sky of the same lightness
    float2 shDir = _LookSplit.xy / max(length(_LookSplit.xy), 1e-6);
    wS *= 1.0 - _LookGlow.w * smoothstep(-0.02, 0.03, dot(lab.yz, shDir));
    float wH = smoothstep(GRADE_HIGH_LO, GRADE_HIGH_HI, L) * (1.0 - smoothstep(GRADE_WHITE_LO, 1.0, L));
    // highlights of the tint's own hue only (zero tint: no direction, no change)
    float2 hiDir = _LookSplit.zw / max(length(_LookSplit.zw), 1e-6);
    wH *= smoothstep(-0.02, 0.03, dot(lab.yz, hiDir));
    lab.yz *= 1.0 + _LookTone.x * smoothstep(0.05, 0.30, L);
    lab.yz += _LookSplit.xy * wS + _LookSplit.zw * wH;
    lab.x *= 1.0 - _LookTone.y * (1.0 - smoothstep(0.05, 0.40, L));
    return saturate(OklabToLinear(lab));
}

float3 ToDisplay(float3 linearHdr)
{
    float3 c = max(linearHdr, 0.0) * ExposureNow();
    if (!DebugViewActive()) c = ApplyPurkinje(c, ExposureState().z);
    c = PBRNeutralToneMapping(c);
    [branch]
    if (_LookTone.w > 0.5 && !DebugViewActive()) c = GradeOklab(c);
    return LinearToSRGB(c);
}

// ---- Dynamic point lights (exp/point-lights; src/dynlights.rs) ----
// Additive only, on top of all the lighting above: the uncollected Shards and the charging ball.
// No shadows (the baked distance volume is not metric in Worlds 2 / 3); a count of 0 skips all
// of it.
static const float DYN_WRAP = 0.12;          // wrap diffuse: the far side still gets a little

// saturate(1 - (d/R)^4)^2 / (d^2 + 0.5) from d^2 and R^2: 0 from R on (window_atten in src/dynlights.rs)
float DynWindowAtten(float d2, float r2)
{
    float x = d2 / r2;
    float w = saturate(1.0 - x * x);
    return w * w / (d2 + 0.5);
}

// Irradiance of the dynamic point lights at terrain point p with normal n (N.L plus a little wrap)
float3 DynamicIrradiance(float3 p, float3 n)
{
    float3 e = float3(0.0, 0.0, 0.0);
    uint na = min(_DynLightCount, 8u);
    [loop]
    for (uint i = 0; i < na; i++)
    {
        float4 pr = _DynLightPosRad[i];
        float3 l = pr.xyz - p;
        float d2 = dot(l, l);
        float r2 = pr.w * pr.w;
        if (d2 >= r2) continue;
        float nl = dot(n, l) * rsqrt(max(d2, 1e-6));
        e += _DynLightColor[i].rgb * (DynWindowAtten(d2, r2) * (max(nl, 0.0) + saturate((nl + 0.5) / 1.5) * DYN_WRAP));
    }
    return e;
}
// =========================================================================
// Kernel 3: Resolve in linear HDR with directional aerial perspective
// =========================================================================
// The alpha of the resolved image: 1 + the weight of the optical veil's wide band by hit distance
// (exp/dreamy-post, CSToneMap: from _LookBloom.z metres on, the sky counts as far), so the tone
// map needs no full-resolution read of its own. 1 with the look off (0: nothing rendered, CSCAS).
float VeilFarAlpha(float hitT)
{
    if (_LookBloom.y <= 0.0) return 1.0;
    return 2.0 - ((hitT <= 0.0) ? 0.0 : exp(-max(hitT - _LookBloom.z, 0.0) * _LookBloom.w));
}
// The darkening of the ambient light underground (_LookLight.w) sets in this far below y = 0
// (the surface: the block tops, the streets and the shallow wells keep their light) and is full
// from here on (the halls)
static const float LOOK_DEEP_FROM = 10.0;
static const float LOOK_DEEP_FULL = 40.0;

[numthreads(8, 8, 1)]
void CSResolve(uint3 id : SV_DispatchThreadID)
{
    uint width = (uint)_ScreenSize.x;
    uint height = (uint)_ScreenSize.y;
    if (id.x >= width || id.y >= height) return;

    float3 ro, rd;
    GetPrimaryRay(id.xy, ro, rd);
    float3 sunDir = normalize(_SunDir.xyz);

    float4 albedoData = _AlbedoIn.Load(int3(id.xy, 0));
    float hitT = albedoData.a;

    if (hitT <= 0.0)
    {
        if (_RenderSky == 0)
        {
            _PreSharpColorOut[id.xy] = float4(0.0, 0.0, 0.0, 0.0);
            return;
        }

        float3 skyColor = EvaluateSkyWithClouds(rd, sunDir, id.xy);
        float3 skyFog = float3(0.0, 0.0, 0.0);
        if (abs(rd.y) < 0.25)
        {
            // faded out toward the cut-off (it used to end in a visible arc at |rd.y| = 0.25)
            float skySunAir;
            float4 skyTaps = float4(AirOpenness(ro + rd * 17.5), AirOpenness(ro + rd * 52.5), AirOpenness(ro + rd * 87.5), AirOpenness(ro + rd * 122.5));
            skyFog = ComputeVolumetricFog(ro, rd, 140.0, sunDir, id.xy, skyTaps, 140.0, skySunAir) * (0.35 * (1.0 - smoothstep(0.12, 0.25, abs(rd.y))));
        }
        skyColor += skyFog;
#ifdef ENABLE_DEBUG_VIEWS
        int dbgSky = (int)(_PostParams.z + 0.5);
        if (dbgSky >= 9)
        {
            // debug: 9 volumetric in-scatter only (x4), 10 fog layers (sky = 0)
            _PreSharpColorOut[id.xy] = float4(dbgSky == 9 ? skyFog * 4.0 : float3(0.0, 0.0, 0.0), 1.0);
            return;
        }
#endif
        skyColor += BeamGlow(ro, rd, _MaxDistance);
        _PreSharpColorOut[id.xy] = float4(max(skyColor, 0.0), VeilFarAlpha(hitT)); // linear HDR (bloom, then CSToneMap)
        return;
    }

    float3 hitPos = ro + rd * hitT;
    float4 directAO = _DirectAOIn.Load(int3(id.xy, 0));
    float3 ambient = _GIIn.Load(int3(id.xy, 0)).rgb;
    // exp/dreamy-post (src/look.rs; 0 = none): World 1's halls underground sink further - the
    // ambient light of the terrain darkened with depth below the surface (by height: smooth, no
    // jump between views; the shafts of sunlight keep their strength). Not on the ball, the
    // crystals or an F8 view (albedo exactly 1).
    ambient *= 1.0 - _LookLight.w * smoothstep(LOOK_DEEP_FROM, LOOK_DEEP_FULL, -hitPos.y) * (any(albedoData.rgb != 1.0) ? 1.0 : 0.0);

    // sun light x the denoised sun-disk soft shadow (exp/dreamy-post: x the time of day's tint
    // of it - a calmer, less orange low sun on World 2's rock at the blue hour); ambient
    // (indirect + sky reflections)
    float3 directLight = directAO.rgb * _ShadowIn.Load(int3(id.xy, 0)).x * (1.0 + _LookLight.rgb);
    float contactAO = directAO.a;

    // colored multi-bounce AO on the indirect light (albedo 1 / AO 1 for the ball and the
    // debug views: neutral there)
    float3 totalIrradiance = directLight * lerp(0.86, 1.0, contactAO) + ambient * MultiBounceAO(contactAO, albedoData.rgb);
    float3 litColor = albedoData.rgb * totalIrradiance;
    // dynamic lights, added to the lit surface (fogged with it). Not on the ball, the crystals
    // or an F8 view: those write albedo exactly 1 (no terrain colour has three equal channels)
    [branch]
    if (_DynLightCount != 0u && any(albedoData.rgb != 1.0))
    {
        float3 n = _ResolveNormalIn.Load(int3(id.xy, 0)).xyz;
        litColor += albedoData.rgb * DynamicIrradiance(hitPos, n);
    }

    // Fog in two layers, split by how open the air along the view ray is (baked sky
    // visibility at four points): open air takes the distance fog / aerial perspective in the
    // horizon colour with the sun glare; enclosed air (caves, the Menger interior, deep shafts)
    // a bounded dark haze in the abyss colour. Nothing depends on the height of the hit point
    // any more: the old abyssDepth / heightFog terms keyed on it flipped the fog between the
    // block tops and the shaft bottoms right next to them (the high-altitude bands).
    float3 q0 = ro + rd * (hitT * 0.125);
    float3 q1 = ro + rd * (hitT * 0.375);
    float3 q2 = ro + rd * (hitT * 0.625);
    float3 q3 = ro + rd * (hitT * 0.875);
    float o0 = AirOpenness(q0);
    float o1 = AirOpenness(q1);
    float o2 = AirOpenness(q2);
    float o3 = AirOpenness(q3);
    float openNear = 0.5 * (o0 + o1);
    float openFar = 0.5 * (o2 + o3);
    float openShare = 0.5 * (openNear + openFar);
    float odOpen = max(hitT * _FogDensity, AerialOpticalDepth(ro, rd, hitT)) * openShare;
    float odCave = hitT * 0.25 * ((1.0 - o0) * CaveHazeDensity(q0.y) + (1.0 - o1) * CaveHazeDensity(q1.y)
                                + (1.0 - o2) * CaveHazeDensity(q2.y) + (1.0 - o3) * CaveHazeDensity(q3.y));
    float fogOpen = 1.0 - exp(-min(odOpen, 50.0));
    float fogCave = 1.0 - exp(-min(odCave, 50.0));
    float maxDistFade = smoothstep(_MaxDistance * 0.72, _MaxDistance * 0.98, hitT);

    float sunAir;
    float3 volFog = ComputeVolumetricFog(ro, rd, hitT, sunDir, id.xy, float4(o0, o1, o2, o3), hitT, sunAir);
    float cosTheta = dot(rd, sunDir);
    float3 skyHorizon = EvaluateAtmosphere(normalize(float3(rd.x, max(rd.y, 0.02), rd.z)), sunDir, false, false);
    // sun glare of the haze only where the air along the ray is open and sunlit
    float3 sunScatterTint = EvaluateSunColor(sunDir) * (pow(saturate(cosTheta), 4.0) * 0.25 * sunAir);
    float3 openColor = skyHorizon + sunScatterTint;
    if (_TerrainType == 1) openColor = W2HazeColor(skyHorizon, sunDir, fogOpen) + sunScatterTint * W2_HAZE_GLARE;
    // exp/dreamy-post: the time of day's tint of the aerial perspective (milky cyan over World 1
    // at midday, lavender into the canyon at the golden hour; 0 = none)
    openColor *= 1.0 + _LookFog.rgb;
    // enclosed air: the abyss tint mixed with the time-of-day horizon colour seen at right
    // angles to the sun (no sun halo, the same in every view direction: nothing glows toward
    // the sun through the walls), so caves keep a visible but much lighter haze
    float3 caveColor = _AbyssFogColor.rgb;
    [branch]
    if (fogCave > 0.002)
    {
        float3 sideDir = normalize(float3(-sunDir.z, 0.0, sunDir.x) + float3(1e-3, 0.02, 0.0));
        float hazeSky = (_TerrainType == 0) ? CAVE_HAZE_W1_SKY : ((_TerrainType == 2) ? CAVE_HAZE_W3_SKY : CAVE_HAZE_SKY);
        caveColor = lerp(caveColor, EvaluateAtmosphere(sideDir, sunDir, false, false), hazeSky);
    }
    // the layer nearer the camera goes on last
    float3 cCaveFar = lerp(lerp(litColor, caveColor, fogCave), openColor, fogOpen);
    float3 cOpenFar = lerp(lerp(litColor, openColor, fogOpen), caveColor, fogCave);
    float3 finalLinear = lerp(cOpenFar, cCaveFar, saturate(0.5 + (openNear - openFar)));
    finalLinear = lerp(finalLinear, openColor, maxDistFade);
    finalLinear += volFog;
#ifdef ENABLE_DEBUG_VIEWS
    int dbgFog = (int)(_PostParams.z + 0.5);
    if (dbgFog >= 9)
    {
        // 9: volumetric in-scatter only (x4), 10: R open-air fog, G enclosed-air (cave) fog,
        // B openness of the air along the ray
        _PreSharpColorOut[id.xy] = float4(dbgFog == 9 ? volFog * 4.0 : float3(fogOpen, fogCave, openShare), 1.0);
        return;
    }
#endif
    finalLinear += BeamGlow(ro, rd, hitT);

    _PreSharpColorOut[id.xy] = float4(max(finalLinear, 0.0), VeilFarAlpha(hitT)); // linear HDR (bloom, then CSToneMap)
}

// =========================================================================
// Kernel 3b: still water on World 1's lowest floor (exp/w1-underground-water, src/water.rs)
// =========================================================================
// A flat, shallow water surface over the floor of World 1's lowest halls: the y = -128 floor
// plane under the whole Menger. No terrain lies below it and the water layer holds no step
// (every column is pillar or open from the floor up through the surface; the lowest face above
// the floor is 0.44 m over the water), so the water exists nowhere else and never hangs as a
// film in a shaft. Visual only: the physics never sees it. Added in linear HDR after CSResolve
// (the raymarch and the resolve are untouched) by a pass that runs only while src/water.rs's
// gate is open (World 1 underground); its output then replaces Resolved for every later pass.
// Per pixel whose view ray crosses the plane before its hit:
//  - band-limited ripples: each wave fades out by the pixel footprint (the fine ones first)
//    before it could alias, the fine octave only near the camera (one ray per pixel and no
//    TAA: nothing may flicker)
//  - the bottom through the water: the resolved image moved by the ripples' share of the
//    refraction (the moved sample must lie under the water too), tile grooves on the submerged
//    terrain alone (box-filtered over the footprint, faded to their mean far away), teal
//    absorption over the refracted path and the water's own in-scatter
//  - a one-bounce reflection marched through the Menger alone (the floor plane left out: the
//    reflected rays point up), lit by the irradiance volume with the halls' deep darkening,
//    the sun and the dynamic lights, the ball analytic, in the cave haze; mixed in by Fresnel
//  - near the water (the eye less than ~0.6 m over it, src/water.rs) the reflection fades out
//    to the plain tinted water; pixels whose near-plane point is under the water get the tint
// The alpha (the optical veil's distance weight) is passed through.
static const float WATER_Y = -127.65;            // m: the surface, 0.35 m over the floor
static const float WATER_FLOOR_Y = -128.0;       // World 1's lowest floor (the floor plane)
// Tiles on the submerged terrain: half the finest Menger hole (128 / 162 m) on the Menger's own
// lattice (x, z from 32 m, y from the floor), so the joints meet the block edges; whole in the
// 256 m floating-origin shift (324 tiles)
static const float WATER_TILE = 0.79012346;
static const float WATER_GROUT_WIDTH = 0.045;    // share of a tile (3.6 cm)
static const float WATER_GROUT_DARK = 0.18;      // albedo reduction inside a groove
static const float WATER_GROUT_FADE_LO = 0.35;   // pixel footprint (tiles): the grooves fade to
static const float WATER_GROUT_FADE_HI = 0.7;    // their mean coverage over this range
// Ripples: a wave fades by wavelength / pixel footprint, gone at 2 (Nyquist), whole from 4
static const float WATER_BAND_LO = 2.0;
static const float WATER_BAND_HI = 4.0;
static const float WATER_DETAIL_NEAR = 4.0;      // m: the fine octave whole up to here,
static const float WATER_DETAIL_FAR = 8.0;       // gone from here
// Waves: (m, n) whole cycles per 256 m along x / z (seamless across the floating-origin shift;
// the wavelength is 256 / |(m, n)|), slope amplitude, frequency (Hz: whole multiples of 0.01,
// so src/water.rs wraps the time every 100 s without a jump; slow, ~1/3 of deep-water
// dispersion). 0-2: the base swell (1.5-3 m), 3-4: the fine octave (0.4-0.8 m)
static const float4 WATER_WAVE_0 = float4(79.0, 59.0, 0.016, 0.26);
static const float4 WATER_WAVE_1 = float4(-61.0, 119.0, 0.013, 0.31);
static const float4 WATER_WAVE_2 = float4(159.0, -46.0, 0.010, 0.34);
static const float4 WATER_WAVE_3 = float4(-250.0, -260.0, 0.010, 0.50);
static const float4 WATER_WAVE_4 = float4(420.0, -310.0, 0.007, 0.60);
// Grazing views calm down further (the reflection's distortion grows as the view flattens):
// the slopes x WATER_GRAZE_MIN at a flat view, whole from -rd.y = WATER_GRAZE_HI
static const float WATER_GRAZE_LO = 0.04;
static const float WATER_GRAZE_HI = 0.30;
static const float WATER_GRAZE_MIN = 0.35;
// Teal water: absorption (1/m; red the most) and the single-scatter albedo of the water body
static const float3 WATER_SIGMA = float3(1.5, 0.50, 0.60);
static const float3 WATER_SCATTER = float3(0.010, 0.060, 0.055);
static const float WATER_F0 = 0.02;              // Schlick, water
static const float WATER_ETA = 0.7502;           // air / water (1 / 1.333)
static const float WATER_PATH_MAX = 3.0;         // m: the longest path through the water counted
static const float WATER_SHIFT_MAX = 24.0;       // pixels: the refraction's largest image shift
static const int WATER_REFL_STEPS = 24;          // the reflection march (the Menger alone)
static const float WATER_REFL_MAX = 180.0;       // m: its range
static const int WATER_SUN_STEPS = 20;           // its sun visibility (the baked distance volume)

// Band limit of one wave: 0 where it would alias (wavelength / footprint <= 2), 1 from 4
float WaterBand(float wavelength, float footprint)
{
    return smoothstep(WATER_BAND_LO, WATER_BAND_HI, wavelength / max(footprint, 1e-4));
}

// Slope (dh/dx, dh/dz) of wave w at xz and time t (s), band-limited by the footprint (m)
float2 WaterWaveSlope(float4 w, float2 xz, float t, float footprint)
{
    float k = length(w.xy);
    float ph = 6.2831853 * frac(dot(w.xy, xz) * (1.0 / 256.0) - w.w * t);
    return w.xy * (w.z * WaterBand(256.0 / k, footprint) * cos(ph) / k);
}

// The ripple normal at xz: `footprint` the pixel's footprint on the water (m), `dist` its
// distance, `flat` = -rd.y (the view's slope onto the water), `extra` the shallow-water waves'
// slope (WaterSimSlope, already band-limited): calmed with the ripples at grazing views
float3 WaterNormal(float2 xz, float t, float footprint, float dist, float flat, float2 extra)
{
    float2 s = WaterWaveSlope(WATER_WAVE_0, xz, t, footprint)
             + WaterWaveSlope(WATER_WAVE_1, xz, t, footprint)
             + WaterWaveSlope(WATER_WAVE_2, xz, t, footprint) + extra;
    float near = 1.0 - smoothstep(WATER_DETAIL_NEAR, WATER_DETAIL_FAR, dist);
    [branch]
    if (near > 0.0)
    {
        s += (WaterWaveSlope(WATER_WAVE_3, xz, t, footprint) + WaterWaveSlope(WATER_WAVE_4, xz, t, footprint)) * near;
    }
    s *= lerp(WATER_GRAZE_MIN, 1.0, smoothstep(WATER_GRAZE_LO, WATER_GRAZE_HI, flat));
    return normalize(float3(-s.x, 1.0, -s.y));
}

// Coverage of one family of grooves (a pulse WATER_GROUT_WIDTH wide centred on every whole u)
// over a box footprint w (tiles): the exact box filter of the pulse train, faded to its mean
// as the footprint grows (no moire far away)
float WaterGroutLine(float u, float w)
{
    float g = WATER_GROUT_WIDTH;
    float h = max(w, 1e-3) * 0.5;
    float a = u + 0.5 * g - h;
    float b = u + 0.5 * g + h;
    float ia = floor(a) * g + min(frac(a), g);
    float ib = floor(b) * g + min(frac(b), g);
    return lerp((ib - ia) / (2.0 * h), g, smoothstep(WATER_GROUT_FADE_LO, WATER_GROUT_FADE_HI, w));
}

// Albedo factor of the tile grooves at p on a face with the axis normal na; w: footprint (tiles)
float WaterGrout(float3 p, float3 na, float w)
{
    float3 u = (p - float3(32.0, WATER_FLOOR_Y, 32.0)) * (1.0 / WATER_TILE);
    float2 uv = (abs(na.y) > 0.5) ? u.xz : ((abs(na.x) > 0.5) ? u.zy : u.xy);
    float cu = WaterGroutLine(uv.x, w);
    float cv = WaterGroutLine(uv.y, w);
    return 1.0 - WATER_GROUT_DARK * (1.0 - (1.0 - cu) * (1.0 - cv));
}

// World 1's Menger levels (its preset's iterations; src/water.rs tests that they match)
static const int WATER_MENGER_LEVELS = 4;

// One Menger level at scale s: the cross of holes it carves (q: cell coordinates)
float WaterMengerLevel(float3 q, float s)
{
    float3 a = abs(q * s);
    a = 1.0 - abs(a - 2.0 * floor(a * 0.5) - 1.0);
    float3 r = abs(1.0 - 3.0 * a);
    float da = max(r.x, r.y);
    float db = max(r.y, r.z);
    float dc = max(r.z, r.x);
    return (min(da, min(db, dc)) - 1.0) / (3.0 * s);
}

// World 1's Menger without its floor plane and the LOD fade (EvaluateMengerLod's loop unrolled,
// kept apart so that the raymarch's code stays as it is). The levels only carve, so the distance
// over all but the finest is a lower bound of the whole: over 2 m it is a safe step as it is and
// the finest level (holes of 1.58 m) is skipped
float WaterMengerSDF(float3 wp)
{
    float3 p;
    p.x = RepeatCentered(wp.x + 32.0, MENGER_CELL_SIZE);
    p.z = RepeatCentered(wp.z + 32.0, MENGER_CELL_SIZE);
    p.y = wp.y + MENGER_HALF_CELL;
    float3 q = p / MENGER_HALF_CELL;
    float d = sdBox(q, float3(1.0, 1.0, 1.0));
    float s = 1.0;
    [unroll]
    for (int m = 0; m < WATER_MENGER_LEVELS - 1; m++)
    {
        d = max(d, WaterMengerLevel(q, s));
        s *= 3.0;
    }
    [branch]
    if (d * MENGER_HALF_CELL < 2.0)
    {
        d = max(d, WaterMengerLevel(q, s));
    }
    return d * MENGER_HALF_CELL;
}

// A pillar at the water's height: World 1's Menger cut at WATER_Y, every level (the 2D section
// only - y is a constant, so the compiler folds that axis away). Nothing under the water
// changes with height (src/water.rs), so this is the solid / open mask of the whole layer:
// CSWaterSim's solid cells and CSWater's far floor
bool WaterPillar(float2 xz)
{
    float3 q = float3(RepeatCentered(xz.x + 32.0, MENGER_CELL_SIZE), WATER_Y + MENGER_HALF_CELL,
                      RepeatCentered(xz.y + 32.0, MENGER_CELL_SIZE)) / MENGER_HALF_CELL;
    float d = sdBox(q, float3(1.0, 1.0, 1.0));
    float s = 1.0;
    [unroll]
    for (int m = 0; m < WATER_MENGER_LEVELS; m++)
    {
        d = max(d, WaterMengerLevel(q, s));
        s *= 3.0;
    }
    return d <= 0.0;
}

// ---- Shallow-water waves (CSWaterSim) --------------------------------------------------
// The damped wave equation of shallow water, d2(eta)/dt2 = c^2 lap(eta) - gamma d(eta)/dt with
// c = sqrt(g h) = 1.85 m/s over the 0.35 m of water, on a WATER_SIM_N^2 grid of WATER_SIM_DX
// cells around the ball (src/water.rs moves its origin by whole cells; the step after a move
// reads the previous state shifted by those cells, and cells new at the edge start flat).
// Fixed steps of WATER_SIM_DT (symplectic Euler: c dt / dx = 0.124, stable up to 1/sqrt(2)).
// State (RG16F): x the height eta over the still surface (m), y its rate (m/s). A pillar cell
// (WaterPillar: the Menger cut at the water's height) holds eta 0 and y WATER_SIM_SOLID; its
// fluid neighbours take their own eta for it (Neumann: d(eta)/dn = 0), so the waves reflect
// off the pillars and bend round them. An absorbing band along the edge, clamps and a NaN
// guard. The sources add no net volume: the ball's wake (its waterline bump moved along this
// step's part of its path - what it pushes up ahead it takes from behind; faster than c the
// wavefronts trail it in a V) and the entry / exit ring (a Mexican hat)
static const int WATER_SIM_N = 256;
static const float WATER_SIM_DX = 0.25;          // m: 64 m across
static const float WATER_SIM_DT = 0.016666668;   // s (1 / 60)
static const float WATER_SIM_C2 = 3.43355;       // g h (m2 / s2): 9.81 x 0.35
static const float WATER_SIM_DAMP = 0.5;         // 1/s: a ring fades over a few seconds
static const float WATER_SPONGE_CELLS = 16.0;    // the absorbing band along the edge (4 m)
static const float WATER_SPONGE_DAMP = 12.0;     // 1/s at the edge
static const float WATER_ETA_MAX = 0.12;         // m
static const float WATER_RATE_MAX = 1.0;         // m/s
static const float WATER_SIM_SOLID = 4.0;        // a pillar cell's y (out of the rate's range)
static const int WATER_SIM_CLEAR = 1;            // step flags (the root constants' z): start flat,
static const int WATER_SIM_RING = 2;             // add the ring
// CSWater: the waves' slope fades out from the absorbing band over this many cells further in,
// is drawn this many times as steep (a few cm of height on 0.35 m of water would hardly bend
// the floor's image or the reflections), clamped to this length, and has a shortest wavelength
// of 4 cells for the band limit
static const float WATER_SIM_FADE_CELLS = 24.0;
static const float WATER_SIM_SLOPE_GAIN = 3.0;
static const float WATER_SIM_SLOPE_MAX = 0.25;

Texture2D<float2>   _WaterSimIn    : register(t0); // CSWaterSim: the previous state
RWTexture2D<float2> _WaterSimOut   : register(u0); // CSWaterSim: the next state
Texture2D<float2>   _WaterSimState : register(t3); // CSWater: the current state

// The previous state at cell c of this step's grid (0 off the old grid or when starting flat)
float2 WaterSimPrev(int2 c, int2 shift, bool clear)
{
    int2 s = c + shift;
    [branch]
    if (clear || any((uint2)s >= (uint)WATER_SIM_N)) return float2(0.0, 0.0);
    return _WaterSimIn.Load(int3(s, 0));
}

// The ball's waterline bump (a Gaussian of width w) stretched along len and centred on centre
float WaterWakeBump(float2 p, float2 centre, float2 len, float w)
{
    float2 h = 0.5 * len;
    float2 q = p - centre;
    float2 d = q - h * clamp(dot(q, h) / max(dot(h, h), 1e-8), -1.0, 1.0);
    return exp(-dot(d, d) / (w * w));
}

// One step (root constants: the previous state's shift in cells, flags, the step's index)
[numthreads(8, 8, 1)]
void CSWaterSim(uint3 id : SV_DispatchThreadID)
{
    int2 c = int2(id.xy);
    if (any(c >= WATER_SIM_N)) return;
    int2 shift = int2(_StepSize, _PassPad.x);
    int flags = _PassPad.y;
    bool clear = (flags & WATER_SIM_CLEAR) != 0;
    // (cell centres are exact in float: the mask is the same cell for cell after any shift)
    float2 xz = (_WaterGrid.xy + float2(c) + 0.5) * WATER_SIM_DX;
    [branch]
    if (WaterPillar(xz))
    {
        _WaterSimOut[c] = float2(0.0, WATER_SIM_SOLID);
        return;
    }
    float2 s = WaterSimPrev(c, shift, clear);
    float eta = s.x;
    float rate = s.y;
    // Laplacian: a pillar neighbour counts as this cell; off the grid the surface is still
    float lap = 0.0;
    [unroll]
    for (int k = 0; k < 4; k++)
    {
        int2 o = (k < 2) ? int2(k * 2 - 1, 0) : int2(0, k * 2 - 5);
        float2 n = WaterSimPrev(c + o, shift, clear);
        lap += (n.y > 2.0) ? 0.0 : n.x - eta;
    }
    lap *= 1.0 / (WATER_SIM_DX * WATER_SIM_DX);
    // the absorbing band: the damping rises toward the edge, where the height relaxes to 0
    int2 e2 = min(c, WATER_SIM_N - 1 - c);
    float sp = saturate(1.0 - float(min(e2.x, e2.y)) / WATER_SPONGE_CELLS);
    sp *= sp;
    rate = (rate + WATER_SIM_DT * WATER_SIM_C2 * lap) / (1.0 + WATER_SIM_DT * (WATER_SIM_DAMP + WATER_SPONGE_DAMP * sp));
    eta = (eta + WATER_SIM_DT * rate) / (1.0 + WATER_SIM_DT * WATER_SPONGE_DAMP * 0.5 * sp);
    // the wake: the bump moved over this step's part of the path (the same shape at both ends)
    [branch]
    if (_WaterSrc.x > 0.0)
    {
        float steps = max(_WaterGrid.z, 1.0);
        float2 a = lerp(_WaterSeg.xy, _WaterSeg.zw, float(_PassPad.z) / steps);
        float2 b = lerp(_WaterSeg.xy, _WaterSeg.zw, float(_PassPad.z + 1) / steps);
        eta += _WaterSrc.x * (WaterWakeBump(xz, b, b - a, _WaterSrc.y) - WaterWakeBump(xz, a, b - a, _WaterSrc.y));
    }
    // the ring: (1 - r^2) exp(-r^2) holds no net volume
    [branch]
    if ((flags & WATER_SIM_RING) != 0)
    {
        float2 q = (xz - _WaterRing.xy) / _WaterSrc.w;
        float r2 = dot(q, q);
        eta += _WaterSrc.z * (1.0 - r2) * exp(-r2);
    }
    // clamps; NaN / Inf start over flat (every comparison with NaN fails)
    eta = (abs(eta) < 1.0) ? clamp(eta, -WATER_ETA_MAX, WATER_ETA_MAX) : 0.0;
    rate = (abs(rate) < 100.0) ? clamp(rate, -WATER_RATE_MAX, WATER_RATE_MAX) : 0.0;
    _WaterSimOut[c] = float2(eta, rate);
}

// CSWater: the waves' slope (d(eta)/dx, d(eta)/dz) at xz, 0 off the grid. Central differences
// on the cells (a pillar neighbour taken as the cell itself, as CSWaterSim has it), bilinear
// over the four cells round xz - the fluid ones only, so nothing is filtered across a pillar's
// marker - with every height carried `ahead` seconds by its rate to the frame's time. Faded
// out toward the absorbing band and clamped
float2 WaterSimSlope(float2 xz, float ahead)
{
    float2 g = xz * (1.0 / WATER_SIM_DX) - _WaterGrid.xy - 0.5; // texel-centre coordinates
    float edge = min(min(g.x, g.y), float(WATER_SIM_N - 1) - max(g.x, g.y));
    float fade = smoothstep(WATER_SPONGE_CELLS, WATER_SPONGE_CELLS + WATER_SIM_FADE_CELLS, edge);
    [branch]
    if (fade <= 0.0) return float2(0.0, 0.0);
    float2 b = floor(g);
    float2 f = g - b;
    // the 4 x 4 cells b - 1 .. b + 2: four gathers of the heights and four of the rates
    // (gather k covers the 2 x 2 block at o = 2 (k & 1, k >> 1): w (0, 0), z (1, 0), x (0, 1), y (1, 1))
    float hgt[16];
    bool wall[16];
    [unroll]
    for (int k = 0; k < 4; k++)
    {
        int2 o = int2(k & 1, k >> 1) * 2;
        float2 uv = (b + float2(o)) * (1.0 / WATER_SIM_N);
        float4 e4 = _WaterSimState.GatherRed(s_LinearClamp, uv);
        float4 r4 = _WaterSimState.GatherGreen(s_LinearClamp, uv);
        float4 h4 = e4 + r4 * ahead;
        bool4 w4 = r4 > 2.0;
        int i = o.y * 4 + o.x;
        hgt[i] = h4.w;     wall[i] = w4.w;
        hgt[i + 1] = h4.z; wall[i + 1] = w4.z;
        hgt[i + 4] = h4.x; wall[i + 4] = w4.x;
        hgt[i + 5] = h4.y; wall[i + 5] = w4.y;
    }
    float2 slope = float2(0.0, 0.0);
    float wsum = 0.0;
    [unroll]
    for (int j = 0; j < 4; j++)
    {
        int2 cc = int2(1 + (j & 1), 1 + (j >> 1));
        int i = cc.y * 4 + cc.x;
        float w = (((j & 1) != 0) ? f.x : 1.0 - f.x) * (((j >> 1) != 0) ? f.y : 1.0 - f.y);
        w = wall[i] ? 0.0 : w;
        float h = hgt[i];
        float hx1 = wall[i + 1] ? h : hgt[i + 1];
        float hx0 = wall[i - 1] ? h : hgt[i - 1];
        float hz1 = wall[i + 4] ? h : hgt[i + 4];
        float hz0 = wall[i - 4] ? h : hgt[i - 4];
        slope += w * float2(hx1 - hx0, hz1 - hz0);
        wsum += w;
    }
    slope *= fade * WATER_SIM_SLOPE_GAIN / (max(wsum, 1e-4) * 2.0 * WATER_SIM_DX);
    return slope * min(1.0, WATER_SIM_SLOPE_MAX / max(length(slope), 1e-6));
}

float3 WaterMengerNormal(float3 p)
{
    float2 e = float2(0.01, -0.01);
    return normalize(
        e.xyy * WaterMengerSDF(p + e.xyy) +
        e.yyx * WaterMengerSDF(p + e.yyx) +
        e.yxy * WaterMengerSDF(p + e.yxy) +
        e.xxx * WaterMengerSDF(p + e.xxx));
}

// Sun visibility of a reflected surface point (p already off the surface): a march toward the
// sun through the baked distance volume. Out of the Menger's top: lit; out of steps below it:
// shadow (the roof covers it, as in EstimateBounceSunVis)
float WaterSunVis(float3 p, float3 sunDir)
{
    float t = 0.0;
    [loop]
    for (int i = 0; i < WATER_SUN_STEPS; i++)
    {
        float3 q = p + sunDir * t;
        if (q.y > 0.0) return 1.0;
        float d = SampleSdfVol(q);
        if (d < 0.05) return 0.0;
        t += clamp(d * 0.9, 0.5, 16.0);
    }
    return 0.0;
}

// Ambient light at a terrain point as the raymarch takes it (the irradiance volume over its
// floor of the time-of-day sky), with CSResolve's deep darkening of World 1's halls
float3 WaterAmbient(float3 p, float3 n, float3 rd, float3 sunDir)
{
    float3 e = SampleIrradiance(p + n * IRR_NORMAL_OFFSET - rd * IRR_VIEW_OFFSET, n) * _GIIntensity;
    e = max(e, EvaluateGISky(float3(0.0, 1.0, 0.0), sunDir) * (IRR_FLOOR * 0.34 / GISkyFill(sunDir) * _GIIntensity));
    return e * (1.0 - _LookLight.w * smoothstep(LOOK_DEEP_FROM, LOOK_DEEP_FULL, -p.y));
}

// Light through `path` metres of water: absorbed, plus the water's in-scatter of the ambient `amb`
float3 WaterBody(float3 c, float path, float3 amb)
{
    float3 tr = exp(-WATER_SIGMA * path);
    return c * tr + WATER_SCATTER * amb * (1.0 - tr);
}

// The reflection seen at water point pw along r (r.y > 0): the terrain lit as CSResolve lights it
// (without the contact AO), the ball, or the sky out of the Menger's top; in the cave haze over
// both legs (odCam: the haze's optical depth from the camera to pw)
float3 WaterReflection(float3 pw, float3 r, float odCam, float3 sunDir, float3 caveColor)
{
    float t = 0.0;
    bool escaped = false;
    [loop]
    for (int i = 0; i < WATER_REFL_STEPS; i++)
    {
        float3 p = pw + r * t;
        if (p.y > 0.0)
        {
            escaped = true;
            break;
        }
        float d = WaterMengerSDF(p);
        if (d < 0.01 + 0.002 * t)
        {
            break;
        }
        t += d;
        if (t > WATER_REFL_MAX) break;
    }
    t = min(t, WATER_REFL_MAX);
    // No fade of its own into the haze: the cave haze over both legs (below) is the direct
    // view's fog at the mirrored point's distance, so the reflection carries on from the wall
    // above the waterline at every distance. A fade over the reflected leg bent a corridor's
    // wall reflections into a bright pool; one over the whole path fogged the reflection twice
    // (a flat bright sheet with a hard edge along the far waterline)
    float3 c;
    [branch]
    if (escaped)
    {
        c = EvaluateAtmosphere(r, sunDir, false, false);
    }
    else
    {
        // a hit: its face. A ray out of steps or range has run along a face (the wall it
        // grazes, or a corridor's sides far down it): lit as the face it is nearest to, as a hit
        // there is, so hits and misses shade alike (lit as a wall facing back, the misses read
        // as dark streaks down the corridor)
        float3 ph = pw + r * t;
        float3 n = SnapToMajorAxis(WaterMengerNormal(ph), r);
        float3 e = WaterAmbient(ph, n, r, sunDir);
        float ndl = dot(n, sunDir);
        [branch]
        if (ndl > 0.0 && sunDir.y > 0.0)
        {
            e += EvaluateSunColor(sunDir) * (1.0 + _LookLight.rgb) * (ndl * WaterSunVis(ph + n * 0.75, sunDir));
        }
        [branch]
        if (_DynLightCount != 0u)
        {
            e += DynamicIrradiance(ph, n);
        }
        c = W1Colour(n) * e;
    }
    // the ball (analytic), shaded as the raymarch's ball with the dim cave environment
    float tBall = (_PlayerState.z > 0.5) ? RaySphereHit(pw, r, _PlayerPosRadius.xyz, _PlayerPosRadius.w) : NO_HIT;
    [branch]
    if (tBall < t)
    {
        t = tBall;
        float3 nb = normalize(pw + r * t - _PlayerPosRadius.xyz);
        float nv = saturate(dot(nb, -r));
        float3 f0 = lerp(float3(0.04, 0.04, 0.04), BALL_BASE_COLOR, BALL_METALLIC);
        float3 fEnv = f0 + (1.0 - f0) * pow(1.0 - nv, 5.0);
        float3 irrB = SampleIrradiance(_PlayerPosRadius.xyz + nb * (_PlayerPosRadius.w + IRR_NORMAL_OFFSET), nb) * _GIIntensity;
        float rim = (1.0 - nv) * (1.0 - nv);
        c = BALL_BASE_COLOR * (1.0 - BALL_METALLIC) * irrB + EvaluateGISky(nb, sunDir) * (0.6 * (1.0 - BALL_ROUGHNESS)) * fEnv
          + float3(1.0, 0.55, 0.15) * (_PlayerState.x * (0.35 + 1.6 * rim));
    }
    float od = odCam + t * CaveHazeDensity(pw.y + 0.5 * r.y * t);
    return lerp(c, caveColor, 1.0 - exp(-min(od, 50.0)));
}

// The enclosed-air haze colour as CSResolve has it (the abyss tint with the time-of-day sky seen
// at right angles to the sun): the same for every pixel, so one thread of a group evaluates it
groupshared float3 gs_WaterCaveColor;

[numthreads(8, 8, 1)]
void CSWater(uint3 id : SV_DispatchThreadID, uint gi : SV_GroupIndex)
{
    float3 sunDir = normalize(_SunDir.xyz);
    if (gi == 0)
    {
        float3 sideDir = normalize(float3(-sunDir.z, 0.0, sunDir.x) + float3(1e-3, 0.02, 0.0));
        gs_WaterCaveColor = lerp(_AbyssFogColor.rgb, EvaluateAtmosphere(sideDir, sunDir, false, false), CAVE_HAZE_W1_SKY);
    }
    GroupMemoryBarrierWithGroupSync();
    uint width = (uint)_ScreenSize.x;
    uint height = (uint)_ScreenSize.y;
    if (id.x >= width || id.y >= height) return;

    float4 src = _WaterHdrIn.Load(int3(id.xy, 0));
    float4 albedoData = _WaterAlbedoIn.Load(int3(id.xy, 0));
    // (sky: no terrain within range - never under the water up close)
    float tEnd = (albedoData.a > 0.0) ? albedoData.a : 1e9;
    float3 ro, rd;
    GetPrimaryRay(id.xy, ro, rd);
    bool under = ro.y < WATER_Y;
    float tw = (rd.y < -1e-5) ? (WATER_Y - ro.y) / rd.y : 1e9;
    // Far floor hits. Past _LodDistance CSRaymarch accepts a hit anywhere in its distance-scaled
    // shell (up to 0.0025 t over the surface), and a grazing ray that runs out of its steps
    // ends as a hit wherever it stopped (up to 0.06 t over the surface: TracePrimary's last
    // test). So from ~140 m on a grazing ray stops over the water plane, and the water ended
    // there in a straight line: the far dark band. An upward face inside the shell over the
    // floor is the floor; a stopped ray's is too, where the water plane under it is open (not
    // a pillar's section). Either hit is taken down onto the floor - over the water only where
    // the floor is the nearest surface to it. At a wall's or an opening's foot a shell hit or a
    // stopped ray takes the faceted normal of the floor beside it, and the water plane under a
    // grazing ray lies far behind the wall it stopped at (in the open beyond): that alone cut
    // triangles of water into the walls along the waterline
    float3 nHit = _WaterNormalIn.Load(int3(id.xy, 0)).xyz;
    [branch]
    if (tEnd < 1e8 && rd.y < -1e-5 && nHit.y > 0.7)
    {
        float hitH = ro.y + rd.y * tEnd - WATER_FLOOR_Y;
        bool floorHit = hitH < max(_VoxelSize * 0.45, tEnd * 0.0025) * 1.1 + 0.02
            || (tEnd > _LodDistance && hitH < tEnd * 0.06 && !WaterPillar((ro + rd * tw).xz));
        [branch]
        if (floorHit && hitH > WATER_Y - WATER_FLOOR_Y)
        {
            floorHit = hitH < WaterMengerSDF(ro + rd * tEnd);
        }
        if (floorHit)
        {
            tEnd = (WATER_FLOOR_Y - ro.y) / rd.y;
        }
    }
    float3 col = src.rgb;
    [branch]
    if (under || tw < min(tEnd, _MaxDistance))
    {
        float3 up = float3(0.0, 1.0, 0.0);
        float3 pw = under ? ro : ro + rd * tw;
        // the light in the water: the irradiance over the surface, darkened as the halls' is
        float3 amb = WaterAmbient(float3(pw.x, WATER_Y, pw.z), up, rd, sunDir);
        [branch]
        if (under)
        {
            // the near-plane point under the water (the lowest camera's bottom rows): the tint
            // alone, up to the surface or the hit
            float tUp = (rd.y > 1e-5) ? (WATER_Y - ro.y) / rd.y : 1e9;
            col = WaterBody(src.rgb, min(min(tEnd, tUp), WATER_PATH_MAX), amb);
        }
        else
        {
            float3 ro1, rd1, ro2, rd2;
            GetPrimaryRay(id.xy + uint2(1, 0), ro1, rd1);
            GetPrimaryRay(id.xy + uint2(0, 1), ro2, rd2);
            float3 dRx = rd1 - rd;
            float3 dRy = rd2 - rd;
            float pixAng = max(length(dRx), 1e-6);
            // the pixel's footprint on the water (m): its longer axis, stretched at grazing angles
            float footprint = tw * pixAng / max(-rd.y, 0.05);
            // the shallow-water waves (CSWaterSim), band-limited as a wave of 4 cells
            float simW = _WaterParams.w * WaterBand(4.0 * WATER_SIM_DX, footprint);
            float2 simSlope = float2(0.0, 0.0);
            [branch]
            if (simW > 0.0)
            {
                simSlope = WaterSimSlope(pw.xz, _WaterGrid.w) * simW;
            }
            float3 n = WaterNormal(pw.xz, _WaterParams.y, footprint, tw, -rd.y, simSlope);
            float fresnel = WATER_F0 + (1.0 - WATER_F0) * pow(1.0 - saturate(dot(-rd, n)), 5.0);

            // The bottom: the hit moved by the ripples' share of the refraction (its image shift
            // through the local ray derivatives), only onto a pixel under the water as well
            float3 rr0 = refract(rd, up, WATER_ETA);
            float3 rr = refract(rd, n, WATER_ETA);
            float tBottom = min(tEnd, tw + WATER_PATH_MAX);
            float3 shift = (rr - rr0) * (tBottom - tw);
            float2 off = float2(dot(shift, dRx), dot(shift, dRy)) / (tBottom * pixAng * pixAng);
            off *= min(1.0, WATER_SHIFT_MAX / max(length(off), 1e-4));
            float2 q = float2(id.xy) + 0.5 + off;
            int2 qi = clamp(int2(q), int2(0, 0), int2((int)width - 1, (int)height - 1));
            float hitQ = _WaterAlbedoIn.Load(int3(qi, 0)).a;
            float3 rdq = normalize(rd + dRx * off.x + dRy * off.y);
            bool okQ = hitQ > 0.0 && rdq.y < -1e-5 && (WATER_Y - ro.y) / rdq.y < hitQ;
            float3 bottom = okQ ? _WaterHdrIn.SampleLevel(s_LinearClamp, q * _ScreenSize.zw, 0.0).rgb : src.rgb;
            // tile grooves on the submerged floor only (its upward faces; not the walls' or the
            // pillars' sides under the water, nor the ball or a crystal: albedo exactly 1)
            float3 pb = ro + rd * tBottom + shift;
            [branch]
            if (tEnd < 1e8 && pb.y < WATER_Y && nHit.y > 0.7 && any(albedoData.rgb != 1.0))
            {
                float3 na = SnapToMajorAxis(nHit, rd);
                float wTiles = tBottom * pixAng / (max(abs(dot(rd, na)), 0.08) * WATER_TILE);
                bottom *= WaterGrout(pb, na, wTiles);
            }
            // absorbed over the refracted path down to it. The image already holds the air's haze
            // up to the surface: only the light behind it goes through the water (absorbing the
            // haze as well read the far water darker than the fog), the haze laid back over it
            float drop = max(WATER_Y - (ro.y + rd.y * tBottom), 0.0);
            float odCam = tw * CaveHazeDensity(0.5 * (ro.y + WATER_Y));
            float haze = 1.0 - exp(-min(odCam, 50.0));
            float3 fog = gs_WaterCaveColor * haze;
            bottom = WaterBody(max(bottom - fog, 0.0), min(drop / max(-rr0.y, 0.3), WATER_PATH_MAX), amb * (1.0 - haze)) + fog;

            // the reflection, faded out as the eye comes down to the water (src/water.rs). Its
            // colour takes the haze over the camera's leg as well (WaterReflection): where that
            // leg alone lets less than 1/256 through, the march could not change the pixel and
            // is skipped
            float reflW = fresnel * _WaterParams.z;
            float3 refl = gs_WaterCaveColor;
            [branch]
            if (reflW > 0.001 && haze < 1.0 - 1.0 / 256.0)
            {
                float3 r = reflect(rd, n);
                r = normalize(float3(r.x, max(r.y, 0.02), r.z));
                refl = WaterReflection(pw, r, odCam, sunDir, gs_WaterCaveColor);
            }
            col = lerp(bottom, refl, reflW);
        }
    }
    _WaterOut[id.xy] = float4(lerp(src.rgb, max(col, 0.0), _WaterParams.x), src.a);
}

// =========================================================================
// Kernel 4: full-res upscale + FXAA + light CAS + speed effects + HUD
// =========================================================================

// ---- HUD overlay (8x8 bitmap font, see src/hud.rs for the buffer layout) ----
StructuredBuffer<uint> _HudData : register(t8);
static const uint HUD_FONT_WORDS = 190;
static const uint HUD_MAX_LINES = 8;
static const uint HUD_LINE_WORDS = 20;

uint HudByte(uint wordIndex, uint byteIndex)
{
    return (_HudData[wordIndex + (byteIndex >> 2)] >> ((byteIndex & 3) * 8)) & 0xFF;
}

// 1 if the glyph pixel at line-local position p is set
float HudGlyph(uint lineBase, int2 p, uint scale, uint len)
{
    if (p.x < 0 || p.y < 0) return 0.0;
    uint2 g = uint2(p) / scale;            // font pixel
    uint ci = g.x >> 3;                     // character index
    if (ci >= len || g.y >= 8) return 0.0;
    uint ch = HudByte(lineBase + 4, ci);
    if (ch < 0x20 || ch > 0x7E) return 0.0;
    uint row = HudByte(0, (ch - 0x20) * 8 + g.y);
    return (float)((row >> (g.x & 7)) & 1);
}

float3 HudOverlay(int2 px, float3 color)
{
    [loop]
    for (uint i = 0; i < HUD_MAX_LINES; i++)
    {
        uint lineBase = HUD_FONT_WORDS + i * HUD_LINE_WORDS;
        uint w0 = _HudData[lineBase];
        uint w1 = _HudData[lineBase + 1];
        uint len = (w1 >> 8) & 0xFF;
        if (len == 0) continue;
        uint scale = w1 & 0xFF;
        int2 origin = int2(w0 & 0xFFFF, w0 >> 16);
        int2 local = px - origin;
        int2 size = int2(len * 8 * scale, 8 * scale);
        // AABB incl. the drop shadow (offset by `scale` px right/down)
        if (local.x < 0 || local.y < 0 || local.x >= size.x + (int)scale || local.y >= size.y + (int)scale) continue;

        uint w2 = _HudData[lineBase + 2];
        float3 textColor = float3(w2 & 0xFF, (w2 >> 8) & 0xFF, (w2 >> 16) & 0xFF) / 255.0;
        float alpha = (float)(w2 >> 24) / 255.0;

        float shadow = HudGlyph(lineBase, local - int2(scale, scale), scale, len);
        float text = HudGlyph(lineBase, local, scale, len);
        color = lerp(color, float3(0.0, 0.0, 0.0), shadow * 0.65 * alpha);
        color = lerp(color, textColor, text * alpha);
    }
    return color;
}

float4 SampleInternal(float2 uv)
{
    return _PreSharpColorIn.SampleLevel(s_LinearClamp, uv, 0);
}

float FxaaLuma(float3 c)
{
    return dot(c, float3(0.299, 0.587, 0.114));
}

// FXAA (console-style 3.11 variant) evaluated at an output pixel on the internal-resolution
// image: the jaggies live at internal resolution, so the taps are one internal texel apart.
float3 Fxaa(float2 uv, float2 texel, float3 rgbM)
{
    const float FXAA_REDUCE_MIN = 1.0 / 128.0;
    const float FXAA_REDUCE_MUL = 1.0 / 8.0;
    const float FXAA_SPAN_MAX = 8.0;

    float3 rgbNW = SampleInternal(uv + float2(-0.5, -0.5) * texel).rgb;
    float3 rgbNE = SampleInternal(uv + float2( 0.5, -0.5) * texel).rgb;
    float3 rgbSW = SampleInternal(uv + float2(-0.5,  0.5) * texel).rgb;
    float3 rgbSE = SampleInternal(uv + float2( 0.5,  0.5) * texel).rgb;
    float lumaNW = FxaaLuma(rgbNW);
    float lumaNE = FxaaLuma(rgbNE);
    float lumaSW = FxaaLuma(rgbSW);
    float lumaSE = FxaaLuma(rgbSE);
    float lumaM  = FxaaLuma(rgbM);
    float lumaMin = min(lumaM, min(min(lumaNW, lumaNE), min(lumaSW, lumaSE)));
    float lumaMax = max(lumaM, max(max(lumaNW, lumaNE), max(lumaSW, lumaSE)));
    if (lumaMax - lumaMin < max(0.0312, lumaMax * 0.125)) return rgbM; // flat area

    float2 dir;
    dir.x = -((lumaNW + lumaNE) - (lumaSW + lumaSE));
    dir.y =  ((lumaNW + lumaSW) - (lumaNE + lumaSE));
    float dirReduce = max((lumaNW + lumaNE + lumaSW + lumaSE) * (0.25 * FXAA_REDUCE_MUL), FXAA_REDUCE_MIN);
    float rcpDirMin = 1.0 / (min(abs(dir.x), abs(dir.y)) + dirReduce);
    dir = clamp(dir * rcpDirMin, -FXAA_SPAN_MAX, FXAA_SPAN_MAX) * texel;

    float3 rgbA = 0.5 * (SampleInternal(uv + dir * (1.0 / 3.0 - 0.5)).rgb +
                         SampleInternal(uv + dir * (2.0 / 3.0 - 0.5)).rgb);
    float3 rgbB = rgbA * 0.5 + 0.25 * (SampleInternal(uv + dir * -0.5).rgb +
                                       SampleInternal(uv + dir *  0.5).rgb);
    float lumaB = FxaaLuma(rgbB);
    return (lumaB < lumaMin || lumaB > lumaMax) ? rgbA : rgbB;
}

// Speed effect 1: lens distortion. Barrel-type remap of the sample UV that keeps the
// corners in place (no black borders) and leaves the centre almost untouched.
float2 SpeedLensUV(float2 uv, float fx)
{
    float k = 0.08 * fx;
    float2 aspect = float2(_OutputSize.x * _OutputSize.w, 1.0);
    float2 p = (uv - 0.5) * aspect;
    float r2 = dot(p, p);
    float rMax2 = dot(0.5 * aspect, 0.5 * aspect);
    float scale = (1.0 + k * r2) / (1.0 + k * rMax2);
    return 0.5 + (uv - 0.5) * scale;
}

// Uniform [0, 1) white noise from a pixel and a frame (integer hash)
float HashU01(uint2 p, uint frame)
{
    uint h = p.x * 1973u + p.y * 9277u + frame * 26699u;
    h = (h ^ (h >> 16)) * 0x7feb352du;
    h = (h ^ (h >> 15)) * 0x846ca68bu;
    h ^= h >> 16;
    return float(h >> 8) / 16777216.0;
}

// exp/dreamy-post (src/look.rs): the CAS fade over bright neighbourhoods (display luma of the
// brightest tap), and the grain's weight by display luma (0 at black and from the light tones on)
static const float CAS_FADE_LO = 0.45;
static const float CAS_FADE_HI = 0.85;
static const float GRAIN_BLACK = 0.10;     // fades in up to here ...
static const float GRAIN_LIGHT_LO = 0.35;  // ... and out over this range
static const float GRAIN_LIGHT_HI = 0.70;
static const uint  GRAIN_SALT_X = 4093u;   // its own noise, not the dither's
static const uint  GRAIN_SALT_Y = 2731u;
static const uint  GRAIN_SALT_FRAME = 0x5bd1e995u;
float GrainWeight(float y) { return smoothstep(0.0, GRAIN_BLACK, y) * (1.0 - smoothstep(GRAIN_LIGHT_LO, GRAIN_LIGHT_HI, y)); }

[numthreads(8, 8, 1)]
void CSCAS(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= (uint)_OutputSize.x || id.y >= (uint)_OutputSize.y) return;

    float2 uv = (float2(id.xy) + 0.5) * _OutputSize.zw;
    float speedFx = saturate(_PostParams.y);
    if (speedFx > 0.001) uv = SpeedLensUV(uv, speedFx);

    float2 texel = _ScreenSize.zw; // internal texel
    float4 center = SampleInternal(uv);
    float3 result = center.rgb;

    if (center.a >= 0.5)
    {
        // 1. FXAA on the tone-mapped image
        result = Fxaa(uv, texel, center.rgb);

        // 2. Light CAS (display-referred input, neighbours one internal texel away)
        if (_SharpenStrength > 0.001)
        {
            float3 n = SampleInternal(uv + float2(0.0, -texel.y)).rgb;
            float3 s = SampleInternal(uv + float2(0.0,  texel.y)).rgb;
            float3 e = SampleInternal(uv + float2( texel.x, 0.0)).rgb;
            float3 w = SampleInternal(uv + float2(-texel.x, 0.0)).rgb;
            float3 minRGB = min(result, min(min(n, s), min(e, w)));
            float3 maxRGB = max(result, max(max(n, s), max(e, w)));
            float3 amp = sqrt(saturate(min(minRGB, 1.0 - maxRGB) / max(maxRGB, 1e-4)));
            float3 weight = amp * (-1.0 / lerp(8.0, 5.0, saturate(_SharpenStrength)));
            // exp/dreamy-post: less sharpening where the neighbourhood is bright (sunlit white
            // walls, sky edges, a cave mouth, the moon) - by its brightest tap, so the dark side
            // of such an edge is spared as well (with the clamp below: no dark fringe)
            weight *= 1.0 - _LookHalo.w * smoothstep(CAS_FADE_LO, CAS_FADE_HI, FxaaLuma(maxRGB));
            result = saturate((result + (n + s + e + w) * weight) / max(1.0 + 4.0 * weight, 1e-4));
            // no undershoot below the darkest neighbour next to a bright one: the sharpening
            // drew a dark fringe along white-wall / window and Shard edges
            result = max(result, minRGB * step(0.5, maxRGB));
        }
    }

    // 3. Speed effect 2: radial blur toward the centre + faint chromatic aberration,
    //    outer screen only (r > 0.35) so the ball in the middle stays crisp
    if (speedFx > 0.001)
    {
        float2 aspect = float2(_OutputSize.x * _OutputSize.w, 1.0);
        float2 fromC = uv - 0.5;
        float r = length(fromC * aspect) / length(0.5 * aspect); // 0 centre .. 1 corner
        float edge = smoothstep(0.35, 0.95, r) * speedFx;
        if (edge > 0.001)
        {
            float2 radial = fromC / max(length(fromC), 1e-4);
            float2 step = -radial * (_OutputSize.zw * 6.0 * edge);  // up to ~6 px per tap
            float3 blur = result;
            [unroll]
            for (int i = 1; i <= 4; i++) blur += SampleInternal(uv + step * i).rgb;
            blur *= 0.2;
            float2 ca = radial * (_OutputSize.zw * 2.5 * edge);       // up to ~2.5 px
            blur.r = lerp(blur.r, SampleInternal(uv + ca).r, 0.5);
            blur.b = lerp(blur.b, SampleInternal(uv - ca).b, 0.5);
            result = lerp(result, blur, saturate(edge * 1.2));
        }
    }

    // 4. Triangular-distribution dither of +-1 sRGB step before the 8-bit store: no banding in
    //    the sky gradients or the dark cave / underground walls. The sum of two independent
    //    uniform noises - interleaved gradient noise and an integer hash, both moving every
    //    frame. (Two shifted interleaved-gradient noises are correlated: their sum came out
    //    nearly uniform, not triangular.)
    float n1 = IGN(float2(id.xy) + 5.588238 * float(_FrameIndex & 63));
    float n2 = HashU01(id.xy, (uint)_FrameIndex);
    result += (n1 + n2 - 1.0) / 255.0;
    // 5. exp/dreamy-post film grain: monochrome, new every frame, a tiny amplitude, on the dark
    //    to mid tones only - none on black (zero-mean noise clipped at 0 would lift it) and none
    //    on the bright white walls
    [branch]
    if (_LookTone.z > 0.0)
    {
        float y = FxaaLuma(result);
        float g = HashU01(id.xy + uint2(GRAIN_SALT_X, GRAIN_SALT_Y), (uint)_FrameIndex ^ GRAIN_SALT_FRAME) * 2.0 - 1.0;
        result += g * _LookTone.z * GrainWeight(y);
    }
    // 6. HUD last, so the bitmap text stays crisp (and undithered)
    _ResultColorOut[id.xy] = float4(HudOverlay(int2(id.xy), result), 1.0);
}

// =========================================================================
// Terrain volume bakes (start-up and world switch only)
// =========================================================================
// CSBakeSdf: distance at each texel centre. The Menger box-fold SDF is already a metric
// bound. The canyon (x0.26) and gyroid (/0.24) fields are not metric: near the surface
// the gradient-normalised (first-order) distance is used, but only up to SDF_VOL_FIRST_ORDER_CAP;
// further out it overestimates badly (up to 17 m next to cliffs / cave walls), so the
// stored value is never more than max(capped first-order, raw field value) and the raw
// field is itself a safe bound. Checked on the CPU by
// sdf::tests::normalised_distance_is_conservative (worst step overshoot ~0.15 m).
static const float SDF_VOL_SAFETY = 0.85;
static const float SDF_VOL_MAX = 24.0;
static const float SDF_VOL_MIN_GRAD = 0.15;
static const float SDF_VOL_FIRST_ORDER_CAP = 2.0;

[numthreads(4, 4, 4)]
void CSBakeSdf(uint3 id : SV_DispatchThreadID)
{
    if (any(id >= (uint3)VOL_SIZE)) return;
    float3 p = float3(id) + 0.5;
    p.y += VOL_Y0;
    float f = FractalSDF(p);
    float d = f;
    if (_TerrainType != 0)
    {
        const float e = 0.25;
        float3 g = float3(
            FractalSDF(p + float3(e, 0.0, 0.0)) - FractalSDF(p - float3(e, 0.0, 0.0)),
            FractalSDF(p + float3(0.0, e, 0.0)) - FractalSDF(p - float3(0.0, e, 0.0)),
            FractalSDF(p + float3(0.0, 0.0, e)) - FractalSDF(p - float3(0.0, 0.0, e))) / (2.0 * e);
        float firstOrder = f / max(length(g), SDF_VOL_MIN_GRAD) * SDF_VOL_SAFETY;
        d = max(min(firstOrder, SDF_VOL_FIRST_ORDER_CAP), f);
    }
    _SdfVolOut[id] = clamp(d, -SDF_VOL_MAX, SDF_VOL_MAX);
}

// CSBakeSkyVis: share of 16 evenly spread upper-hemisphere directions (Fibonacci, equal
// area) that reach the sky, marched through the fresh SDF volume. Deep inside the rock -> 0,
// above the terrain ceiling -> 1. Texels near a surface start just outside it so the
// trilinear blur of that surface does not block every ray.
static const int   SKYVIS_DIRS = 16;
static const int   SKYVIS_STEPS = 22;
static const float SKYVIS_MAX_DIST = 72.0;

[numthreads(4, 4, 4)]
void CSBakeSkyVis(uint3 id : SV_DispatchThreadID)
{
    if (any(id >= (uint3)VOL_SIZE)) return;
    float3 p = float3(id) + 0.5;
    p.y += VOL_Y0;
    float exitY = TerrainCeilingY() + CEILING_EXIT_MARGIN;
    if (p.y > exitY) { _SkyVisVolOut[id] = 1.0; return; }
    float d0 = _SdfVol.Load(int4(id, 0));
    if (d0 < -3.0) { _SkyVisVolOut[id] = 0.0; return; }
    if (d0 < 1.2)
    {
        float3 g = float3(
            SampleSdfVol(p + float3(1.0, 0.0, 0.0)) - SampleSdfVol(p - float3(1.0, 0.0, 0.0)),
            SampleSdfVol(p + float3(0.0, 1.0, 0.0)) - SampleSdfVol(p - float3(0.0, 1.0, 0.0)),
            SampleSdfVol(p + float3(0.0, 0.0, 1.0)) - SampleSdfVol(p - float3(0.0, 0.0, 1.0)));
        float3 n = (dot(g, g) > 1e-6) ? normalize(g) : float3(0.0, 1.0, 0.0);
        p += n * (1.2 - d0);
    }

    float open = 0.0;
    [loop]
    for (int i = 0; i < SKYVIS_DIRS; i++)
    {
        float y = (float(i) + 0.5) / float(SKYVIS_DIRS);
        float r = sqrt(saturate(1.0 - y * y));
        float phi = float(i) * 2.39996323;
        float3 dir = float3(cos(phi) * r, y, sin(phi) * r);
        float t = 0.5;
        float vis = -1.0;
        [loop]
        for (int s = 0; s < SKYVIS_STEPS; s++)
        {
            float3 q = p + dir * t;
            if (q.y > exitY || t > SKYVIS_MAX_DIST) { vis = 1.0; break; }
            float d = SampleSdfVol(q);
            if (d < 0.2) { vis = 0.0; break; }
            t += max(d, 0.5);
        }
        // out of steps in a twisting cavity: count it by how far the ray got
        open += (vis < 0.0) ? saturate(t / SKYVIS_MAX_DIST) : vis;
    }
    _SkyVisVolOut[id] = open / float(SKYVIS_DIRS);
}

// =========================================================================
// Irradiance volume build (src/irradiance.rs: the stage list, chunks and the 3 sets)
// =========================================================================
// A volume is built for one time of day from scratch, stage by stage (each stage reads the
// previous one's set and writes the other): 3 gather passes, then two smoothing passes
// (CSSmoothIrradiance). At a world load all at once; for the next time of
// day in the background, a few probe columns per frame, into sets that are not on screen.
// Each 2 m probe gathers a set of 16 directions (64 in the last pass; a Fibonacci
// hemisphere + antipodes, turned per probe): rays leaving the terrain see the time-of-day sky; rays hitting
// it see albedo x (direct sun with its visibility + the previous pass's irradiance there x
// IRR_MULTI_BOUNCE). The radiance is projected onto L1 SH (per colour). With albedo <= 1
// and IRR_MULTI_BOUNCE 0.84 every extra bounce carries <= 0.84 of the previous one, so the
// iteration converges (no runaway; the limit is at most 1 / (1 - 0.84) of the direct
// light, see irradiance_tests.rs).
// Root constants (both kernels): the chunk x0 .. x0 + nx, all Y, z0 .. z0 + nz
// (multiples of 4): _StepSize = z0, _PassPad.x = x0, _PassPad.y = mode bits
// (irradiance.rs MODE_*), _PassPad.z = nz | nx << 8.
static const float3 IRR_DIMS = float3(128.0, 96.0, 128.0);
static const float  IRR_SPACING = 2.0;
static const int    IRR_RAYS_BAKE = 16;  // per probe in the first two passes
// The last pass (the volume as it stays on screen): 64 rays (32 opposite pairs). With 16, a
// probe whose rays happened to slip through one of the Menger's small holes into the sky or
// the sun came out far brighter than its neighbour that hit walls only - 2-4 m light / dark
// blotches on the walls and soffits. 4x the rays: 1/4 of that variance.
static const int    IRR_RAYS_DENSE = 64;
static const float  IRR_MULTI_BOUNCE = 0.84;    // was 0.72: +17% (warmer bounce in hollows)
static const uint   IRR_MODE_READ_PREV = 1;     // bounces read the previous stage (t11..t13)
static const uint   IRR_MODE_DENSE = 2;         // IRR_RAYS_DENSE rays

// Probe of this thread in the chunk (false: past the chunk)
bool IrrChunkProbe(uint3 tid, out uint3 id)
{
    uint nz = (uint)_PassPad.z & 0xFF;
    uint nx = ((uint)_PassPad.z >> 8) & 0xFF;
    id = uint3(tid.x + (uint)_PassPad.x, tid.y, tid.z + (uint)_StepSize);
    return tid.x < nx && tid.z < nz && all(id < (uint3)IRR_DIMS);
}
// sunlit first bounce, a share of the pixels' own sunlit radiance (1 = the same; < 1 keeps
// every bounce energy-conserving). 0.62 -> 0.95: with the new materials the albedo alone
// left the GI where it was (the deeper day sky took as much as the white walls gave) and
// the shade stayed a dull grey / near-black red
static const float  PROBE_SUN_SCALE = 0.95;
static const float  PROBE_MAX_DIST = 64.0;
static const float  IRR_ACTIVE_DIST = 5.0;  // m: probes further from the terrain are not refreshed

float3 ProbeRadiance(float3 p, float3 dir, bool readPrev, float3 sunDir, float3 sunColor)
{
    float exitY = TerrainCeilingY() + CEILING_EXIT_MARGIN;
    float t = 0.3;
    [loop]
    for (int s = 0; s < 40; s++)
    {
        float3 q = p + dir * t;
        if ((dir.y > 0.0 && q.y > exitY) || t > PROBE_MAX_DIST) return EvaluateGISky(dir, sunDir);
        // exact SDF for the first metre, then the conservative baked volume
        bool nearField = t < 1.0;
        float d = nearField ? FractalSDF(q) : SampleSdfVol(q);
        if (d < 0.06 + t * 0.004)
        {
            float hd = FractalSDF(q);
            float3 hn = CalcBounceNormal(q, hd, _VoxelSize * 1.2, -dir);
            // the low-frequency material colour of the pixels: the bounce takes their colour
            float hitSkyVis = (_TerrainType == 2) ? SampleSkyVis(q + hn * SKYVIS_LOOKUP_OFFSET) : 1.0;
            float3 alb = MaterialBaseColour(q, hn, hitSkyVis);
            float ndl = saturate(dot(hn, sunDir));
            float vis = (ndl > 0.0) ? EstimateBounceSunVis(q + hn * (_VoxelSize * 0.35), sunDir) : 0.0;
            float3 e = sunColor * (ndl * vis * PROBE_SUN_SCALE);
            if (readPrev) e += SampleIrradiance(q + hn * IRR_NORMAL_OFFSET, hn) * IRR_MULTI_BOUNCE;
            return alb * e;
        }
        t += nearField ? max(d * 0.82, 0.05) : max(d, 0.1);
    }
    // out of steps in a twisting cavity: the sky, dimmed by how open it is there
    return EvaluateGISky(dir, sunDir) * SampleSkyVis(p + dir * t);
}

// Ray i of the fixed set of `rays` (a Fibonacci hemisphere plus the exact opposite of each
// ray: the directions sum to zero, so a uniform field projects exactly - no bias in the
// directional coefficients; fixed, so a build gives the same volume every time)
float3 IrrRayDir(uint i, uint rays)
{
    uint k = i >> 1;
    float y = 1.0 - (float(k) + 0.5) / float(rays >> 1);
    float r = sqrt(saturate(1.0 - y * y));
    float phi = float(k) * 2.39996323;
    return float3(cos(phi) * r, y, sin(phi) * r) * ((i & 1) != 0 ? -1.0 : 1.0);
}

// World 1: every probe turns the ray set by its own fixed random rotation (a hash of its
// index; a random axis, up to IRR_RAY_TURN). With one set for all probes, each ray direction
// crossed a window or a wall edge at a different point along a wall, the same for every
// probe: the sampling error was one pattern shared by neighbouring probes - polygonal light /
// dark patches that the interpolation turned into soft 2-4 m blotches on the big walls, and
// that no smoothing could average out (the 256-ray build still had them). Turned per probe,
// the error is independent noise from probe to probe, which the smoothing passes remove.
// Up to ~one ray spacing (25 deg) is enough (as close to the per-pixel reference as a fully
// random rotation) and keeps neighbouring probes marching similar directions - a full
// rotation made the world-load bake +45 % (World 1) .. +150 % (World 3). Worlds 2 / 3 keep
// the shared set (no blotch problem there, their bake time unchanged). A rotation keeps the
// pairs opposite: still an exact projection of a uniform field.
static const float IRR_RAY_TURN = 0.44;
float3x3 IrrProbeRotation(uint3 id)
{
    if (_TerrainType != 0) return float3x3(1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0);
    uint h = (id.x * 73856093u) ^ (id.y * 19349663u) ^ (id.z * 83492791u);
    h = h * 747796405u + 2891336453u;
    uint h2 = h * 747796405u + 2891336453u;
    uint h3 = h2 * 747796405u + 2891336453u;
    float u1 = float(h >> 8) / 16777216.0;
    float u2 = float(h2 >> 8) / 16777216.0;
    float u3 = float(h3 >> 8) / 16777216.0;
    float cz = 1.0 - 2.0 * u2, sz = sqrt(saturate(1.0 - cz * cz));
    float3 axis = float3(sz * cos(TWO_PI_VAL * u3), cz, sz * sin(TWO_PI_VAL * u3));
    float halfAngle = 0.5 * IRR_RAY_TURN * u1;
    float4 q = float4(axis * sin(halfAngle), cos(halfAngle));
    float x = q.x, y = q.y, z = q.z, w = q.w;
    return float3x3(
        1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y),
        2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x),
        2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y));
}
// Probe position and its special cases. Deep in the rock: never sampled from outside (zero).
// (Checked in r19 with these probes written bright red: none of 12 World 1 views - halls,
// surface, look-down, morning and noon - picked any up, nor of the probes deeper than 0.5 m;
// the lookups sit 1.6 m off the surface and reach at most 0.4 m behind it.) Open air further
// than IRR_ACTIVE_DIST from any surface: never read by the terrain shading (surface + 1.6 m,
// one 2 m cell) nor by a bounce; computed by the first pass, then just carried over (the
// ball high in the air keeps that light).
float3 IrrProbePos(uint3 id, bool readPrev, out bool deep, out bool carry)
{
    float3 p = (float3(id) + 0.5) * IRR_SPACING;
    p.y += VOL_Y0;
    float d0 = SampleSdfVol(p);
    deep = d0 < -3.5;
    carry = readPrev && d0 > IRR_ACTIVE_DIST;
    if (!deep && !carry && d0 < 0.5)
    {
        // a probe in or at the rock gathers from just outside it, so surfaces next to it
        // do not interpolate towards black
        float3 g = float3(
            SampleSdfVol(p + float3(1.0, 0.0, 0.0)) - SampleSdfVol(p - float3(1.0, 0.0, 0.0)),
            SampleSdfVol(p + float3(0.0, 1.0, 0.0)) - SampleSdfVol(p - float3(0.0, 1.0, 0.0)),
            SampleSdfVol(p + float3(0.0, 0.0, 1.0)) - SampleSdfVol(p - float3(0.0, 0.0, 1.0)));
        float3 n = (dot(g, g) > 1e-6) ? normalize(g) : float3(0.0, 1.0, 0.0);
        p += n * (0.5 - d0);
    }
    return p;
}

void IrrWriteProbe(uint3 id, bool deep, bool carry, float4 shR, float4 shG, float4 shB)
{
    if (carry)
    {
        shR = _IrrR.Load(int4(id, 0));
        shG = _IrrG.Load(int4(id, 0));
        shB = _IrrB.Load(int4(id, 0));
    }
    bool bad = deep || any(isnan(shR)) || any(isnan(shG)) || any(isnan(shB)) || any(isinf(shR)) || any(isinf(shG)) || any(isinf(shB));
    _IrrOutR[id] = bad ? float4(0.0, 0.0, 0.0, 0.0) : shR;
    _IrrOutG[id] = bad ? float4(0.0, 0.0, 0.0, 0.0) : shG;
    _IrrOutB[id] = bad ? float4(0.0, 0.0, 0.0, 0.0) : shB;
}
// Background build chunks: one thread per ray, one group of 64 threads per probe (64 rays)
// or per 4 probes along X (16 rays); the group sums the rays into the probe's SH. (A thread
// per probe marched all its rays one after the other: a chunk of ~1500 probes kept only a
// few dozen groups in flight and took ~3.5 ms instead of ~0.4.) Groups: (nx / probes per
// group, 96, nz) over the chunk.
groupshared float3 gs_IrrL[64];

[numthreads(64, 1, 1)]
void CSUpdateIrradiance(uint3 gid : SV_GroupID, uint gi : SV_GroupIndex)
{
    uint mode = (uint)_PassPad.y;
    bool readPrev = (mode & IRR_MODE_READ_PREV) != 0;
    uint rays = ((mode & IRR_MODE_DENSE) != 0) ? (uint)IRR_RAYS_DENSE : (uint)IRR_RAYS_BAKE;
    uint ray = gi % rays;
    uint3 id = uint3((uint)_PassPad.x + gid.x * (64 / rays) + gi / rays, gid.y, (uint)_StepSize + gid.z);
    bool deep, carry;
    float3 p = IrrProbePos(id, readPrev, deep, carry);
    float3x3 rotation = IrrProbeRotation(id);
    float3 L = float3(0.0, 0.0, 0.0);
    if (!deep && !carry)
    {
        float3 sunDir = normalize(_SunDir.xyz);
        L = ProbeRadiance(p, mul(rotation, IrrRayDir(ray, rays)), readPrev, sunDir, EvaluateSunColor(sunDir));
    }
    gs_IrrL[gi] = L;
    GroupMemoryBarrierWithGroupSync();
    if (ray != 0) return;
    // (the same sums in the same order as CSBakeIrradiance: the same volume either way)
    float4 shR = float4(0.0, 0.0, 0.0, 0.0);
    float4 shG = float4(0.0, 0.0, 0.0, 0.0);
    float4 shB = float4(0.0, 0.0, 0.0, 0.0);
    [loop]
    for (uint i = 0; i < rays; i++)
    {
        float3 Li = gs_IrrL[gi + i];
        float4 basis = float4(SH_Y0, SH_Y1 * mul(rotation, IrrRayDir(i, rays)));
        shR += basis * Li.r;
        shG += basis * Li.g;
        shB += basis * Li.b;
    }
    float w = 4.0 * PI_VAL / float(rays);
    IrrWriteProbe(id, deep, carry, shR * w, shG * w, shB * w);
}

// World-load bake: the whole volume per stage, one thread per probe (4 x 4 x 4 groups, all
// in flight at once: here the per-thread ray loop is the faster layout - neighbouring probes
// in a wave march similar paths; World 1 bake 601 ms against 633 for the per-ray kernel)
[numthreads(4, 4, 4)]
void CSBakeIrradiance(uint3 tid : SV_DispatchThreadID)
{
    uint3 id;
    if (!IrrChunkProbe(tid, id)) return;
    uint mode = (uint)_PassPad.y;
    bool readPrev = (mode & IRR_MODE_READ_PREV) != 0;
    uint rays = ((mode & IRR_MODE_DENSE) != 0) ? (uint)IRR_RAYS_DENSE : (uint)IRR_RAYS_BAKE;
    bool deep, carry;
    float3 p = IrrProbePos(id, readPrev, deep, carry);
    float3x3 rotation = IrrProbeRotation(id);
    float4 shR = float4(0.0, 0.0, 0.0, 0.0);
    float4 shG = float4(0.0, 0.0, 0.0, 0.0);
    float4 shB = float4(0.0, 0.0, 0.0, 0.0);
    if (!deep && !carry)
    {
        float3 sunDir = normalize(_SunDir.xyz);
        float3 sunColor = EvaluateSunColor(sunDir);
        [loop]
        for (uint i = 0; i < rays; i++)
        {
            float3 dir = mul(rotation, IrrRayDir(i, rays));
            float3 Li = ProbeRadiance(p, dir, readPrev, sunDir, sunColor);
            float4 basis = float4(SH_Y0, SH_Y1 * dir);
            shR += basis * Li.r;
            shG += basis * Li.g;
            shB += basis * Li.b;
        }
    }
    float w = 4.0 * PI_VAL / float(rays);
    IrrWriteProbe(id, deep, carry, shR * w, shG * w, shB * w);
}
// =========================================================================
// HDR bloom (Dual Kawase) on the linear Resolved image, then tone mapping
// =========================================================================
static const float BLOOM_THRESHOLD = 1.2;  // exposed luminance where the glow starts
static const float BLOOM_KNEE = 0.6;
// Energy-conserving (PSF-like) mix: the above-threshold light is spread over its blurred
// neighbourhood instead of added on top - color = lerp(hdr, hdr - bright + blurred bright,
// mix). The glow away from a source keeps the earlier additive strength (0.06 x the 4-level
// sum = 0.24 of the normalised chain); a lit area brighter than the threshold no longer grows by a
// quarter of its excess (sunlit white walls, the sky glow: no blooming expansion).
static const float BLOOM_MIX = 0.24;

float4 BloomTap4(float2 uv)
{
    return _BloomSrc.SampleLevel(s_LinearClamp, uv, 0.0);
}
float3 BloomTap(float2 uv)
{
    return BloomTap4(uv).rgb;
}

// Soft-knee threshold on the exposed luminance. a: the resolved alpha (1 + the optical veil's
// far weight: 2 on the sky, toward 2 on the far terrain; 1 with the look off)
float3 BloomPrefilter(float3 c, float a)
{
    float br = LuminanceRGB(c * ExposureNow());
    float soft = clamp(br - BLOOM_THRESHOLD + BLOOM_KNEE, 0.0, 2.0 * BLOOM_KNEE);
    soft = soft * soft / (4.0 * BLOOM_KNEE + 1e-4);
    float share = max(soft, br - BLOOM_THRESHOLD) / max(br, 1e-4);
    // exp/dreamy-post highlight glow (src/look.rs; 0 = none): a share of the near sunlit faces
    // that sit well under the threshold - the white walls at noon, the lit rock - so they bloom
    // softly while the mid tones and the shade stay out of it (a ramp on the exposed luminance
    // set per world and time of day). Not on the sky: the sun's own bloom stays as it was.
    float t = saturate((br - _LookGlow.y) * _LookGlow.z);
    float glow = (DebugViewActive() ? 0.0 : _LookGlow.x) * (t * t * (3.0 - 2.0 * t)) * saturate(2.0 - a);
    return c * max(share, glow);
}

// Karis weight: tiny very bright spots do not dominate the average (no flicker)
float KarisWeight(float3 c)
{
    return 1.0 / (1.0 + LuminanceRGB(c * ExposureNow()));
}

[numthreads(8, 8, 1)]
void CSBloomDown(uint3 id : SV_DispatchThreadID)
{
    uint w, h, sw, sh;
    _BloomOut.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    _BloomSrc.GetDimensions(sw, sh);
    float2 uv = (float2(id.xy) + 0.5) / float2(w, h);
    float2 ts = 1.0 / float2(sw, sh);
    float4 c4 = BloomTap4(uv);
    float4 a4 = BloomTap4(uv + float2(-ts.x, -ts.y));
    float4 b4 = BloomTap4(uv + float2(ts.x, -ts.y));
    float4 d4 = BloomTap4(uv + float2(-ts.x, ts.y));
    float4 e4 = BloomTap4(uv + float2(ts.x, ts.y));
    float3 result;
    if (_StepSize == 1)
    {
        // first level: threshold (the resolved alpha: the highlight glow's far weight), Karis-weighted average
        float3 c = BloomPrefilter(c4.rgb, c4.a);
        float3 a = BloomPrefilter(a4.rgb, a4.a);
        float3 b = BloomPrefilter(b4.rgb, b4.a);
        float3 d = BloomPrefilter(d4.rgb, d4.a);
        float3 e = BloomPrefilter(e4.rgb, e4.a);
        float wc = 4.0 * KarisWeight(c), wa = KarisWeight(a), wb = KarisWeight(b), wd = KarisWeight(d), we = KarisWeight(e);
        result = (c * wc + a * wa + b * wb + d * wd + e * we) / (wc + wa + wb + wd + we);
    }
    else
    {
        result = (c4.rgb * 4.0 + a4.rgb + b4.rgb + d4.rgb + e4.rgb) * 0.125;
    }
    _BloomOut[id.xy] = float4(result, 1.0);
}

[numthreads(8, 8, 1)]
void CSBloomUp(uint3 id : SV_DispatchThreadID)
{
    uint w, h, sw, sh;
    _BloomOut.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    _BloomSrc.GetDimensions(sw, sh);
    float2 uv = (float2(id.xy) + 0.5) / float2(w, h);
    float2 ts = 1.0 / float2(sw, sh);
    // tent upsample of the coarser level, plus this level's down-sampled image
    float3 s = (BloomTap(uv + float2(-2.0 * ts.x, 0.0)) + BloomTap(uv + float2(2.0 * ts.x, 0.0))
              + BloomTap(uv + float2(0.0, -2.0 * ts.y)) + BloomTap(uv + float2(0.0, 2.0 * ts.y))) * (1.0 / 12.0)
             + (BloomTap(uv + float2(-ts.x, -ts.y)) + BloomTap(uv + float2(ts.x, -ts.y))
              + BloomTap(uv + float2(-ts.x, ts.y)) + BloomTap(uv + float2(ts.x, ts.y))) * (2.0 / 12.0);
    _BloomOut[id.xy] = float4(s + _BloomAdd.Load(int3(id.xy, 0)).rgb, 1.0);
}

// Cubic B-spline filtered sample from 4 bilinear taps: a smooth (C2) magnification of a low-
// resolution bloom band, without the bilinear diamonds
float3 SampleBSpline(Texture2D<float4> tex, float2 uv)
{
    uint tw, th;
    tex.GetDimensions(tw, th);
    float2 size = float2(tw, th);
    float2 p = uv * size - 0.5;
    float2 i = floor(p);
    float2 f = p - i;
    float2 f2 = f * f;
    float2 f3 = f2 * f;
    float2 w0 = (1.0 - 3.0 * f + 3.0 * f2 - f3) / 6.0;
    float2 w1 = (4.0 - 6.0 * f2 + 3.0 * f3) / 6.0;
    float2 w3 = f3 / 6.0;
    float2 s0 = w0 + w1;
    float2 s1 = 1.0 - s0;
    float2 uv0 = (i - 0.5 + w1 / s0) / size;
    float2 uv1 = (i + 1.5 + w3 / max(s1, 1e-6)) / size;
    return s0.y * (s0.x * tex.SampleLevel(s_LinearClamp, uv0, 0.0).rgb + s1.x * tex.SampleLevel(s_LinearClamp, float2(uv1.x, uv0.y), 0.0).rgb)
         + s1.y * (s0.x * tex.SampleLevel(s_LinearClamp, float2(uv0.x, uv1.y), 0.0).rgb + s1.x * tex.SampleLevel(s_LinearClamp, uv1, 0.0).rgb);
}

// Optical veil (exp/dreamy-post, src/look.rs): more bands of the same energy-conserving mix as
// the glow above, color += w * (band - bright). The bands hold only the above-threshold light,
// so it is spread around, never added or taken from the rest: no dark halo behind a dark pillar,
// no lifted black in a cave - only light near a bright source moves. The weights add up to
// well under 1 (src/look.rs checks it), so nothing goes negative.
//  - narrow (1/2 + 1/4, one bilinear tap each): soft focus (Pro-Mist / spherical aberration)
//    around the sunlit white walls, the moon, a bright cave mouth; tinted for the halation (warm
//    late in the day)
//  - wide (1/8 + 1/16, B-spline magnified), by hit distance: the bloomy fog the far arches
//    dissolve into. From a start distance on (the ball stays crisp); the sky counts as far. The
//    distance weight comes in the resolved alpha (VeilFarAlpha)
float3 OpticalVeil(float3 color, float3 bright, float2 uv, float alpha)
{
    [branch]
    if (_LookBloom.x > 0.0)
    {
        float3 narrow = 0.5 * (_BloomNarrow1.SampleLevel(s_LinearClamp, uv, 0.0).rgb + _BloomNarrow2.SampleLevel(s_LinearClamp, uv, 0.0).rgb);
        color += _LookBloom.x * (narrow * (1.0 + _LookHalo.rgb) - bright);
    }
    [branch]
    if (_LookBloom.y > 0.0)
    {
        color += (_LookBloom.y * saturate(alpha - 1.0)) * (0.5 * SampleBSpline(_BloomWide, uv) - bright);
    }
    return color;
}

// =========================================================================
// Light shafts (exp/cave-lightshafts, src/shaft.rs): soft 2D curtains of light from the sky
// seen through a cave mouth or a skylight - a screen-space post effect at 1/4 of the internal
// resolution per axis, in passes of its own between the bloom and the tone map (the raymarch
// and the resolve are untouched). src/shaft.rs records them only while its gate is open (the
// World 3 caves, World 1 underground; never in the open air, never at blue hour), so the open-
// air frame runs none of it.
//  - CSShaftMask: the sky texels only (hit distance <= 0: no white wall, ball or Shard lights
//    it), their exposed luminance capped at a bright sky (the sun disk, a Shard beam over the
//    sky: no brighter than the sky around), weighted toward the sun and above the horizon,
//    box-averaged over 4 x 4 (4 Gathers of the hit distance; the colour only where a block
//    has sky), faded out toward the screen border (an opening leaving the frame fades its
//    streak out instead of cutting it off)
//  - CSShaftBlur x 3: 4 bilinear taps each at strides of 1, 4 and 16 x L / 64 - nested, 64
//    evenly spaced positions with no gaps while L / 64 stays within one texel (no dither, no
//    stair bands) - exponentially weighted along the vector to the sun's homogeneous screen
//    point, V = sun.xy - p * sun.w: toward the sun where it is on screen, its projected
//    direction at 90 deg, away from the antisolar point behind; one formula all the way round
//    (continuous, no division but the length clamp)
//  - CSToneMap: added in linear light after the exposure, before PBR Neutral (the exposure
//    meter never sees it), times the air between the camera and the pixel (the ball and the
//    walls framing the view get none: the dark frame stays dark)
// =========================================================================
static const float SHAFT_SKY_CAP = 3.0;    // exposed luminance of a sky texel at most
static const float SHAFT_SUN_BASE = 0.35;  // weight of the sky away from the sun (1 toward it)
static const float SHAFT_SUN_FOCUS = 5.0;  // fall-off away from the sun: exp(k * (cos - 1))
static const float SHAFT_EDGE = 0.10;      // border fade (share of the screen)
static const float SHAFT_SPAN = 0.6;       // streak length: this share of V (NDC units)
static const float SHAFT_MAX_LEN = 0.30;   // longest streak: share of the texture height (1080p: ~61 texels)
static const float SHAFT_DECAY = 1.5;      // exponential fall-off over the full streak
static const float SHAFT_AIR_FROM = 3.0;   // m: nearer surfaces get no shaft
static const float SHAFT_AIR_FULL = 18.0;  // m: the full shaft from here on
static const float SHAFT_ON_SKY = 0.3;     // share on the sky itself (the opening: the bloom already lights it)
static const float SHAFT_SOFT_MAX = 0.5;   // soft ceiling of the added exposed luminance: x / (1 + x / max)

[numthreads(8, 8, 1)]
void CSShaftMask(uint3 id : SV_DispatchThreadID)
{
    uint w, h, sw, sh;
    _ShaftOut.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    _ShaftHdrIn.GetDimensions(sw, sh);
    float2 ts = 1.0 / float2(sw, sh);
    float2 base = float2(id.xy * 4);
    float expo = ExposureNow();
    float sum = 0.0;
    [unroll]
    for (uint k = 0; k < 4; k++)
    {
        // a 2 x 2 block, gathered at its shared corner (the clamp sampler repeats the last
        // row / column where the 1/4 texture overhangs the image)
        float2 uv = (base + 2.0 * float2(k & 1, k >> 1) + 1.0) * ts;
        float4 sky = float4(_ShaftAlbedoIn.GatherAlpha(s_LinearClamp, uv) <= 0.0);
        [branch]
        if (any(sky > 0.0))
        {
            float4 lum = 0.2126 * _ShaftHdrIn.GatherRed(s_LinearClamp, uv)
                       + 0.7152 * _ShaftHdrIn.GatherGreen(s_LinearClamp, uv)
                       + 0.0722 * _ShaftHdrIn.GatherBlue(s_LinearClamp, uv);
            sum += dot(sky, min(max(lum, 0.0) * expo, SHAFT_SKY_CAP));
        }
    }
    float2 uvc = (base + 2.0) * ts;
    float3 ro, rd;
    GetPrimaryRayM(uint2(base + 2.0), _InvViewProj, ro, rd);
    float sunW = SHAFT_SUN_BASE + (1.0 - SHAFT_SUN_BASE) * exp(SHAFT_SUN_FOCUS * (dot(rd, _SunDir.xyz) - 1.0));
    float2 e = saturate(min(uvc, 1.0 - uvc) / SHAFT_EDGE);
    e = e * e * (3.0 - 2.0 * e);
    _ShaftOut[id.xy] = sum * (1.0 / 16.0) * sunW * smoothstep(-0.05, 0.20, rd.y) * e.x * e.y;
}

// The whole streak at uv, in shaft texels (size: the texture's): SHAFT_SPAN of the vector to
// the sun's homogeneous screen point, at most SHAFT_MAX_LEN of the height (src/shaft.rs keeps
// a CPU copy for its tests)
float2 ShaftStreak(float2 uv, float2 size)
{
    float2 ndc = float2(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    float2 v = _ShaftSun.xy - ndc * _ShaftSun.w;
    float2 px = float2(v.x, -v.y) * (0.5 * SHAFT_SPAN) * size;
    return px * min(1.0, SHAFT_MAX_LEN * size.y / max(length(px), 1e-4));
}

// _StepSize 0, 1, 2: strides of 1, 4, 16 x L / 64
[numthreads(8, 8, 1)]
void CSShaftBlur(uint3 id : SV_DispatchThreadID)
{
    uint w, h;
    _ShaftOut.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    float2 size = float2(w, h);
    float2 uv = (float2(id.xy) + 0.5) / size;
    float stride = float(1u << (2u * (uint)_StepSize)) * (1.0 / 64.0);
    float2 duv = ShaftStreak(uv, size) * stride / size;
    float fall = exp(-SHAFT_DECAY * stride);
    float sum = 0.0, wsum = 0.0, wk = 1.0;
    [unroll]
    for (int k = 0; k < 4; k++)
    {
        sum += wk * _ShaftSrc.SampleLevel(s_LinearClamp, uv + duv * float(k), 0.0);
        wsum += wk;
        wk *= fall;
    }
    _ShaftOut[id.xy] = sum / wsum;
}

// The shafts: an exposed luminance (the mask's units) times the air in front of the pixel, under
// a soft ceiling (the sun right behind an opening glows without washing the rock out), added in
// linear light (/ the exposure: after ToDisplay's exposure it is that luminance again)
float3 AddShafts(float3 color, uint2 px, float2 uv)
{
    [branch]
    if (_ShaftTint.w > 0.0)
    {
        float t = _ShaftDepthIn.Load(int3(px, 0)).a;
        float air = (t <= 0.0) ? SHAFT_ON_SKY : smoothstep(SHAFT_AIR_FROM, SHAFT_AIR_FULL, t);
        float x = _ShaftTint.w * air * _ShaftIn.SampleLevel(s_LinearClamp, uv, 0.0);
        color += _ShaftTint.rgb * (x / ((1.0 + x * (1.0 / SHAFT_SOFT_MAX)) * ExposureNow()));
    }
    return color;
}

// Linear HDR + bloom -> exposure, Khronos PBR Neutral, sRGB (the display-referred input of
// FXAA / CAS, which detect edges on perceptual values)
[numthreads(8, 8, 1)]
void CSToneMap(uint3 id : SV_DispatchThreadID)
{
    uint w, h;
    _BloomOut.GetDimensions(w, h);
    if (id.x >= w || id.y >= h) return;
    float4 hdr = _BloomSrc.Load(int3(id.xy, 0));
    float2 uv = (float2(id.xy) + 0.5) / float2(w, h);
    float3 bloom = _BloomAdd.SampleLevel(s_LinearClamp, uv, 0.0).rgb;
    float3 bright = BloomPrefilter(hdr.rgb, hdr.a);
    float3 color = hdr.rgb + BLOOM_MIX * (bloom * 0.25 - bright);
    if (!DebugViewActive()) color = AddShafts(OpticalVeil(color, bright, uv, hdr.a), id.xy, uv);
    _BloomOut[id.xy] = float4(ToDisplay(color), min(hdr.a, 1.0)); // a: 1 = rendered (CSCAS), 0 = none
}

// Auto exposure: one group of 256 threads takes 64 x 64 samples of the linear HDR image (16
// each, the grid shifted every frame along an R2 sequence) into a log2-luminance histogram
// (256 bins, 1/16 EV), centre and lower half weighted a little more (the ball, the way
// ahead: the sky's share of the frame moves the result less). Thread 0 averages the log2
// luminance between the AE_LOW_CUT and 1 - AE_HIGH_CUT quantiles, turns it into the target
// correction and adapts the state (instantly on a reset: start, world switch, respawn, warp).
groupshared uint gs_AEHist[256];

[numthreads(16, 16, 1)]
void CSAutoExposure(uint gi : SV_GroupIndex)
{
    gs_AEHist[gi] = 0;
    GroupMemoryBarrierWithGroupSync();
    float2 jitter = frac(float2(0.7548777, 0.5698403) * float(_FrameIndex & 4095) + 0.5);
    [unroll]
    for (uint k = 0; k < 16; k++)
    {
        uint s = gi * 16 + k;
        float2 uv = (float2(s & 63, s >> 6) + jitter) / 64.0;
        int3 px = int3(uv * _ScreenSize.xy, 0);
        float lum = LuminanceRGB(max(_AEHdrIn.Load(px).rgb, 0.0));
        uint bin = (uint)clamp((log2(max(lum, 1e-9)) - AE_MIN_LOG2) * AE_BINS_PER_EV, 0.0, 255.0);
        float2 d = (uv - float2(0.5, 0.58)) * float2(1.0, 1.3);
        float w = 4.0 + 8.0 * exp(-dot(d, d) / 0.07);               // 4 (edges) .. 12 (centre)
        if (_AEAlbedoIn.Load(px).a <= 0.0) w *= AE_SKY_WEIGHT;      // sky: how much of it is in view moves it less
        uint weight = (uint)round(w);
        InterlockedAdd(gs_AEHist[bin], weight);
    }
    GroupMemoryBarrierWithGroupSync();
    if (gi != 0) return;

    float total = 0.0;
    for (uint b = 0; b < 256; b++) total += float(gs_AEHist[b]);
    float lo = total * AE_LOW_CUT, hi = total * (1.0 - AE_HIGH_CUT);
    float cum = 0.0, acc = 0.0, accW = 0.0;
    for (uint b2 = 0; b2 < 256; b2++)
    {
        float c = float(gs_AEHist[b2]);
        float inside = max(min(cum + c, hi) - max(cum, lo), 0.0);
        acc += inside * (AE_MIN_LOG2 + (float(b2) + 0.5) / AE_BINS_PER_EV);
        accW += inside;
        cum += c;
    }
    float sceneLog2 = (accW > 0.0) ? acc / accW : AE_MIN_LOG2;
    float target = AutoExposureTarget(sceneLog2 + log2(max(_PostParams.x, 1e-6)), _ExposureParams.z);
    float4 prev = _AEPrevIn.Load(int3(0, 0, 0));
    bool reset = _ExposureParams.y > 0.5;
    float dt = _ExposureParams.x;
    float adapted = reset ? target : AutoExposureAdapt(prev.x, target, dt);
    float sceneSmooth = reset ? sceneLog2 : prev.z + (sceneLog2 - prev.z) * (1.0 - exp(-AE_SCENE_SPEED * dt));
    _AEOut[uint2(0, 0)] = float4(adapted, target, sceneSmooth, sceneLog2);
}

// 3x3x3 smoothing of the irradiance volume (the last build stages): removes probe-to-probe
// blotches. A probe in open air only mixes with neighbours that are in the air too (not
// inside the rock, sdf < -1) and on its side of the rock (the straight line between them
// stays in the air), so the light of one hall no longer leaks through a thin Menger wall
// into the next. Probes in / at the rock (they gather from just outside it) keep the plain
// kernel; probes deep in the rock are left out (never sampled).
// Two passes (the last two build stages): the per-probe ray rotation leaves independent
// noise from probe to probe, which they average out. Reads the previous stage (t11..t13),
// writes the chunk of the other set.
static const float IRR_SMOOTH_ROCK = -1.0;  // neighbour deeper in the rock than this: skipped
static const float IRR_SMOOTH_WALL = -0.05; // the line to it dips below this: across a wall
[numthreads(4, 4, 4)]
void CSSmoothIrradiance(uint3 tid : SV_DispatchThreadID)
{
    uint3 id;
    if (!IrrChunkProbe(tid, id)) return;
    float4 cR = _IrrR.Load(int4(id, 0));
    float4 cG = _IrrG.Load(int4(id, 0));
    float4 cB = _IrrB.Load(int4(id, 0));
    float3 p = (float3(id) + 0.5) * IRR_SPACING;
    p.y += VOL_Y0;
    float dCenter = SampleSdfVol(p);
    if (dCenter < -2.0)
    {
        _IrrOutR[id] = cR;
        _IrrOutG[id] = cG;
        _IrrOutB[id] = cB;
        return;
    }    bool inAir = dCenter > 0.0;
    float4 aR = float4(0.0, 0.0, 0.0, 0.0), aG = aR, aB = aR;
    float wsum = 0.0;
    for (int dz = -1; dz <= 1; dz++)
    {
        for (int dy = -1; dy <= 1; dy++)
        {
            for (int dx = -1; dx <= 1; dx++)
            {
                int3 q = int3(id) + int3(dx, dy, dz);
                if (q.y < 0 || q.y >= (int)IRR_DIMS.y) continue;
                q.x = (q.x + (int)IRR_DIMS.x) % (int)IRR_DIMS.x; // X / Z repeat every 256 m
                q.z = (q.z + (int)IRR_DIMS.z) % (int)IRR_DIMS.z;
                float3 qp = (float3(q) + 0.5) * IRR_SPACING;
                qp.y += VOL_Y0;
                float dq = SampleSdfVol(qp);
                if (dq < -2.0) continue;
                if (inAir && (dx | dy | dz) != 0)
                {
                    if (dq < IRR_SMOOTH_ROCK) continue;
                    // (the X / Z wrap: the line is taken in the unwrapped neighbourhood)
                    float3 qn = p + float3(dx, dy, dz) * IRR_SPACING;
                    float wallMin = min(SampleSdfVol(lerp(p, qn, 0.33)), SampleSdfVol(lerp(p, qn, 0.67)));
                    if (wallMin < IRR_SMOOTH_WALL) continue;
                }
                float w = float((2 - abs(dx)) * (2 - abs(dy)) * (2 - abs(dz))); // 8 / 4 / 2 / 1
                aR += _IrrR.Load(int4(q, 0)) * w;
                aG += _IrrG.Load(int4(q, 0)) * w;
                aB += _IrrB.Load(int4(q, 0)) * w;
                wsum += w;
            }
        }
    }

    _IrrOutR[id] = aR / wsum;
    _IrrOutG[id] = aG / wsum;
    _IrrOutB[id] = aB / wsum;
}
