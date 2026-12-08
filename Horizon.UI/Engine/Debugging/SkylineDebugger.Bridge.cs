using System.Text.Json.Nodes;

using Horizon.Content;
using Horizon.Engine.Bridge;
using Horizon.Logging;
using Horizon.Physics;
using Horizon.UI;

namespace Horizon.Engine.Debugging;

// Bridge ownership & remote control extensions for SkylineDebugger (excluded cleanly in Release builds).
public sealed partial class SkylineDebugger : IBridgeDebugger
{
    private SkylineBridgeService bridgeService = null!;
    private bool logSubscribed;

    internal SkylineBridgeService BridgeService => bridgeService;
    internal GameEngine? OwnerEngine => Parent as GameEngine ?? (GameEngine.Instance is { IsDisposed: false } inst ? inst : null);
    internal bool IsBridged => bridgeService.IsBridged;

    private void InitializeBridgeService()
    {
        bridgeService = new SkylineBridgeService(this);
        Log.Written += OnLogEntryRecorded;
        logSubscribed = true;
    }

    private void DisposeBridgeService()
    {
        if (logSubscribed)
        {
            Log.Written -= OnLogEntryRecorded;
            logSubscribed = false;
        }
        bridgeService.AttachBridge(null);
    }

    private void OnLogEntryRecorded(LogLevel level, string message)
    {
        bridgeService.RecordLog(level, message);
        log?.Hear(level, message);
    }

    internal void OnBridgeAttachmentChanged(IBridgeDebugSink? sink)
    {
        if (sink is not null)
            Shown = false; // Never double-render the in-game Skyline dock when hosted inside Hex
    }

    private void MaintainBridgeAndOverlays()
    {
        bridgeService.DrainPendingMutations();

        if (layoutOutlines is not null)
        {
            Each<UICompositor>(compositor =>
            {
                if (!ReferenceEquals(compositor.LayoutOverlay, layoutOutlines))
                    compositor.LayoutOverlay = layoutOutlines;
            });
        }

        if (physicsOutlines)
        {
            Each<PhysicsWorld>(world =>
            {
                if (!world.RenderDebug)
                    world.RenderDebug = true;
            });
        }
    }

    internal JsonObject BuildDebugStateJson()
    {
        int perfDetail = 0;
        Each<PerformanceOverlay>(found => perfDetail = (int)found.Detail);
        return HorizonBridgeProtocol.CreateDebugState(layoutOutlines is not null, physicsOutlines, perfDetail);
    }

    internal JsonObject ApplyBridgeDebugOverlay(string overlay, bool? enabled, int? detail, long? requestId)
    {
        string normalized = (overlay ?? string.Empty).Trim().ToLowerInvariant();
        string? message = null;

        switch (normalized)
        {
            case "layout_outlines" or "layout":
            {
                bool targetState = enabled ?? layoutOutlines is null;
                SetLayoutOutlinesState(targetState);
                message = targetState ? "Layout outlines enabled." : "Layout outlines disabled.";
                break;
            }
            case "physics_outlines" or "physics":
            {
                bool targetState = enabled ?? !physicsOutlines;
                int count = SetPhysicsOutlinesState(targetState);
                string suffix = count == 1 ? "physics world" : "physics worlds";
                message = targetState
                    ? $"Physics outlines enabled ({count} {suffix} in current scene)."
                    : $"Physics outlines disabled ({count} {suffix} in current scene).";
                break;
            }
            case "performance_overlay" or "performance":
            {
                PerformanceOverlay? perf = null;
                Each<PerformanceOverlay>(found => perf ??= found);
                if (perf is null)
                {
                    if (OwnerEngine is not { } engine)
                    {
                        return HorizonBridgeProtocol.CreateDebugOverlayResult(
                            ok: false,
                            layoutOutlines: layoutOutlines is not null,
                            physicsOutlines: physicsOutlines,
                            performanceOverlayDetail: 0,
                            error: "No GameEngine instance attached for PerformanceOverlay.",
                            requestId: requestId);
                    }

                    using (AssetScope.EnterGlobal())
                        perf = engine.AddEntity(new PerformanceOverlay(PerformanceDetail.Off));
                }

                int next = detail.HasValue
                    ? Math.Clamp(detail.Value, 0, 2)
                    : enabled.HasValue
                        ? (enabled.Value ? (perf.Detail == PerformanceDetail.Off ? 1 : (int)perf.Detail) : 0)
                        : (((int)perf.Detail + 1) % 3);
                perf.Detail = (PerformanceDetail)next;
                message = $"Performance overlay set to {perf.Detail}.";
                break;
            }
            default:
            {
                return HorizonBridgeProtocol.CreateDebugOverlayResult(
                    ok: false,
                    layoutOutlines: layoutOutlines is not null,
                    physicsOutlines: physicsOutlines,
                    performanceOverlayDetail: CurrentPerformanceDetail(),
                    error: $"Unknown overlay '{overlay}'.",
                    requestId: requestId);
            }
        }

        JsonObject debugState = BuildDebugStateJson();
        return HorizonBridgeProtocol.CreateDebugOverlayResult(
            ok: true,
            layoutOutlines: HorizonBridgeProtocol.TryGetBool(debugState, "layoutOutlines", false),
            physicsOutlines: HorizonBridgeProtocol.TryGetBool(debugState, "physicsOutlines", false),
            performanceOverlayDetail: HorizonBridgeProtocol.TryGetInt32(debugState, "performanceOverlayDetail") ?? 0,
            message: message,
            requestId: requestId);
    }

    private int CurrentPerformanceDetail()
    {
        int perfDetail = 0;
        Each<PerformanceOverlay>(found => perfDetail = (int)found.Detail);
        return perfDetail;
    }

    /* IBridgeDebugger implementation */

    public void AttachBridge(IBridgeDebugSink? sink) => bridgeService.AttachBridge(sink);

    public JsonObject GetDebugState() => bridgeService.GetDebugState();

    public int DrainPendingMutations() => bridgeService.DrainPendingMutations();

    public void EnqueueMutation(Action mutation) => bridgeService.EnqueueMutation(mutation);

    public void ClearCache() => bridgeService.ClearCache();

    public JsonObject BuildSceneTree() => bridgeService.BuildSceneTree();

    public JsonObject InspectObject(long id, string[]? path = null) => bridgeService.InspectObject(id, path);

    public JsonObject ApplySetMember(long id, string[]? path, string memberName, JsonNode? value) =>
        bridgeService.ApplySetMember(id, path, memberName, value);

    public JsonObject SetEntityEnabled(long id, bool enabled) => bridgeService.SetEntityEnabled(id, enabled);

    public JsonObject CreateEntity(long? parentId, string? name) => bridgeService.CreateEntity(parentId, name);

    public JsonObject DestroyEntity(long id) => bridgeService.DestroyEntity(id);

    public JsonObject SelectObject(long id) => bridgeService.SelectObject(id);

    public JsonObject BuildMetrics() => bridgeService.BuildMetrics();

    public JsonObject BuildContent() => bridgeService.BuildContent();

    public JsonObject PickEntity(double x, double y, double viewportWidth, double viewportHeight, long? requestId) =>
        bridgeService.PickEntity(x, y, viewportWidth, viewportHeight, requestId);

    public JsonObject GetGizmoState(long id, double viewportWidth, double viewportHeight, long? requestId) =>
        bridgeService.GetGizmoState(id, viewportWidth, viewportHeight, requestId);

    public JsonObject ApplyGizmoTransform(
        long id,
        double? worldX,
        double? worldY,
        double? worldZ,
        double? rotation,
        double? scaleX,
        double? scaleY,
        double? scaleZ,
        long? requestId) =>
        bridgeService.ApplyGizmoTransform(id, worldX, worldY, worldZ, rotation, scaleX, scaleY, scaleZ, requestId);

    public JsonObject CaptureStateSnapshot() => bridgeService.CaptureStateSnapshot();

    public int RestoreStateSnapshot(JsonObject snapshot) => bridgeService.RestoreStateSnapshot(snapshot);

    public JsonObject SaveSceneHor(string path, long? requestId) => bridgeService.SaveSceneHor(path, requestId);

    public JsonObject SetDebugOverlay(string overlay, bool? enabled, int? detail = null, long? requestId = null) =>
        bridgeService.SetDebugOverlay(overlay, enabled, detail, requestId);

    bool IBridgeDebugger.Paused
    {
        get => bridgeService.Paused;
        set => bridgeService.Paused = value;
    }

    float IBridgeDebugger.TimeScale
    {
        get => bridgeService.TimeScale;
        set => bridgeService.TimeScale = value;
    }

    void IBridgeDebugger.Step() => bridgeService.Step();
}
