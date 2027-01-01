// Horizon's bridge to NVIDIA RTXGI SHaRC. Build all permutations from the
// same file. The engine owns traversal, the light transport and the inputs.
// The external SDK owns spatial hashing, cache updates, resolve and lookup.
#define HASH_GRID_ENABLE_64_BIT_ATOMICS 1
#include <SharcCommon.h>

#if SHARC_VERSION_MAJOR != 1 || SHARC_VERSION_MINOR != 8
#error This integration targets SHaRC 1.8
#endif
#ifdef __spirv__
#define SLOT(i) [[vk::binding(i, 0)]]
#else
#define SLOT(i)
#endif

// Prefixes of GpuView and GpuSkyLight. Positions in GpuView, the depth
// reconstruction and the light table are relative to the current camera.
SLOT(0) cbuffer View : register(b0) {
    float4x4 viewProjection;
    float4x4 inverseViewProjection;
    float4x4 previousViewProjection;
    float3 camera; float nearPlane;
    float3 previousCamera; float lod;
    float4 planes[5];
    float4 viewport;
};
SLOT(1) cbuffer Sky : register(b1) {
    float3 sunlight; uint skyMode;
    float4 ground;
    float4 outer;
    float4 skyCoefficients[9];
};
SLOT(2) cbuffer Options : register(b2) {
    float3 toSun; float reach;
    uint phase; uint capacity; uint lightCount; float scale;
    float3 room; uint maxHistory;
};
SLOT(3) RaytracingAccelerationStructure world : register(t0);
SLOT(4) Texture2D<float> depths : register(t1);
SLOT(5) Texture2D<uint> normalMap : register(t2);
SLOT(6) Texture2D<float4> skyMap : register(t3);
SLOT(7) ByteAddressBuffer hits : register(t4);
SLOT(8) ByteAddressBuffer instances : register(t5);
SLOT(9) ByteAddressBuffer slots : register(t6);
SLOT(10) ByteAddressBuffer materials : register(t7);
SLOT(11) ByteAddressBuffer lamps : register(t8);
SLOT(12) RWStructuredBuffer<uint64_t> hashes : register(u0);
SLOT(13) RWStructuredBuffer<SharcAccumulationData> accumulation : register(u1);
SLOT(14) RWStructuredBuffer<SharcPackedData> resolved : register(u2);
SLOT(15)
#ifdef __spirv__
[[vk::image_format("rgba16f")]]
#endif
RWTexture2D<float4> samples : register(u3);

SharcParameters cacheParameters() {
    SharcParameters p;
    p.hashGridParameters.cameraPosition = camera;
    p.hashGridParameters.sceneScale = scale;
    p.hashGridParameters.logarithmBase = SHARC_GRID_LOGARITHM_BASE;
    p.hashGridParameters.levelBias = SHARC_GRID_LEVEL_BIAS;
    p.hashGridData.capacity = capacity;
    p.hashGridData.hashEntriesBuffer = hashes;
    p.accumulationBuffer = accumulation;
    p.resolvedBuffer = resolved;
    // Horizon stores physical light in lux. Bound the fixed-point sum even
    // in direct daylight, and keep a fractional bit for dim interiors.
    p.radianceScale = 4.0;
    return p;
}

#if SHARC_RESOLVE
[numthreads(128,1,1)]
void main(uint3 id : SV_DispatchThreadID) {
    if (id.x >= capacity) return;
    SharcResolveParameters options;
    options.cameraPositionPrev = previousCamera;
    options.accumulationFrameNum = maxHistory;
    options.responsiveFrameNum = 1;
    options.staleFrameNumMax = 32;
    options.frameIndex = phase;
    SharcResolveEntry(id.x, cacheParameters(), options);
}
#else

static const float pi = 3.14159265f;

uint mixBits(uint seed) {
    seed ^= seed >> 16;
    seed *= 0x7feb352du;
    seed ^= seed >> 15;
    seed *= 0x846ca68bu;
    return seed ^ (seed >> 16);
}
float rand1(inout uint seed) {
    seed = mixBits(seed + 0x9e3779b9u);
    return float(seed >> 8) * (1.0 / 16777216.0);
}

float2 sides(float2 v) {
    return float2(v.x >= 0 ? 1 : -1, v.y >= 0 ? 1 : -1);
}
float3 decode(uint packed) {
    float2 xy = max(-1.0, float2(int(packed << 16) >> 16, int(packed) >> 16) / 32767.0);
    float3 n = float3(xy, 1 - abs(xy.x) - abs(xy.y));
    n.xy -= sides(n.xy) * saturate(-n.z);
    return normalize(n);
}
float3 bounce(float3 n, inout uint seed) {
    float angle = (2 * pi) * rand1(seed);
    float u = rand1(seed);
    float3 a = normalize(cross(n, abs(n.y) > 0.95 ? float3(1,0,0) : float3(0,1,0)));
    return sqrt(u) * (cos(angle) * a + sin(angle) * cross(n, a)) + sqrt(1 - u) * n;
}
float3 sky(float3 dir) {
    float2 oct = dir.xz / dot(abs(dir), 1.0.xxx);
    if (dir.y < 0) oct = (1 - abs(oct.yx)) * sides(oct);
    uint2 size;
    skyMap.GetDimensions(size.x, size.y);
    uint2 at = min(uint2(saturate(oct * 0.5 + 0.5) * size), size - 1);
    return skyMap.Load(int3(at, 0)).rgb + room;
}

struct Surface {
    float3 p;
    float3 n;
    float3 diffuse;
    float3 emission;
    float t;
};

float2 uv16(uint word) {
    return float2(f16tof32(word), f16tof32(word >> 16));
}

bool trace(RayDesc ray, out Surface s) {
    s = (Surface)0;
    RayQuery<RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES> q;
    q.TraceRayInline(world, RAY_FLAG_NONE, 1, ray);
    q.Proceed();
    if (q.CommittedStatus() != COMMITTED_TRIANGLE_HIT) return false;
    // Each BLAS contains a single indexed mesh. Its primitive order is
    // shared by every instance. The leading table maps TLAS instance
    // index to a primitive base, then come the (oct normal, slot) pairs.
    uint i = q.CommittedInstanceID();
    uint index = hits.Load(4 * q.CommittedInstanceIndex()) + q.CommittedPrimitiveIndex();
    uint2 primitive = hits.Load2(8 * index);
    uint slot = instances.Load(128 * i + 100) + (primitive.y & 255u);
    uint material = slots.Load(4 * slot) * 32;
    s.t = q.CommittedRayT();
    s.p = ray.Origin + s.t * ray.Direction;
    s.n = normalize(mul(decode(primitive.x), (float3x3)q.CommittedWorldToObject3x4()));
    if (dot(s.n, ray.Direction) > 0) s.n = -s.n;
    s.diffuse = saturate(asfloat(materials.Load3(material)));
    uint4 glow = materials.Load4(material + 16);
    s.emission = max(0.0, asfloat(glow.xyz));
    uint offset = primitive.y >> 8;
    if (glow.w != 0 && offset != 0) {
        uint3 packed = hits.Load3(8 * index + 4 * offset);
        float2 bary = q.CommittedTriangleBarycentrics();
        float2 uv = uv16(packed.x) * (1 - bary.x - bary.y) + uv16(packed.y) * bary.x + uv16(packed.z) * bary.y;
        uint2 texel = min(uint2(frac(uv * uv16(materials.Load(material + 12))) * 16), 15u);
        uint tex = materials.Load(glow.w + 4 * (texel.x + 16 * texel.y));
        s.emission *= float3(tex & 255u, (tex >> 8) & 255u, (tex >> 16) & 255u) / 255.0;
    }
    return true;
}

bool openTo(float3 start, float3 dir, float distance) {
    if (distance <= 0.002) return true;
    RayDesc ray = { start, 0.001, dir, distance - 0.001 };
    RayQuery<RAY_FLAG_FORCE_OPAQUE | RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES | RAY_FLAG_ACCEPT_FIRST_HIT_AND_END_SEARCH> q;
    q.TraceRayInline(world, RAY_FLAG_NONE, 1, ray);
    q.Proceed();
    return q.CommittedStatus() == COMMITTED_NOTHING;
}

float3 direct(Surface s, inout uint seed) {
    float3 origin = s.p + 0.001 * s.n;
    float facing = saturate(dot(s.n, toSun));
    float3 e = 0;
    if (facing > 0 && any(sunlight > 0) && openTo(origin, toSun, reach)) e = sunlight * facing;
    // Stratified importance resampling. Form an irradiance estimate from
    // several cheap candidates, then spend a single visibility ray on one
    // selected in proportion to its contribution. With few lamps test all.
    if (lightCount != 0) {
        const uint count = min(lightCount, 12u);
        float spacing = float(lightCount) / count;
        float start = rand1(seed);
        float sum = 0;
        float3 chosen = 0;
        float3 toward = 0;
        float lengthToLight = 0;
        [loop] for (uint j = 0; j < count; ++j) {
            uint base = 64 * min(uint((j + start) * spacing), lightCount - 1);
            float4 pos = asfloat(lamps.Load4(base));
            float3 delta = pos.xyz + (camera - s.p);
            float d2 = max(dot(delta, delta), 1.0e-8);
            if (d2 >= pos.w * pos.w || dot(delta, s.n) <= 0) continue;
            float3 dir = delta * rsqrt(d2);
            float f = d2 / (pos.w * pos.w);
            float radius = asfloat(lamps.Load(base + 52));
            float w = (1 - f*f) * (1 - f*f) / max(d2, radius*radius);
            if (lamps.Load(base + 28) == 1) {
                float4 cone = asfloat(lamps.Load4(base + 32));
                float inner = asfloat(lamps.Load(base + 48));
                float a = saturate((-dot(cone.xyz, dir) - cone.w) / max(inner - cone.w, 0.0001));
                w *= a*a;
            }
            float3 irradiance = asfloat(lamps.Load3(base + 16)) * (w * saturate(dot(s.n, dir)));
            float power = dot(irradiance, float3(0.25,0.5,0.25));
            sum += power;
            if (power > 0 && rand1(seed) * sum < power) {
                chosen = irradiance / power;
                toward = dir;
                lengthToLight = sqrt(d2);
            }
        }
        if (sum > 0 && openTo(origin, toward, lengthToLight)) e += chosen * (sum * spacing);
    }
    return min(s.emission + e * s.diffuse / pi, 60000.0);
}

[numthreads(8,8,1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint2 size = uint2(viewport.xy);
#if SHARC_UPDATE
    // Rotate through a 4x4 tile once every 16 frames.
    uint2 at = 4 * id.xy + uint2(phase & 3, (phase >> 2) & 3);
    if (any(at >= size)) return;
    uint seed = mixBits((at.y * size.x + at.x) ^ (phase * 0x2e5aa075u));
#else
    if (any(id.xy >= (size + 1) / 2)) return;
    uint2 at = min(2 * id.xy + uint2(phase & 1, (phase >> 1) & 1), size - 1);
    uint seed = mixBits((at.y * size.x + at.x) ^ (phase * 0xc2b2ae35u));
#endif
    float z = depths.Load(int3(at,0));
    float2 xy = (at + 0.5) * viewport.zw * float2(2,-2) + float2(-1,1);
    float4 p = mul(inverseViewProjection, float4(xy,z,1));
    float3 v = p.xyz / max(p.w, 1e-8);
    if (z <= 0 || length(v) > reach) {
#if SHARC_QUERY
        samples[id.xy] = float4(0,0,0,-1);
#endif
        return;
    }
    SharcParameters cache = cacheParameters();
    float3 normal = decode(normalMap.Load(int3(at,0)));
    float bias = max(0.001, 0.35 * length(v) * viewport.w);
    RayDesc ray = { camera + (v + normal * bias), bias, bounce(normal, seed), reach };
#if SHARC_UPDATE
    SharcState path;
    SharcInit(path);
    [loop] for (uint i = 0; i < 2; ++i) {
        Surface s;
        if (!trace(ray, s)) {
            SharcUpdateMiss(cache, path, sky(ray.Direction));
            break;
        }
        SharcHitData hit = (SharcHitData)0;
        hit.positionWorld = s.p;
        hit.normalWorld = s.n;
        float3 source = direct(s, seed);
        if (!SharcUpdateHit(cache, path, hit, source, rand1(seed))) break;
        SharcSetThroughput(path, s.diffuse);
        ray.Origin = s.p + 0.001 * s.n;
        ray.TMin = 0.001;
        ray.Direction = bounce(s.n, seed);
    }
#else
    // A cosine-weighted sample estimates incoming irradiance as pi times
    // incident radiance. Preserve sky visibility separately for reflections.
    Surface s;
    float3 li;
    float visibility;
    if (!trace(ray, s)) {
        li = sky(ray.Direction);
        visibility = 1;
    } else {
        SharcHitData hit = (SharcHitData)0;
        hit.positionWorld = s.p;
        hit.normalWorld = s.n;
        uint level = HashGridGetLevel(s.p, cache.hashGridParameters);
        float width = HashGridGetVoxelSize(level, cache.hashGridParameters);
        bool cached = false;
        if (s.t > width) cached = SharcGetCachedRadiance(cache, hit, li, false);
        if (!cached) li = direct(s, seed);
        // Code 2 distinguishes a cache hit from an uncached surface in the
        // debug view. Both count as zero sky in the reconstruction shader.
        visibility = cached ? 2 : 0;
    }
    samples[id.xy] = float4(clamp(li * pi, 0, 60000), visibility);
#endif
}
#endif
