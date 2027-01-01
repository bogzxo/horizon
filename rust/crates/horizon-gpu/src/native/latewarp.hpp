// Experimental D3D12 NGX Frame Warp adapter. The public Streamline release
// exposes camera prediction but does not ship the warp plugin. Keep this
// protocol isolated from the public Reflex API. No injected or borrowed
// process, application identity or game resources are required.
//
// The NGX client calls use NVIDIA's SDK. The feature slot and parameter
// names follow the public interoperability notes in reflex2-warp-lab
// (https://github.com/chasmlol/reflex2-warp-lab). This is an experimental
// runtime contract, subject to change until the integration SDK ships.
constexpr int warp_not_built = -9, warp_missing = -10;

#ifdef HZ_NGX_WARP
constexpr auto warp_id = NVSDK_NGX_Feature_Reserved15;
struct WarpRuntime {
    ID3D12Device* device{};
    std::wstring data;
    const wchar_t* paths[1]{};
    NVSDK_NGX_FeatureCommonInfo common{};

    void shutdown() noexcept {
        if (device) NVSDK_NGX_D3D12_Shutdown1(device);
        device = nullptr;
    }
    int open(ID3D12Device* owner, const std::wstring& folder, const std::string& project) noexcept try {
        auto binary = folder + L"\\nvngx_latewarp.dll";
        if (GetFileAttributesW(binary.c_str()) == INVALID_FILE_ATTRIBUTES) return warp_missing;
        if (!sl::security::verifyEmbeddedSignature(binary.c_str())) return fail_signature;
        // Use the actual D3D device's adapter. A default adapter can differ
        // on laptops, remote sessions and systems with multiple GPUs.
        Microsoft::WRL::ComPtr<IDXGIFactory4> factory;
        Microsoft::WRL::ComPtr<IDXGIAdapter> adapter;
        if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) ||
            FAILED(factory->EnumAdapterByLuid(owner->GetAdapterLuid(), IID_PPV_ARGS(&adapter)))) return unavailable;
        wchar_t home[32768]{};
        auto n = GetEnvironmentVariableW(L"LOCALAPPDATA", home, static_cast<DWORD>(std::size(home)));
        if (!n || n >= std::size(home)) return fail_load;
        data.assign(home,n);
        data += L"\\Horizon";
        if (!CreateDirectoryW(data.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) return fail_load;
        data += L"\\NGX";
        if (!CreateDirectoryW(data.c_str(), nullptr) && GetLastError() != ERROR_ALREADY_EXISTS) return fail_load;
        paths[0] = folder.c_str();
        common.PathListInfo.Path = paths;
        common.PathListInfo.Length = 1;
        constexpr auto engine = NVSDK_NGX_ENGINE_TYPE_CUSTOM;
        constexpr auto version = "5.2.2";
        auto result = NVSDK_NGX_D3D12_Init_with_ProjectID(project.c_str(), engine, version, data.c_str(),
                                                         owner, &common, NVSDK_NGX_Version_API);
        if (NVSDK_NGX_FAILED(result)) return static_cast<int>(result);
        device = owner;
        NVSDK_NGX_FeatureDiscoveryInfo query{};
        query.SDKVersion = NVSDK_NGX_Version_API;
        query.FeatureID = warp_id;
        query.Identifier.IdentifierType = NVSDK_NGX_Application_Identifier_Type_Project_Id;
        query.Identifier.v.ProjectDesc = {project.c_str(),engine,version};
        query.ApplicationDataPath = data.c_str();
        query.FeatureInfo = &common;
        NVSDK_NGX_FeatureRequirement requirements{};
        result = NVSDK_NGX_D3D12_GetFeatureRequirements(adapter.Get(), &query, &requirements);
        if (NVSDK_NGX_FAILED(result)) return static_cast<int>(result);
        return requirements.FeatureSupported == NVSDK_NGX_FeatureSupportResult_Supported ? 0 : unavailable;
    } catch (...) { return bridge_exception; }
};

// A separate owner per output extent. Commands keep the old one alive
// across resizes until its last GPU fence has signalled.
struct WarpEffect {
    NVSDK_NGX_Handle* handle{};
    NVSDK_NGX_Parameter* inputs{};
    uint32_t width{}, height{};

    ~WarpEffect() {
        if (handle) NVSDK_NGX_D3D12_ReleaseFeature(handle);
        if (inputs) NVSDK_NGX_D3D12_DestroyParameters(inputs);
    }

    int init(uint32_t w, uint32_t h) {
        auto result = NVSDK_NGX_D3D12_AllocateParameters(&inputs);
        if (NVSDK_NGX_FAILED(result) || !inputs) return fail_api;
        width = w;
        height = h;
        return 0;
    }

    int record(ID3D12GraphicsCommandList* cmd, uint32_t frame,
               ID3D12Resource* color, ID3D12Resource* depth, ID3D12Resource* output,
               const Pose& now, const Pose& target) {
        if (!handle) {
            inputs->Set("Latewarp.Output.Width",width);
            inputs->Set("Latewarp.Output.Height",height);
            auto create = NVSDK_NGX_D3D12_CreateFeature(cmd,warp_id,inputs,&handle);
            if (NVSDK_NGX_FAILED(create)) return static_cast<int>(create);
            if (!handle) return fail_api;
        }
        // Whole allocations, at display resolution. Compositing is done
        // separately after the warp to keep all of the UI pixel aligned.
        inputs->Set("Latewarp.HudlessColor",color);
        inputs->Set(NVSDK_NGX_Parameter_Depth,depth);
        inputs->Set(NVSDK_NGX_Parameter_Output,output);
        inputs->Set("Latewarp.FrameID",frame);
        inputs->Set("Latewarp.DepthInverted",1u);
        inputs->Set("Latewarp.IsRenderedFrame",0u);
        inputs->Set("Latewarp.EvalFlags",0u);
        inputs->Set("Latewarp.UsePremultiplyUIAlpha",1u);
        // NGX takes opaque addresses for the four matrices. Copy to writable
        // local storage and consume them during this synchronous recording.
        Pose from = now, to = target;
        inputs->Set("Latewarp.WorldToViewMatrix",static_cast<void*>(to.view));
        inputs->Set("Latewarp.ViewToClipMatrix",static_cast<void*>(to.projection));
        inputs->Set("Latewarp.PrevRenderedWorldToViewMatrix",static_cast<void*>(from.view));
        inputs->Set("Latewarp.PrevRenderedViewToClipMatrix",static_cast<void*>(from.projection));
        auto result = NVSDK_NGX_D3D12_EvaluateFeature(cmd,handle,inputs,nullptr);
        return NVSDK_NGX_SUCCEED(result) ? 0 : static_cast<int>(result);
    }
};
#else
struct WarpRuntime {
    void shutdown() noexcept {}
    int open(ID3D12Device*, const std::wstring&, const std::string&) { return warp_not_built; }
};
struct WarpEffect {
    int init(uint32_t, uint32_t) { return warp_not_built; }
    int record(ID3D12GraphicsCommandList*, uint32_t, ID3D12Resource*, ID3D12Resource*, ID3D12Resource*,
               const Pose&, const Pose&) { return warp_not_built; }
};
#endif
