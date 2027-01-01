// Only the optional Windows build includes NVIDIA's SDK. Keep its C++ types,
// including versioned structure headers and virtual frame tokens, on this side.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <d3d12.h>
#include <dxgi1_6.h>
#include <cstdint>
#include <cstring>
#include <memory>
#include <string>
#include <sl.h>
#include <sl_security.h>
#include <sl_dlss.h>
#include <sl_dlss_g.h>
#include <sl_dlss_d.h>
#include <sl_nis.h>
#include <sl_deepdvc.h>
#include <sl_pcl.h>
#include <sl_reflex.h>
#ifdef HZ_NGX_WARP
#include <wrl/client.h>
#include <nvsdk_ngx.h>
#endif

namespace {
using Result = sl::Result;
constexpr int fail_load = -1, fail_signature = -2, fail_api = -3, unavailable = -4;
constexpr int invalid = -5, bridge_exception = -6, no_frame = -7;
constexpr bool ok(Result result) { return result == Result::eOk; }
int code(Result result) { return static_cast<int>(result); }

struct Pose { float view[16], projection[16]; };
#include "latewarp.hpp"

// All calls (including loads and shutdown) are serialized by the native
// runtime. One presentation device owns the plugins for their whole lifetime.
struct Session {
    HMODULE dll{};
    bool initialized{};
    std::wstring folder;
    std::string project_id;
    WarpRuntime warp;
    const wchar_t* paths[1]{};
    sl::FrameToken* frame{};
    uint32_t frame_id{};
    uint32_t reflex_mode{~0u}, frame_limit{};
    #define CORE(name) PFun_##name* name{}
    CORE(slInit);
    CORE(slShutdown);
    CORE(slGetFeatureFunction);
    CORE(slIsFeatureSupported);
    CORE(slIsFeatureLoaded);
    CORE(slSetD3DDevice);
    CORE(slSetConstants);
    CORE(slSetTagForFrame);
    CORE(slEvaluateFeature);
    CORE(slGetNewFrameToken);
    CORE(slFreeResources);
    CORE(slUpgradeInterface);
    CORE(slDLSSGetOptimalSettings);
    CORE(slDLSSSetOptions);
    CORE(slDLSSDGetOptimalSettings);
    CORE(slDLSSDSetOptions);
    CORE(slNISSetOptions);
    CORE(slDeepDVCSetOptions);
    CORE(slDLSSGGetState);
    CORE(slDLSSGSetOptions);
    CORE(slReflexGetState);
    CORE(slReflexSetOptions);
    CORE(slReflexSleep);
    CORE(slReflexSetCameraData);
    CORE(slReflexGetPredictedCameraData);
    CORE(slPCLSetMarker);
    #undef CORE

    ~Session() {
        warp.shutdown();
        if (initialized) slShutdown();
        if (dll) FreeLibrary(dll);
    }
    int load(const wchar_t* directory, const char* project, uint32_t api) {
        project_id = project;
        folder = directory;
        paths[0] = folder.c_str();
        const auto path = folder + L"\\sl.interposer.dll";
        if (!sl::security::verifyEmbeddedSignature(path.c_str())) return fail_signature;
        dll = LoadLibraryExW(path.c_str(), nullptr, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!dll) return fail_load;
        #define IMPORT(name) name = reinterpret_cast<PFun_##name*>(GetProcAddress(dll,#name)); if(!name) return fail_api
        IMPORT(slInit);
        IMPORT(slShutdown);
        IMPORT(slGetFeatureFunction);
        IMPORT(slIsFeatureSupported);
        IMPORT(slIsFeatureLoaded);
        IMPORT(slSetD3DDevice);
        IMPORT(slSetConstants);
        IMPORT(slSetTagForFrame);
        IMPORT(slEvaluateFeature);
        IMPORT(slGetNewFrameToken);
        IMPORT(slFreeResources);
        IMPORT(slUpgradeInterface);
        #undef IMPORT
        using Flags = sl::PreferenceFlags;
        static constexpr sl::Feature features[] = {
            sl::kFeatureDLSS, sl::kFeatureReflex, sl::kFeaturePCL, sl::kFeatureDLSS_G,
            sl::kFeatureDLSS_RR, sl::kFeatureNIS, sl::kFeatureDeepDVC
        };
        sl::Preferences pref{};
        pref.showConsole = false;
        pref.logLevel = sl::LogLevel::eOff;
        pref.pathsToPlugins = paths;
        pref.numPathsToPlugins = 1;
        pref.featuresToLoad = features;
        pref.numFeaturesToLoad = uint32_t(std::size(features));
        pref.flags = Flags::eUseManualHooking | Flags::eUseDXGIFactoryProxy |
                     Flags::eUseFrameBasedResourceTagging | Flags::eDisableCLStateTracking;
        pref.engine = sl::EngineType::eCustom;
        pref.engineVersion = "5.2.2";
        pref.projectId = project;
        pref.renderAPI = api == 0 ? sl::RenderAPI::eD3D12 : sl::RenderAPI::eVulkan;
        auto result = slInit(pref, sl::kSDKVersion);
        initialized = ok(result);
        return code(result);
    }

    template<typename T> bool bind(sl::Feature feature, const char* name, T*& target) {
        void* fn{};
        if (!ok(slGetFeatureFunction(feature, name, fn)) || !fn) return false;
        target = reinterpret_cast<T*>(fn);
        return true;
    }

    int supported(sl::Feature feature, const sl::AdapterInfo& adapter) {
        auto result = slIsFeatureSupported(feature, adapter);
        if (!ok(result)) return code(result);
        bool loaded = false;
        result = slIsFeatureLoaded(feature, loaded);
        if (!ok(result)) return code(result);
        return loaded ? 0 : unavailable;
    }
    void features(const sl::AdapterInfo& adapter, int* results) {
        results[0] = supported(sl::kFeatureDLSS, adapter);
        results[1] = supported(sl::kFeatureReflex, adapter);
        results[2] = supported(sl::kFeatureDLSS_G, adapter);
        #define FEATURE(feature, name) bind(sl::kFeature##feature, #name, name)
        if (!results[0] && !(FEATURE(DLSS, slDLSSGetOptimalSettings) &&
                             FEATURE(DLSS, slDLSSSetOptions))) results[0] = fail_api;
        if (!results[1]) {
            sl::ReflexState state{};
            if (!(FEATURE(Reflex, slReflexGetState) && FEATURE(Reflex, slReflexSetOptions) &&
                  FEATURE(Reflex, slReflexSleep) && FEATURE(PCL, slPCLSetMarker))) results[1] = fail_api;
            else if (!ok(slReflexGetState(state)) || !state.lowLatencyAvailable) results[1] = unavailable;
        }
        if (!results[2] && !(FEATURE(DLSS_G, slDLSSGGetState) &&
                             FEATURE(DLSS_G, slDLSSGSetOptions))) results[2] = fail_api;
        results[3] = results[1];
        if (!results[3] && !(FEATURE(Reflex, slReflexSetCameraData) &&
                             FEATURE(Reflex, slReflexGetPredictedCameraData))) results[3] = fail_api;
        results[5] = supported(sl::kFeatureDLSS_RR, adapter);
        if (!results[5] && !(FEATURE(DLSS_RR, slDLSSDGetOptimalSettings) &&
                             FEATURE(DLSS_RR, slDLSSDSetOptions))) results[5] = fail_api;
        results[6] = supported(sl::kFeatureNIS, adapter);
        if (!results[6] && !FEATURE(NIS, slNISSetOptions)) results[6] = fail_api;
        results[7] = supported(sl::kFeatureDeepDVC, adapter);
        if (!results[7] && !FEATURE(DeepDVC, slDeepDVCSetOptions)) results[7] = fail_api;
        #undef FEATURE
    }
};

sl::DLSSOptions options(uint32_t quality, uint32_t width, uint32_t height) {
    sl::DLSSOptions o{};
    switch (quality) {
    case 1: o.mode = sl::DLSSMode::eDLAA; break;
    case 2: o.mode = sl::DLSSMode::eMaxQuality; break;
    case 3: o.mode = sl::DLSSMode::eBalanced; break;
    case 4: o.mode = sl::DLSSMode::eMaxPerformance; break;
    case 5: o.mode = sl::DLSSMode::eUltraPerformance; break;
    default: o.mode = sl::DLSSMode::eOff; break;
    }
    o.outputWidth = width;
    o.outputHeight = height;
    o.colorBuffersHDR = sl::Boolean::eTrue;
    o.useAutoExposure = sl::Boolean::eTrue;
    return o;
}
template<class T, class Model> void select_model(T& o, Model model) {
    o.dlaaPreset = o.qualityPreset = o.balancedPreset = o.performancePreset =
        o.ultraPerformancePreset = model;
}

sl::DLSSDOptions ray_options(uint32_t quality, uint32_t width, uint32_t height) {
    sl::DLSSDOptions o{};
    o.mode = options(quality,width,height).mode;
    o.outputWidth = width;
    o.outputHeight = height;
    o.colorBuffersHDR = sl::Boolean::eTrue;
    o.normalRoughnessMode = sl::DLSSDNormalRoughnessMode::ePacked;
    return o;
}
} // namespace

extern "C" int hz_sl_open(const wchar_t* path, const char* project, uint32_t api, Session** out) noexcept try {
    auto s = std::make_unique<Session>();
    const int result = s->load(path, project, api);
    if (!result) *out = s.release();
    return result;
} catch (...) { return bridge_exception; }

extern "C" void hz_sl_close(Session* s) noexcept { delete s; }

extern "C" int hz_sl_attach(Session* s, ID3D12Device* device, int* results) noexcept try {
    auto id = device->GetAdapterLuid();
    sl::AdapterInfo adapter{};
    adapter.deviceLUID = reinterpret_cast<uint8_t*>(&id);
    adapter.deviceLUIDSizeInBytes = sizeof(id);
    auto result = s->slSetD3DDevice(device);
    if (!ok(result)) return code(result);
    s->features(adapter, results);
    results[4] = results[1] ? results[1] : s->warp.open(device, s->folder, s->project_id);
    return 0;
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_optimal(Session* s, uint32_t quality, uint32_t w, uint32_t h, uint32_t rays,
                             uint32_t* size) noexcept try {
    if (rays) {
        if (!s->slDLSSDGetOptimalSettings) return unavailable;
        sl::DLSSDOptimalSettings answer{};
        auto result = s->slDLSSDGetOptimalSettings(ray_options(quality,w,h), answer);
        if (!ok(result)) return code(result);
        size[0] = answer.optimalRenderWidth;
        size[1] = answer.optimalRenderHeight;
        return 0;
    }
    if (!s->slDLSSGetOptimalSettings) return unavailable;
    sl::DLSSOptimalSettings answer{};
    auto result = s->slDLSSGetOptimalSettings(options(quality,w,h), answer);
    if (!ok(result)) return code(result);
    size[0] = answer.optimalRenderWidth;
    size[1] = answer.optimalRenderHeight;
    return 0;
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_upgrade(Session* s, void** factory) noexcept try {
    return code(s->slUpgradeInterface(factory));
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_reflex(Session* s, uint32_t mode, uint32_t limit_us) noexcept try {
    if (!s->slReflexSetOptions) return unavailable;
    if (s->reflex_mode == mode && s->frame_limit == limit_us) return 0;
    sl::ReflexOptions o{};
    o.mode = mode == 2 ? sl::eLowLatencyWithBoost : (mode == 1 ? sl::eLowLatency : sl::eOff);
    o.frameLimitUs = limit_us;
    const auto result = s->slReflexSetOptions(o);
    if (ok(result)) {
        s->reflex_mode = mode;
        s->frame_limit = limit_us;
    }
    return code(result);
} catch (...) { return bridge_exception; }

static int frame_token(Session* s, uint32_t id) {
    if (s->frame && s->frame_id == id) return 0;
    sl::FrameToken* next{};
    auto status = s->slGetNewFrameToken(next, &id);
    if (!ok(status)) return code(status);
    if (!next) return no_frame;
    s->frame = next;
    s->frame_id = id;
    return 0;
}

extern "C" int hz_sl_marker(Session* s, uint32_t id, uint32_t mark) noexcept try {
    if (auto failure = frame_token(s,id)) return failure;
    if (mark == 6) {
        if (!s->slReflexSleep) return unavailable;
        return code(s->slReflexSleep(*s->frame));
    }
    if (!s->slPCLSetMarker || (mark > 5 && mark != 7 && mark != 8 && (mark < 13 || mark > 19))) return invalid;
    return code(s->slPCLSetMarker(static_cast<sl::PCLMarker>(mark), *s->frame));
} catch (...) { return bridge_exception; }

struct Camera {
    float projection[16], inverse[16], previous[16], current[16];
    float jitter[2], scale[2], position[3], right[3], up[3], forward[3];
    float near_plane, far_plane, vertical_fov, aspect;
    uint32_t reset, orthographic;
};
static_assert(sizeof(Camera) == 86 * sizeof(float));
static sl::float3 xyz(const float* p) { return {p[0],p[1],p[2]}; }
static void matrix(sl::float4x4& out, const float* p) {
    for (int i=0; i<4; ++i,p+=4) out.setRow(i, {p[0],p[1],p[2],p[3]});
}
static_assert(sizeof(Pose) == 32 * sizeof(float));
static_assert(sizeof(sl::float4x4) == 16 * sizeof(float));

extern "C" int hz_sl_camera(Session* s, uint32_t id, uint32_t view,
                             const Pose* now, const Pose* previous) noexcept try {
    if (!s->slReflexSetCameraData) return unavailable;
    if (auto failure = frame_token(s,id)) return failure;
    sl::ReflexCameraData in{};
    matrix(in.worldToViewMatrix, now->view);
    matrix(in.viewToClipMatrix, now->projection);
    matrix(in.prevRenderedWorldToViewMatrix, previous->view);
    matrix(in.prevRenderedViewToClipMatrix, previous->projection);
    // SetCameraData emits CameraConstructed itself.
    return code(s->slReflexSetCameraData(sl::ViewportHandle(view), *s->frame, in));
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_predict(Session* s, uint32_t id, uint32_t view, Pose* out) noexcept try {
    if (!s->slReflexGetPredictedCameraData) return unavailable;
    if (auto failure = frame_token(s,id)) return failure;
    sl::ReflexPredictedCameraData data{};
    auto result = s->slReflexGetPredictedCameraData(sl::ViewportHandle(view), *s->frame, data);
    // In the public SDK this first request enables predictions for future frames.
    if (result == Result::eErrorInvalidState) return -8;
    if (ok(result)) {
        std::memcpy(out->view, &data.predictedWorldToViewMatrix, sizeof(out->view));
        std::memcpy(out->projection, &data.predictedViewToClipMatrix, sizeof(out->projection));
    }
    return code(result);
} catch (...) { return bridge_exception; }

static sl::Constants constants(const Camera& in) {
    sl::Constants c{};
    matrix(c.cameraViewToClip,in.projection);
    matrix(c.clipToCameraView,in.inverse);
    matrix(c.clipToPrevClip,in.previous);
    matrix(c.prevClipToClip,in.current);
    c.jitterOffset = {in.jitter[0],in.jitter[1]};
    c.mvecScale = {in.scale[0],in.scale[1]};
    c.cameraPinholeOffset = {0,0};
    c.cameraPos = xyz(in.position);
    c.cameraRight = xyz(in.right);
    c.cameraUp = xyz(in.up);
    c.cameraFwd = xyz(in.forward);
    c.cameraNear = in.near_plane;
    c.cameraFar = in.far_plane;
    c.cameraFOV = in.vertical_fov;
    c.cameraAspectRatio = in.aspect;
    c.cameraMotionIncluded = sl::eTrue;
    c.motionVectors3D = sl::eFalse;
    c.depthInverted = sl::eTrue;
    c.motionVectorsDilated = sl::eFalse;
    c.motionVectorsJittered = sl::eFalse;
    c.reset = in.reset ? sl::eTrue : sl::eFalse;
    c.orthographicProjection = in.orthographic ? sl::eTrue : sl::eFalse;
    return c;
}

constexpr uint32_t sampled = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE |
                             D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
static void ray_camera(sl::DLSSDOptions& o, const Camera& c) {
    // Row-vector matrices. View space looks down -Z. Surface normals and
    // hit distances are in world space, and the origin is not rebased.
    const auto r = c.right, u = c.up, f = c.forward, p = c.position;
    auto dot = [p](const float* a) { return p[0]*a[0] + p[1]*a[1] + p[2]*a[2]; };
    for (int i=0; i<3; ++i) o.worldToCameraView.setRow(i,{r[i], u[i], -f[i], 0});
    o.worldToCameraView.setRow(3,{-dot(r), -dot(u), dot(f), 1});
    o.cameraViewToWorld.setRow(0,{r[0],r[1],r[2],0});
    o.cameraViewToWorld.setRow(1,{u[0],u[1],u[2],0});
    o.cameraViewToWorld.setRow(2,{-f[0],-f[1],-f[2],0});
    o.cameraViewToWorld.setRow(3,{p[0],p[1],p[2],1});
}

extern "C" int hz_sl_evaluate(Session* s, uint32_t frame, uint32_t view, uint32_t quality, const Camera* camera,
    ID3D12GraphicsCommandList* cmd, ID3D12Resource* input, ID3D12Resource* depth, ID3D12Resource* motion,
    ID3D12Resource* output, uint32_t for_generation, uint32_t model, ID3D12Resource* const* guides) noexcept try {
    if (guides ? !s->slDLSSDSetOptions : !s->slDLSSSetOptions) return unavailable;
    if (auto failure = frame_token(s,frame)) return failure;
    const sl::ViewportHandle viewport{view};
    const auto src = input->GetDesc(), dst = output->GetDesc();
    const sl::Extent from{0,0,static_cast<uint32_t>(src.Width),src.Height};
    const sl::Extent to{0,0,static_cast<uint32_t>(dst.Width),dst.Height};
    Result result;
    if (guides) {
        auto o = ray_options(quality,to.width,to.height);
        select_model(o, static_cast<sl::DLSSDPreset>(model));
        ray_camera(o,*camera);
        result = s->slDLSSDSetOptions(viewport,o);
    } else {
        auto o = options(quality,to.width,to.height);
        select_model(o, static_cast<sl::DLSSPreset>(model));
        result = s->slDLSSSetOptions(viewport,o);
    }
    if (!ok(result)) return code(result);
    result = s->slSetConstants(constants(*camera),*s->frame,viewport);
    if (!ok(result)) return code(result);
    using Type = sl::ResourceType;
    using Life = sl::ResourceLifecycle;
    sl::Resource hdr{Type::eTex2d,input,sampled};
    sl::Resource d{Type::eTex2d,depth,sampled};
    sl::Resource mv{Type::eTex2d,motion,sampled};
    sl::Resource resolved{Type::eTex2d,output,D3D12_RESOURCE_STATE_UNORDERED_ACCESS};
    const auto keep = for_generation ? Life::eValidUntilPresent : Life::eValidUntilEvaluate;
    sl::ResourceTag tags[] = {
        {&hdr,sl::kBufferTypeScalingInputColor,Life::eValidUntilEvaluate,&from},
        {&d,sl::kBufferTypeDepth,keep,&from},
        {&mv,sl::kBufferTypeMotionVectors,keep,&from},
        {&resolved,sl::kBufferTypeScalingOutputColor,Life::eValidUntilEvaluate,&to}
    };
    result = s->slSetTagForFrame(*s->frame, viewport, tags, uint32_t(std::size(tags)), cmd);
    if (!ok(result)) return code(result);
    const sl::BaseStructure* inputs[] = { &viewport };
    if (!guides) return code(s->slEvaluateFeature(sl::kFeatureDLSS, *s->frame, inputs, 1, cmd));
    sl::Resource diffuse{Type::eTex2d,guides[0],sampled};
    sl::Resource specular{Type::eTex2d,guides[1],sampled};
    sl::Resource surface{Type::eTex2d,guides[2],sampled};
    sl::Resource distance{Type::eTex2d,guides[3],sampled};
    sl::ResourceTag ray_tags[] = {
        {&diffuse,sl::kBufferTypeAlbedo,Life::eValidUntilEvaluate,&from},
        {&specular,sl::kBufferTypeSpecularAlbedo,Life::eValidUntilEvaluate,&from},
        {&surface,sl::kBufferTypeNormalRoughness,Life::eValidUntilEvaluate,&from},
        {&distance,sl::kBufferTypeSpecularHitDistance,Life::eValidUntilEvaluate,&from},
    };
    result = s->slSetTagForFrame(*s->frame, viewport, ray_tags, uint32_t(std::size(ray_tags)), cmd);
    if (!ok(result)) return code(result);
    return code(s->slEvaluateFeature(sl::kFeatureDLSS_RR, *s->frame, inputs, 1, cmd));
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_free(Session* s, uint32_t view) noexcept try {
    if (!s->slDLSSSetOptions) return unavailable;
    const sl::ViewportHandle viewport{view};
    return code(s->slFreeResources(sl::kFeatureDLSS,viewport));
} catch (...) { return bridge_exception; }

struct Generation {
    uint32_t flags;
    uint32_t min_side;
    uint32_t max_extra;
    uint32_t presented;
    uint32_t vsync;
    uint32_t dynamic;
};
static_assert(sizeof(Generation) == sizeof(uint32_t) * 6);
extern "C" int hz_sl_generation_state(Session* s, uint32_t view, Generation* out) noexcept try {
    if (!s->slDLSSGGetState) return unavailable;
    sl::DLSSGState state{};
    auto result = s->slDLSSGGetState(sl::ViewportHandle{view}, state, nullptr);
    if (!ok(result)) return code(result);
    *out = {static_cast<uint32_t>(state.status), state.minWidthOrHeight, state.numFramesToGenerateMax,
            state.numFramesActuallyPresented, static_cast<uint32_t>(state.bIsVsyncSupportAvailable == sl::eTrue),
            static_cast<uint32_t>(state.bIsDynamicMFGSupported == sl::eTrue)};
    return 0;
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_generation(Session* s, uint32_t view, uint32_t extra, int32_t target) noexcept try {
    if (!s->slDLSSGSetOptions) return unavailable;
    sl::DLSSGOptions options{};
    options.mode = extra ? sl::DLSSGMode::eOn : sl::DLSSGMode::eOff;
    if (target >= 0) {
        options.mode = sl::DLSSGMode::eDynamic;
        options.dynamicTargetFrameRate = static_cast<float>(target);
    } else if (extra) options.numFramesToGenerate = extra;
    options.queueParallelismMode = sl::DLSSGQueueParallelismMode::eBlockPresentingClientQueue;
    return code(s->slDLSSGSetOptions(sl::ViewportHandle{view}, options));
} catch (...) { return bridge_exception; }

// NIS follows temporal anti-aliasing in linear HDR. Dynamic Vibrance uses
// the final display-referred scene in place, before any UI is painted.
extern "C" int hz_sl_enhance(Session* s, uint32_t frame, uint32_t view, ID3D12GraphicsCommandList* cmd,
    ID3D12Resource* input, ID3D12Resource* output, float strength, float boost) noexcept try {
    if (input ? !s->slNISSetOptions : !s->slDeepDVCSetOptions) return unavailable;
    if (auto failure = frame_token(s,frame)) return failure;
    const sl::ViewportHandle viewport{view};
    const auto dst = output->GetDesc();
    const sl::Extent to{0,0,static_cast<uint32_t>(dst.Width),dst.Height};
    using Type = sl::ResourceType;
    using Life = sl::ResourceLifecycle;
    sl::Resource result{Type::eTex2d,output,D3D12_RESOURCE_STATE_UNORDERED_ACCESS};
    sl::ResourceTag resolved{&result,sl::kBufferTypeScalingOutputColor,Life::eValidUntilEvaluate,&to};
    const sl::BaseStructure* inputs[] = { &viewport };
    if (input) {
        const auto src = input->GetDesc();
        const sl::Extent from{0,0,static_cast<uint32_t>(src.Width),src.Height};
        sl::NISOptions options{};
        options.mode = src.Width == dst.Width && src.Height == dst.Height ?
            sl::NISMode::eSharpen : sl::NISMode::eScaler;
        options.hdrMode = sl::NISHDR::eLinear;
        options.sharpness = strength;
        auto status = s->slNISSetOptions(viewport,options);
        if (!ok(status)) return code(status);
        sl::Resource color{Type::eTex2d,input,sampled};
        sl::ResourceTag tags[] = {
            {&color,sl::kBufferTypeScalingInputColor,Life::eValidUntilEvaluate,&from}, resolved
        };
        status = s->slSetTagForFrame(*s->frame,viewport,tags,uint32_t(std::size(tags)),cmd);
        if (!ok(status)) return code(status);
        return code(s->slEvaluateFeature(sl::kFeatureNIS,*s->frame,inputs,1,cmd));
    }
    sl::DeepDVCOptions options{};
    options.mode = sl::DeepDVCMode::eOn;
    options.intensity = strength;
    options.saturationBoost = boost;
    auto status = s->slDeepDVCSetOptions(viewport,options);
    if (!ok(status)) return code(status);
    status = s->slSetTagForFrame(*s->frame,viewport,&resolved,1,cmd);
    if (!ok(status)) return code(status);
    return code(s->slEvaluateFeature(sl::kFeatureDeepDVC,*s->frame,inputs,1,cmd));
} catch (...) { return bridge_exception; }

// This tag is made after tone mapping and before UI composition. Both images
// remain owned by the frame until the swap chain has presented it.
extern "C" int hz_sl_display(Session* s, uint32_t frame, uint32_t view, ID3D12GraphicsCommandList* cmd,
    ID3D12Resource* hudless, ID3D12Resource* ui) noexcept try {
    if (auto failure = frame_token(s,frame)) return failure;
    const auto desc = hudless->GetDesc();
    const sl::Extent full{0,0,static_cast<uint32_t>(desc.Width),desc.Height};
    sl::Resource color{sl::ResourceType::eTex2d,hudless,sampled};
    sl::Resource overlay{sl::ResourceType::eTex2d,ui,sampled};
    constexpr auto until = sl::ResourceLifecycle::eValidUntilPresent;
    sl::ResourceTag tags[] = {
        {&color,sl::kBufferTypeHUDLessColor,until,&full},
        {ui ? &overlay : nullptr,sl::kBufferTypeUIColorAndAlpha,until,&full},
        {nullptr,sl::kBufferTypeBackbuffer,until,&full}
    };
    return code(s->slSetTagForFrame(*s->frame, sl::ViewportHandle{view}, tags, uint32_t(std::size(tags)),cmd));
} catch (...) { return bridge_exception; }

extern "C" int hz_sl_report(Session* s, uint64_t* times) noexcept try {
    if (!s->slReflexGetState) return unavailable;
    sl::ReflexState state{};
    const auto result = s->slReflexGetState(state);
    if (!ok(result)) return code(result);
    if (!state.latencyReportAvailable) return 0;
    for (int i=0; i<sl::kReflexFrameReportCount; ++i) {
        const auto& f = state.frameReport[i];
        const auto& camera = state.frameReport2[i];
        if (!f.simStartTime || !f.presentEndTime || f.gpuRenderEndTime < f.simStartTime ||
            f.gpuRenderEndTime <= times[8]) continue;
        const uint64_t row[] = { f.frameID, f.simStartTime, f.simEndTime, f.renderSubmitStartTime,
            f.renderSubmitEndTime, f.presentStartTime, f.presentEndTime, f.gpuRenderStartTime, f.gpuRenderEndTime,
            f.inputSampleTime, camera.cameraConstructedTime, f.driverStartTime, f.driverEndTime,
            f.osRenderQueueStartTime, f.osRenderQueueEndTime, f.gpuActiveRenderTimeUs,
            f.gpuFrameTimeUs, camera.crossAdapterCopyTimeUs };
        static_assert(std::size(row) == 18);
        std::memcpy(times, row, sizeof(row));
    }
    return 0;
} catch (...) { return bridge_exception; }

extern "C" int hz_warp_create(uint32_t width, uint32_t height, WarpEffect** out) noexcept try {
    auto effect = std::make_unique<WarpEffect>();
    if (auto error = effect->init(width,height)) return error;
    *out = effect.release();
    return 0;
} catch (...) { return bridge_exception; }

extern "C" void hz_warp_destroy(WarpEffect* effect) noexcept { delete effect; }

extern "C" int hz_warp_record(WarpEffect* effect, ID3D12GraphicsCommandList* cmd, uint32_t frame,
                              ID3D12Resource* color, ID3D12Resource* depth, ID3D12Resource* output,
                              const Pose* current, const Pose* target) noexcept try {
    return effect->record(cmd,frame,color,depth,output,*current,*target);
} catch (...) { return bridge_exception; }
