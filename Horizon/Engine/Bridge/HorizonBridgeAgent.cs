using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO.Pipes;
using System.Net.Sockets;
using System.Text.Json.Nodes;
using System.Threading.Channels;

using Horizon.Audio;
using Horizon.Content;
using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Graphics;
using Horizon.Input;
using Horizon.Logging;
using Horizon.Platform;

namespace Horizon.Engine.Bridge;

/// <summary>
/// Runtime control surface exposed by the hosted game to <see cref="HorizonBridgeAgent"/>.
/// Allows testing the bridge without a live Vulkan GPU or OS window.
/// </summary>
public interface IBridgeTarget
{
    string ProcessName { get; }
    string SceneName { get; }
    bool Paused { get; set; }
    float TimeScale { get; set; }
    bool Muted { get; set; }
    double LastFrameMs { get; }
    void Step();
    void RequestStop();

    /// <summary>Attached Skyline runtime debugger service, or null in Release / headless mock targets.</summary>
    IBridgeDebugger? Debugger => null;

    void DispatchSimulation(Action work) => work();

    void SelectScene(string sceneTypeName) { }

    void NotifyHotReload() { }

    Task<JsonObject> ReloadAssetAsync(string path, long? requestId, CancellationToken cancellationToken) =>
        Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "content", ok: true, reloadedCount: 0, requestId: requestId));

    Task WaitForGraphicsReadyAsync(CancellationToken cancellationToken) => Task.CompletedTask;

    void ConfigureOffscreenTransport(bool useExternalMemory, bool hdr) { }

    JsonObject SaveSceneHor(string path, long? requestId) =>
        HorizonBridgeProtocol.CreateSceneSavedResult(false, path, 0, "Scene save not supported by target.", requestId: requestId);
}

/// <summary>
/// Versioned duplex IPC client connecting a Horizon game running on <see cref="HexPreviewHost"/> to Hex.
/// Reads length-prefixed UTF-8 JSON commands on a background reader task, dispatches input/resize/control/reload
/// and Skyline debugging requests safely across threads, and streams rendered frames via
/// <see cref="PreviewFrameRingWriter"/> or Vulkan external memory.
/// </summary>
public sealed class HorizonBridgeAgent : IBridgeDebugSink, IDisposable
{
    public const string ENVIRONMENT_VARIABLE = HorizonBridgeProtocol.ENVIRONMENT_VARIABLE;
    private const int MAX_PENDING_LOGS = 1024;
    private const int MAX_PENDING_FRAME_NOTIFICATIONS = 4;

    private readonly IBridgeTarget target;
    private readonly HexPreviewHost host;
    private readonly string endpoint;
    private readonly PreviewFrameRingWriter frameRing = new();
    private readonly Channel<JsonObject> outbound = Channel.CreateUnbounded<JsonObject>(new UnboundedChannelOptions
    {
        SingleReader = true,
        SingleWriter = false,
        AllowSynchronousContinuations = false
    });

    private readonly CancellationTokenSource cts = new();
    private readonly TaskCompletionSource connectedTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);
    private readonly TaskCompletionSource handshakeTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);

    private Task? runTask;
    private Stream? activeStream;
    private int started;
    private int disposed;
    private int pendingLogs;
    private int pendingFrameMessages;
    private JsonObject? deferredLatestFrame;
    private long externalFrameSeq;
    private long lastFrameTimestamp;
    private double smoothedFps;
    private string lastReportedScene = string.Empty;

    [ThreadStatic]
    private static bool inLogCallback;

    public HorizonBridgeAgent(GameEngine engine, HexPreviewHost host, string endpoint)
        : this(new GameEngineBridgeTarget(engine, host), host, endpoint) { }

    public HorizonBridgeAgent(IBridgeTarget target, HexPreviewHost host, string endpoint)
    {
        ArgumentNullException.ThrowIfNull(target);
        ArgumentNullException.ThrowIfNull(host);
        ArgumentException.ThrowIfNullOrWhiteSpace(endpoint);

        this.target = target;
        this.host = host;
        this.endpoint = endpoint.Trim();
    }

    /// <summary>Task completed once the IPC transport connects (or faults/cancels).</summary>
    public Task ConnectedTask => connectedTcs.Task;

    /// <summary>Task completed once <c>hello_ack</c> is received from Hex.</summary>
    public Task HandshakeTask => handshakeTcs.Task;

    /// <summary>True once <c>hello_ack</c> has been received and accepted.</summary>
    public bool IsHandshakeAccepted { get; private set; }

    /// <summary>Current shared-memory frame ring writer used for preview frames.</summary>
    public PreviewFrameRingWriter FrameRing => frameRing;

    /// <summary>Attached Skyline debugger service, or null when no debugger is present.</summary>
    public IBridgeDebugger? Debugger => target.Debugger;

    /// <summary>Timestamp (Stopwatch ticks) of the most recently received <c>pong</c> message.</summary>
    public long LastPongTimestamp { get; private set; }

    /// <summary>Starts the background IPC connection, log tap (or Skyline debugger sink), and frame readback hook.</summary>
    public void Start()
    {
        if (Interlocked.Exchange(ref started, 1) != 0)
            return;

        HorizonHotReload.RegisterAgent(this);
        host.SetFrameSink(OnOffscreenFrameCompleted);
        host.SetExternalFrameSink(OnOffscreenExternalFrameCompleted);

        runTask = Task.Run(() => RunAsync(cts.Token));
    }

    /// <summary>
    /// Called by <see cref="HorizonHotReload.UpdateApplication"/> after a .NET metadata delta is applied.
    /// Dispatches <c>OnHotReload()</c> onto the simulation thread and sends <c>hot_reload_applied</c> over IPC.
    /// </summary>
    internal void NotifyHotReloadApplied(IReadOnlyList<string> updatedTypes, double elapsedMs)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        target.DispatchSimulation(() => target.NotifyHotReload());
        EnqueueOutbound(HorizonBridgeProtocol.CreateHotReloadApplied(updatedTypes, elapsedMs));
    }

    /// <summary>Queues an error notification to Hex.</summary>
    public void SendError(string message, string? stack = null)
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        EnqueueOutbound(HorizonBridgeProtocol.CreateError(message, stack));
    }

    /// <summary>Queues a current <c>state</c> snapshot to Hex.</summary>
    public void SendState()
    {
        if (Volatile.Read(ref disposed) != 0)
            return;

        string sceneName = target.SceneName;
        lastReportedScene = sceneName;
        EnqueueOutbound(HorizonBridgeProtocol.CreateState(target.Paused, target.TimeScale, sceneName, target.Muted));
    }

    private async Task RunAsync(CancellationToken ct)
    {
        try
        {
            using Stream stream = await ConnectTransportAsync(endpoint, ct).ConfigureAwait(false);
            activeStream = stream;
            connectedTcs.TrySetResult();

            await target.WaitForGraphicsReadyAsync(ct).ConfigureAwait(false);

            var size = host.CurrentSize;
            string sceneName = target.SceneName;
            lastReportedScene = sceneName;

            await HorizonBridgeProtocol.WriteFrameAsync(stream, HorizonBridgeProtocol.CreateHello(
                Environment.ProcessId,
                target.ProcessName,
                sceneName,
                (int)size.Width,
                (int)size.Height,
                externalMemoryKind: GraphicsDevice.IsAvailable ? GraphicsDevice.Current.ExternalMemoryKind : ExternalMemoryTransportKind.None,
                hdrSupported: GraphicsDevice.IsAvailable,
                debugger: target.Debugger is not null ? "skyline" : null), ct).ConfigureAwait(false);
            EnqueueOutbound(HorizonBridgeProtocol.CreateState(
                target.Paused,
                target.TimeScale,
                sceneName,
                target.Muted));

            if (target.Debugger is { } debugger)
            {
                debugger.AttachBridge(this);
                EnqueueOutbound(debugger.GetDebugState());
            }
            else
            {
                Log.Written += OnLogWritten;
            }

            using var linkedCts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            Task writeTask = WriterLoopAsync(stream, linkedCts.Token);
            Task readTask = ReaderLoopAsync(stream, linkedCts.Token);

            Task finished = await Task.WhenAny(writeTask, readTask).ConfigureAwait(false);
            linkedCts.Cancel();

            try
            {
                await Task.WhenAll(writeTask, readTask).ConfigureAwait(false);
            }
            catch (OperationCanceledException)
            {
                // Expected when shutting down one half after the other ends.
            }

            if (finished.IsFaulted && finished.Exception is { InnerException: { } inner } && !ct.IsCancellationRequested)
                Log.Warning($"[HorizonBridge] Connection closed: {inner.Message}");
        }
        catch (OperationCanceledException)
        {
            connectedTcs.TrySetCanceled(ct);
            handshakeTcs.TrySetCanceled(ct);
        }
        catch (Exception ex)
        {
            connectedTcs.TrySetException(ex);
            handshakeTcs.TrySetException(ex);
            Log.Warning($"[HorizonBridge] Failed to connect to '{endpoint}': {ex.Message}");
        }
        finally
        {
            activeStream = null;
        }
    }

    private async Task WriterLoopAsync(Stream stream, CancellationToken ct)
    {
        await foreach (JsonObject msg in outbound.Reader.ReadAllAsync(ct).ConfigureAwait(false))
        {
            string? type = HorizonBridgeProtocol.TryGetString(msg, "type");
            if (type == "log")
                Interlocked.Decrement(ref pendingLogs);
            else if (type == "frame_ready")
            {
                Interlocked.Decrement(ref pendingFrameMessages);
                if (Interlocked.Exchange(ref deferredLatestFrame, null) is { } deferred)
                    TryEnqueueFrameNotification(deferred);
            }

            await HorizonBridgeProtocol.WriteFrameAsync(stream, msg, ct).ConfigureAwait(false);
        }
    }

    private async Task ReaderLoopAsync(Stream stream, CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            JsonObject? msg = await HorizonBridgeProtocol.ReadFrameAsync(stream, ct).ConfigureAwait(false);
            if (msg is null)
                break;

            HandleInboundMessage(msg);
        }
    }

    private void HandleInboundMessage(JsonObject msg)
    {
        string? type = HorizonBridgeProtocol.TryGetString(msg, "type");
        if (string.IsNullOrWhiteSpace(type))
            return;

        long? requestId = HorizonBridgeProtocol.TryGetInt64(msg, "requestId");

        switch (type)
        {
            case "hello_ack":
            {
                bool accepted = HorizonBridgeProtocol.TryGetBool(msg, "accepted", true);
                IsHandshakeAccepted = accepted;
                if (accepted)
                {
                    int? w = HorizonBridgeProtocol.TryGetInt32(msg, "width");
                    int? h = HorizonBridgeProtocol.TryGetInt32(msg, "height");
                    float scale = HorizonBridgeProtocol.TryGetSingle(msg, "scale") ?? host.DisplayScale;
                    string? transport = HorizonBridgeProtocol.TryGetString(msg, "transport");
                    bool hdr = HorizonBridgeProtocol.TryGetBool(msg, "hdr", false);
                    bool useExtMem = string.Equals(transport, "vulkan_shared", StringComparison.OrdinalIgnoreCase)
                        || string.Equals(transport, "external_memory", StringComparison.OrdinalIgnoreCase);

                    host.PreferExternalMemory = useExtMem;
                    host.PreferHdr = hdr;
                    if (useExtMem || hdr)
                        target.ConfigureOffscreenTransport(useExtMem, hdr);

                    if (w is > 0 && h is > 0)
                        host.Resize(w.Value, h.Value, scale);
                }
                else
                {
                    target.RequestStop();
                }
                handshakeTcs.TrySetResult();
                break;
            }

            case "resize":
            {
                int w = HorizonBridgeProtocol.TryGetInt32(msg, "width") ?? 0;
                int h = HorizonBridgeProtocol.TryGetInt32(msg, "height") ?? 0;
                float scale = HorizonBridgeProtocol.TryGetSingle(msg, "scale") ?? host.DisplayScale;
                if (w > 0 && h > 0)
                    host.Resize(w, h, scale);
                break;
            }

            case "focus":
            {
                bool focused = HorizonBridgeProtocol.TryGetBool(msg, "focused", true);
                host.SetFocus(focused);
                break;
            }

            case "input":
            {
                if (msg["events"] is not JsonArray arr || arr.Count == 0)
                    break;

                var batch = new List<InputEvent>(arr.Count);
                for (int i = 0; i < arr.Count; i++)
                {
                    if (arr[i] is not JsonObject evObj)
                        continue;

                    if (!HorizonBridgeProtocol.TryDeserializeInputEvent(evObj, out InputEvent ev, out bool? focusChanged))
                        continue;

                    if (focusChanged.HasValue)
                    {
                        if (batch.Count > 0)
                        {
                            host.InjectInputBatch(batch);
                            batch.Clear();
                        }
                        host.SetFocus(focusChanged.Value);
                    }
                    else
                    {
                        batch.Add(ev);
                    }
                }

                if (batch.Count > 0)
                    host.InjectInputBatch(batch);
                break;
            }

            case "control":
            {
                BridgeControlAction action = HorizonBridgeProtocol.ParseControlAction(HorizonBridgeProtocol.TryGetString(msg, "action"));
                switch (action)
                {
                    case BridgeControlAction.Pause:
                        target.Paused = true;
                        SendState();
                        break;
                    case BridgeControlAction.Resume:
                        target.Paused = false;
                        SendState();
                        break;
                    case BridgeControlAction.Step:
                        target.Step();
                        SendState();
                        break;
                    case BridgeControlAction.TimeScale:
                        if (HorizonBridgeProtocol.TryGetSingle(msg, "value") is { } scale)
                            target.TimeScale = scale;
                        SendState();
                        break;
                    case BridgeControlAction.Mute:
                        target.Muted = HorizonBridgeProtocol.TryGetNullableBool(msg, "value") ?? !target.Muted;
                        SendState();
                        break;
                    case BridgeControlAction.Stop:
                        SendState();
                        target.RequestStop();
                        break;
                }
                break;
            }

            case "get_scene_tree":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "scene_tree");
                    break;
                }
                EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(dbg.BuildSceneTree(), requestId));
                break;
            }

            case "inspect_object":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "object_inspected");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                string[] path = HorizonBridgeProtocol.ReadStringArray(msg, "path");
                EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(dbg.InspectObject(id, path), requestId));
                break;
            }

            case "set_member":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "member_set");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                string member = HorizonBridgeProtocol.TryGetString(msg, "member") ?? string.Empty;
                string[] path = HorizonBridgeProtocol.ReadStringArray(msg, "path");
                msg.TryGetPropertyValue("value", out JsonNode? valueNode);
                JsonNode? cloned = valueNode?.DeepClone();

                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.ApplySetMember(id, path, member, cloned);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "set_entity_enabled":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_enabled");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                bool enabled = HorizonBridgeProtocol.TryGetBool(msg, "enabled", true);
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.SetEntityEnabled(id, enabled);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                    SendState();
                });
                break;
            }

            case "create_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_created");
                    break;
                }
                long? parentId = HorizonBridgeProtocol.TryGetInt64(msg, "parentId");
                string? name = HorizonBridgeProtocol.TryGetString(msg, "name");
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.CreateEntity(parentId, name);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "destroy_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_destroyed");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.DestroyEntity(id);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "create_entity_preset":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_created");
                    break;
                }
                long? parentId = HorizonBridgeProtocol.TryGetInt64(msg, "parentId");
                string preset = HorizonBridgeProtocol.TryGetString(msg, "preset") ?? "Empty";
                string? name = HorizonBridgeProtocol.TryGetString(msg, "name");
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.CreateEntityPreset(parentId, preset, name);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "rename_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_renamed");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                string name = HorizonBridgeProtocol.TryGetString(msg, "name") ?? string.Empty;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.RenameEntity(id, name);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "duplicate_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_duplicated");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.DuplicateEntity(id);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "reparent_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_reparented");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                long newParentId = HorizonBridgeProtocol.TryGetInt64(msg, "newParentId") ?? 0;
                int? index = HorizonBridgeProtocol.TryGetInt32(msg, "index");
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.ReparentEntity(id, newParentId, index);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "add_component":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "component_added");
                    break;
                }
                long entityId = HorizonBridgeProtocol.TryGetInt64(msg, "entityId") ?? 0;
                string compType = HorizonBridgeProtocol.TryGetString(msg, "componentType") ?? string.Empty;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.AddComponent(entityId, compType);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "remove_component":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "component_removed");
                    break;
                }
                long compId = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.RemoveComponent(compId);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "list_component_types":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "component_types");
                    break;
                }
                EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(dbg.ListComponentTypes(), requestId));
                break;
            }

            case "save_prefab_hor":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "prefab_saved");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                string path = HorizonBridgeProtocol.TryGetString(msg, "path") ?? string.Empty;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.SavePrefabHor(id, path);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "instantiate_prefab_hor":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_created");
                    break;
                }
                long? parentId = HorizonBridgeProtocol.TryGetInt64(msg, "parentId");
                string path = HorizonBridgeProtocol.TryGetString(msg, "path") ?? string.Empty;
                double? wx = HorizonBridgeProtocol.TryGetDouble(msg, "worldX");
                double? wy = HorizonBridgeProtocol.TryGetDouble(msg, "worldY");
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.InstantiatePrefabHor(parentId, path, wx, wy);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "load_scene_hor":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "scene_loaded");
                    break;
                }
                string path = HorizonBridgeProtocol.TryGetString(msg, "path") ?? string.Empty;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.LoadSceneHor(path);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "set_editor_camera":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "editor_camera");
                    break;
                }
                bool enabled = HorizonBridgeProtocol.TryGetBool(msg, "enabled", false);
                double? cx = HorizonBridgeProtocol.TryGetDouble(msg, "x");
                double? cy = HorizonBridgeProtocol.TryGetDouble(msg, "y");
                double? cz = HorizonBridgeProtocol.TryGetDouble(msg, "zoom");
                double? dx = HorizonBridgeProtocol.TryGetDouble(msg, "deltaX");
                double? dy = HorizonBridgeProtocol.TryGetDouble(msg, "deltaY");
                long? frameId = HorizonBridgeProtocol.TryGetInt64(msg, "frameEntityId");
                bool reset = HorizonBridgeProtocol.TryGetBool(msg, "reset", false);
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.SetEditorCamera(enabled, cx, cy, cz, dx, dy, frameId, reset);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "select_object":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "object_selected");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                target.DispatchSimulation(() =>
                {
                    JsonObject result = dbg.SelectObject(id);
                    EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(result, requestId));
                });
                break;
            }

            case "select_scene":
            {
                string? sceneName = HorizonBridgeProtocol.TryGetString(msg, "sceneType");
                if (!string.IsNullOrWhiteSpace(sceneName))
                    target.DispatchSimulation(() => target.SelectScene(sceneName));
                break;
            }

            case "get_metrics":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "metrics");
                    break;
                }
                EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(dbg.BuildMetrics(), requestId));
                break;
            }

            case "get_content":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "content");
                    break;
                }
                EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(dbg.BuildContent(), requestId));
                break;
            }

            case "reload_asset":
            {
                string path = HorizonBridgeProtocol.TryGetString(msg, "path") ?? string.Empty;
                _ = HandleReloadAssetAsync(path, requestId);
                break;
            }

            case "capture_state_snapshot":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "state_snapshot");
                    break;
                }
                target.DispatchSimulation(() =>
                {
                    JsonObject snapshot = dbg.CaptureStateSnapshot();
                    EnqueueOutbound(HorizonBridgeProtocol.CreateStateSnapshotResult(snapshot, requestId));
                });
                break;
            }

            case "restore_state_snapshot":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "state_restored");
                    break;
                }
                JsonObject? snapshot = msg["snapshot"] as JsonObject;
                target.DispatchSimulation(() =>
                {
                    if (snapshot is null)
                    {
                        EnqueueOutbound(HorizonBridgeProtocol.CreateStateRestoredResult(false, 0, "Missing snapshot object.", requestId));
                        return;
                    }

                    int restored = dbg.RestoreStateSnapshot(snapshot);
                    EnqueueOutbound(HorizonBridgeProtocol.CreateStateRestoredResult(true, restored, requestId: requestId));
                });
                break;
            }

            case "pick_entity":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "entity_picked");
                    break;
                }
                double x = HorizonBridgeProtocol.TryGetDouble(msg, "x") ?? 0.0;
                double y = HorizonBridgeProtocol.TryGetDouble(msg, "y") ?? 0.0;
                double vpW = HorizonBridgeProtocol.TryGetDouble(msg, "viewportWidth") ?? host.CurrentSize.Width;
                double vpH = HorizonBridgeProtocol.TryGetDouble(msg, "viewportHeight") ?? host.CurrentSize.Height;
                target.DispatchSimulation(() => EnqueueOutbound(dbg.PickEntity(x, y, vpW, vpH, requestId)));
                break;
            }

            case "get_gizmo_state":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "gizmo_state");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                double vpW = HorizonBridgeProtocol.TryGetDouble(msg, "viewportWidth") ?? host.CurrentSize.Width;
                double vpH = HorizonBridgeProtocol.TryGetDouble(msg, "viewportHeight") ?? host.CurrentSize.Height;
                target.DispatchSimulation(() => EnqueueOutbound(dbg.GetGizmoState(id, vpW, vpH, requestId)));
                break;
            }

            case "apply_gizmo_transform":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "gizmo_applied");
                    break;
                }
                long id = HorizonBridgeProtocol.TryGetInt64(msg, "id") ?? 0;
                double? worldX = HorizonBridgeProtocol.TryGetDouble(msg, "worldX");
                double? worldY = HorizonBridgeProtocol.TryGetDouble(msg, "worldY");
                double? worldZ = HorizonBridgeProtocol.TryGetDouble(msg, "worldZ");
                double? rotation = HorizonBridgeProtocol.TryGetDouble(msg, "rotation");
                double? scaleX = HorizonBridgeProtocol.TryGetDouble(msg, "scaleX");
                double? scaleY = HorizonBridgeProtocol.TryGetDouble(msg, "scaleY");
                double? scaleZ = HorizonBridgeProtocol.TryGetDouble(msg, "scaleZ");
                target.DispatchSimulation(() =>
                    EnqueueOutbound(dbg.ApplyGizmoTransform(id, worldX, worldY, worldZ, rotation, scaleX, scaleY, scaleZ, requestId)));
                break;
            }

            case "save_scene_hor":
            {
                string path = HorizonBridgeProtocol.TryGetString(msg, "path") ?? string.Empty;
                if (target.Debugger is { } dbg)
                    target.DispatchSimulation(() => EnqueueOutbound(dbg.SaveSceneHor(path, requestId)));
                else
                    target.DispatchSimulation(() => EnqueueOutbound(target.SaveSceneHor(path, requestId)));
                break;
            }

            case "set_debug_overlay":
            {
                if (target.Debugger is not { } dbg)
                {
                    EnqueueNoDebugger(requestId, "debug_overlay_set");
                    break;
                }
                string overlay = HorizonBridgeProtocol.TryGetString(msg, "overlay") ?? string.Empty;
                bool? enabled = HorizonBridgeProtocol.TryGetNullableBool(msg, "enabled");
                int? detail = HorizonBridgeProtocol.TryGetInt32(msg, "detail");
                target.DispatchSimulation(() =>
                    EnqueueOutbound(dbg.SetDebugOverlay(overlay, enabled, detail, requestId)));
                break;
            }

            case "ping":
            {
                long? id = HorizonBridgeProtocol.TryGetInt64(msg, "id");
                EnqueueOutbound(HorizonBridgeProtocol.CreatePong(id));
                break;
            }

            case "pong":
            {
                LastPongTimestamp = Stopwatch.GetTimestamp();
                break;
            }
        }
    }

    private async Task HandleReloadAssetAsync(string path, long? requestId)
    {
        try
        {
            JsonObject result = await target.ReloadAssetAsync(path, requestId, cts.Token).ConfigureAwait(false);
            EnqueueOutbound(result);
        }
        catch (OperationCanceledException)
        {
            // Ignore during shutdown.
        }
        catch (Exception ex)
        {
            EnqueueOutbound(HorizonBridgeProtocol.CreateReloadResult(path, "unknown", ok: false, reloadedCount: 0, error: ex.Message, requestId: requestId));
        }
    }

    private void OnOffscreenFrameCompleted(uint width, uint height, ReadOnlySpan<byte> rgbaTopDown)
    {
        if (Volatile.Read(ref disposed) != 0 || width == 0 || height == 0)
            return;

        PreviewFrameMetadata meta = frameRing.WriteFrame((int)width, (int)height, rgbaTopDown);
        PublishFrameTimingAndScene(out double frameTimeMs, out double fps);
        TryEnqueueFrameNotification(HorizonBridgeProtocol.CreateFrameReady(
            meta.Generation,
            frameRing.MappingName,
            meta.Slot,
            meta.Width,
            meta.Height,
            meta.Stride,
            meta.Sequence,
            frameTimeMs,
            fps));
    }

    private void OnOffscreenExternalFrameCompleted(ExternalTextureHandle exported)
    {
        if (Volatile.Read(ref disposed) != 0 || !exported.IsValid)
            return;

        long seq = Interlocked.Increment(ref externalFrameSeq);
        PublishFrameTimingAndScene(out double frameTimeMs, out double fps);
        TryEnqueueFrameNotification(HorizonBridgeProtocol.CreateExternalFrameReady(
            in exported,
            seq,
            frameTimeMs,
            fps));
    }

    private void PublishFrameTimingAndScene(out double frameTimeMs, out double fps)
    {
        long now = Stopwatch.GetTimestamp();
        long prev = Interlocked.Exchange(ref lastFrameTimestamp, now);
        double wallMs = prev > 0 ? (now - prev) * 1000.0 / Stopwatch.Frequency : 0.0;
        frameTimeMs = target.LastFrameMs > 0.0 ? target.LastFrameMs : wallMs;
        if (wallMs > 0.01)
        {
            double instFps = 1000.0 / wallMs;
            smoothedFps = smoothedFps <= 0.0 ? instFps : smoothedFps * 0.85 + instFps * 0.15;
        }
        fps = smoothedFps;

        string currentScene = target.SceneName;
        if (!string.Equals(currentScene, lastReportedScene, StringComparison.Ordinal))
            SendState();
    }

    private void TryEnqueueFrameNotification(JsonObject frameMessage)
    {
        if (Interlocked.Increment(ref pendingFrameMessages) <= MAX_PENDING_FRAME_NOTIFICATIONS)
        {
            if (!EnqueueOutbound(frameMessage))
                Interlocked.Decrement(ref pendingFrameMessages);
            return;
        }

        Interlocked.Decrement(ref pendingFrameMessages);
        // Keep the newest frame notification so RunMode.Application never loses its final post-click frame
        // under burst backpressure; WriterLoopAsync flushes it as soon as a slot drains.
        Volatile.Write(ref deferredLatestFrame, frameMessage);
        if (Volatile.Read(ref pendingFrameMessages) < MAX_PENDING_FRAME_NOTIFICATIONS
            && Interlocked.Exchange(ref deferredLatestFrame, null) is { } retry)
        {
            if (Interlocked.Increment(ref pendingFrameMessages) <= MAX_PENDING_FRAME_NOTIFICATIONS)
            {
                if (!EnqueueOutbound(retry))
                    Interlocked.Decrement(ref pendingFrameMessages);
            }
            else
            {
                Interlocked.Decrement(ref pendingFrameMessages);
                Volatile.Write(ref deferredLatestFrame, retry);
            }
        }
    }

    private void EnqueueNoDebugger(long? requestId, string responseType) =>
        EnqueueOutbound(HorizonBridgeProtocol.WithRequestId(new JsonObject
        {
            ["type"] = responseType,
            ["ok"] = false,
            ["error"] = "Skyline debugger is not attached."
        }, requestId));

    private void OnLogWritten(LogLevel level, string message)
    {
        if (Volatile.Read(ref disposed) != 0 || inLogCallback)
            return;

        if (Interlocked.Increment(ref pendingLogs) > MAX_PENDING_LOGS)
        {
            Interlocked.Decrement(ref pendingLogs);
            return;
        }

        inLogCallback = true;
        try
        {
            if (!EnqueueOutbound(HorizonBridgeProtocol.CreateLog(level, message)))
                Interlocked.Decrement(ref pendingLogs);
        }
        finally
        {
            inLogCallback = false;
        }
    }

    void IBridgeDebugSink.SendLog(LogLevel level, string message) => OnLogWritten(level, message);

    void IBridgeDebugSink.SendState() => SendState();

    void IBridgeDebugSink.SendSelectionChanged(long id, string name, string typeName, string kind)
    {
        if (Volatile.Read(ref disposed) == 0)
            EnqueueOutbound(HorizonBridgeProtocol.CreateSelectionChanged(id, name, typeName, kind));
    }

    void IBridgeDebugSink.SendDebugState(JsonObject debugState)
    {
        if (Volatile.Read(ref disposed) == 0)
            EnqueueOutbound(debugState);
    }

    void IBridgeDebugSink.SendMessage(JsonObject message)
    {
        if (Volatile.Read(ref disposed) == 0)
            EnqueueOutbound(message);
    }

    private bool EnqueueOutbound(JsonObject message) => outbound.Writer.TryWrite(message);

    private static async Task<Stream> ConnectTransportAsync(string endpoint, CancellationToken ct)
    {
        if (IsUnixSocketEndpoint(endpoint, out string socketPath))
        {
            var socket = new Socket(AddressFamily.Unix, SocketType.Stream, ProtocolType.Unspecified);
            try
            {
                await socket.ConnectAsync(new UnixDomainSocketEndPoint(socketPath), ct).ConfigureAwait(false);
                return new NetworkStream(socket, ownsSocket: true);
            }
            catch
            {
                socket.Dispose();
                throw;
            }
        }

        string pipeName = NormalizePipeName(endpoint);
        var pipe = new NamedPipeClientStream(".", pipeName, PipeDirection.InOut, PipeOptions.Asynchronous);
        try
        {
            await pipe.ConnectAsync(5000, ct).ConfigureAwait(false);
            return pipe;
        }
        catch
        {
            await pipe.DisposeAsync().ConfigureAwait(false);
            throw;
        }
    }

    internal static bool IsUnixSocketEndpoint(string endpoint, out string socketPath)
    {
        if (endpoint.StartsWith("unix:", StringComparison.OrdinalIgnoreCase))
        {
            socketPath = endpoint["unix:".Length..];
            return true;
        }

        if (!OperatingSystem.IsWindows() &&
            (endpoint.StartsWith('/') || endpoint.StartsWith("./", StringComparison.Ordinal) || endpoint.EndsWith(".sock", StringComparison.OrdinalIgnoreCase)))
        {
            socketPath = endpoint;
            return true;
        }

        socketPath = string.Empty;
        return false;
    }

    internal static string NormalizePipeName(string endpoint)
    {
        const string winPrefix = @"\\.\pipe\";
        return endpoint.StartsWith(winPrefix, StringComparison.OrdinalIgnoreCase)
            ? endpoint[winPrefix.Length..]
            : endpoint;
    }

    public void Dispose()
    {
        if (Interlocked.Exchange(ref disposed, 1) != 0)
            return;

        HorizonHotReload.UnregisterAgent(this);
        target.Debugger?.AttachBridge(null);
        Log.Written -= OnLogWritten;
        host.SetFrameSink(null);
        host.SetExternalFrameSink(null);
        (target as IDisposable)?.Dispose();

        outbound.Writer.TryComplete();
        cts.Cancel();

        try
        {
            activeStream?.Dispose();
        }
        catch
        {
            // Ignore stream close errors during teardown.
        }

        if (runTask is not null)
        {
            try
            {
                runTask.Wait(500);
            }
            catch
            {
                // Best-effort join on teardown.
            }
        }

        frameRing.Dispose();
        cts.Dispose();
        GC.SuppressFinalize(this);
    }

    private sealed class GameEngineBridgeTarget : IBridgeTarget, IDisposable
    {
        private readonly record struct PendingReload(string Path, long? RequestId, TaskCompletionSource<JsonObject> Tcs);

        private readonly GameEngine engine;
        private readonly HexPreviewHost host;
        private readonly ConcurrentQueue<PendingReload> pendingGpuReloads = new();
        private readonly ConcurrentQueue<Action> fallbackMutations = new();
        private readonly TaskCompletionSource deviceReadyTcs = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public IBridgeDebugger? Debugger
        {
            get
            {
#if DEBUG
                return engine.Debugger as IBridgeDebugger;
#else
                return null;
#endif
            }
        }

        public GameEngineBridgeTarget(GameEngine engine, HexPreviewHost host)
        {
            this.engine = engine;
            this.host = host;

            engine.WindowManager.DeviceReady += OnDeviceReady;
            if (GraphicsDevice.IsAvailable)
                deviceReadyTcs.TrySetResult();

            engine.EventManager.PreState += OnPreState;
            engine.WindowManager.Exclusive += OnRenderExclusive;
        }

        private void OnDeviceReady() => deviceReadyTcs.TrySetResult();

        public async Task WaitForGraphicsReadyAsync(CancellationToken cancellationToken)
        {
            if (GraphicsDevice.IsAvailable || deviceReadyTcs.Task.IsCompleted)
                return;

            try
            {
                await deviceReadyTcs.Task.WaitAsync(TimeSpan.FromSeconds(5), cancellationToken).ConfigureAwait(false);
            }
            catch (TimeoutException)
            {
                // Proceed with none/shared_memory fallback if GPU init timed out cleanly.
            }
        }

        public string ProcessName { get; } =
            Path.GetFileNameWithoutExtension(Environment.ProcessPath) is { Length: > 0 } name ? name : "Horizon";

        public string SceneName =>
            engine.SceneManager.CurrentInstance?.GetType().Name
            ?? engine.SceneManager.ActiveScene?.GetType().Name
            ?? string.Empty;

        public bool Paused
        {
            get => engine.SceneManager.Paused;
            set => engine.SceneManager.Paused = value;
        }

        public float TimeScale
        {
            get => engine.SceneManager.TimeScale;
            set => engine.SceneManager.TimeScale = value;
        }

        public bool Muted
        {
            get => host.AudioMuted;
            set => host.AudioMuted = value;
        }

        public double LastFrameMs => GraphicsDevice.IsAvailable ? engine.GpuFrameMs : 0.0;

        public void Step()
        {
            engine.SceneManager.Paused = true;
            engine.SceneManager.Step();
            engine.WindowManager.RequestFrames();
        }

        public void RequestStop() => engine.Exit();

        public void SelectScene(string sceneTypeName) => engine.SceneManager.TrySetRegisteredScene(sceneTypeName);

        public void NotifyHotReload() => HorizonHotReload.NotifyTree(engine);

        public void ConfigureOffscreenTransport(bool useExternalMemory, bool hdr)
        {
            if (GraphicsDevice.IsAvailable)
            {
                GraphicsDevice.Current.RequestOffscreenTransport(useExternalMemory, hdr ? PixelFormat.Rgba16F : PixelFormat.Rgba8);
                if (engine.WindowManager.IsRunning)
                {
                    engine.WindowManager.RequestFrames();
                    engine.WindowManager.Wake();
                }
            }
        }

        public JsonObject SaveSceneHor(string path, long? requestId)
        {
            if (string.IsNullOrWhiteSpace(path))
                return HorizonBridgeProtocol.CreateSceneSavedResult(false, path, 0, "Empty scene path.", requestId: requestId);

            Scene? scene = engine.SceneManager.CurrentInstance ?? engine.SceneManager.ActiveScene;
            if (scene is null)
                return HorizonBridgeProtocol.CreateSceneSavedResult(false, path, 0, "No active scene.", requestId: requestId);

            try
            {
                int count = HidlScene.Save(scene, path);
                return HorizonBridgeProtocol.CreateSceneSavedResult(true, Path.GetFullPath(path), count, requestId: requestId);
            }
            catch (Exception ex)
            {
                return HorizonBridgeProtocol.CreateSceneSavedResult(false, path, 0, ex.Message, requestId: requestId);
            }
        }

        public void DispatchSimulation(Action work)
        {
            if (Debugger is { } dbg)
                dbg.EnqueueMutation(work);
            else
                fallbackMutations.Enqueue(work);

            if (engine.WindowManager.IsRunning)
                engine.WindowManager.Wake();
            else
                OnPreState(0.0f);
        }

        public Task<JsonObject> ReloadAssetAsync(string path, long? requestId, CancellationToken cancellationToken)
        {
            if (string.IsNullOrWhiteSpace(path))
                return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "unknown", ok: false, reloadedCount: 0, error: "Empty asset path.", requestId: requestId));

            string ext = Path.GetExtension(path).ToLowerInvariant();
            if (ext is ".slang" or ".hlsl" or ".png" or ".jpg" or ".jpeg" or ".webp" or ".bmp" or ".tga" or ".gif" or ".hdr" or ".exr")
            {
                if (!engine.WindowManager.IsRunning || !GraphicsDevice.IsAvailable)
                    return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, ext is ".slang" or ".hlsl" ? "shader" : "texture", ok: false, reloadedCount: 0, error: "Graphics device is not running.", requestId: requestId));

                var tcs = new TaskCompletionSource<JsonObject>(TaskCreationOptions.RunContinuationsAsynchronously);
                pendingGpuReloads.Enqueue(new PendingReload(path, requestId, tcs));
                engine.WindowManager.RequestExclusive();
                return tcs.Task.WaitAsync(TimeSpan.FromSeconds(10), cancellationToken);
            }

            if (ext == ".hor")
            {
                ContentFiles.NotifyReloaded(path);
                return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "layout", ok: true, reloadedCount: 1, requestId: requestId));
            }

            if (ext is ".wav" or ".ogg")
            {
                bool invalidated = Sound.Invalidate(path);
                ContentFiles.NotifyReloaded(path);
                return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "audio", ok: true, reloadedCount: invalidated ? 1 : 0, requestId: requestId));
            }

            ContentFiles.NotifyReloaded(path);
            return Task.FromResult(HorizonBridgeProtocol.CreateReloadResult(path, "content", ok: true, reloadedCount: 1, requestId: requestId));
        }

        private void OnPreState(float _)
        {
            Debugger?.DrainPendingMutations();
            while (fallbackMutations.TryDequeue(out Action? work))
                work();
        }

        private void OnRenderExclusive(float _)
        {
            while (pendingGpuReloads.TryDequeue(out PendingReload req))
            {
                try
                {
                    req.Tcs.TrySetResult(ExecuteGpuReloadOnRenderThread(req.Path, req.RequestId));
                }
                catch (Exception ex)
                {
                    req.Tcs.TrySetResult(HorizonBridgeProtocol.CreateReloadResult(req.Path, "gpu", ok: false, reloadedCount: 0, error: ex.Message, requestId: req.RequestId));
                }
            }
        }

        private JsonObject ExecuteGpuReloadOnRenderThread(string path, long? requestId)
        {
            string ext = Path.GetExtension(path).ToLowerInvariant();
            if (ext is ".slang" or ".hlsl")
            {
                Shader[] all = engine.ObjectManager.Shaders.CopyAll();
                var diagnostics = new JsonArray();
                int reloaded = 0;
                bool allOk = true;

                foreach (Shader shader in all)
                {
                    if (!shader.IsValid || !shader.DependsOn(path))
                        continue;

                    if (shader.TryReload(out IReadOnlyList<ShaderDiagnostic> shaderDiags))
                    {
                        reloaded++;
                    }
                    else
                    {
                        allOk = false;
                        for (int i = 0; i < shaderDiags.Count; i++)
                        {
                            ShaderDiagnostic d = shaderDiags[i];
                            diagnostics.Add((JsonNode)new JsonObject
                            {
                                ["file"] = d.File,
                                ["line"] = d.Line,
                                ["column"] = d.Column,
                                ["message"] = d.Message
                            });
                        }
                    }
                }

                ContentFiles.NotifyReloaded(path);
                return HorizonBridgeProtocol.CreateReloadResult(path, "shader", allOk, reloaded, diagnostics, requestId: requestId);
            }

            Texture[] textures = engine.ObjectManager.Textures.CopyAll();
            int reloadedTex = 0;
            bool texOk = true;
            string? firstError = null;
            foreach (Texture tex in textures)
            {
                if (!tex.IsValid || !tex.MatchesPath(path))
                    continue;

                if (tex.TryReload(path, out string? error))
                {
                    reloadedTex++;
                }
                else
                {
                    texOk = false;
                    firstError ??= error;
                }
            }

            ContentFiles.NotifyReloaded(path);
            return HorizonBridgeProtocol.CreateReloadResult(path, "texture", texOk, reloadedTex, error: firstError, requestId: requestId);
        }

        public void Dispose()
        {
            engine.WindowManager.DeviceReady -= OnDeviceReady;
            engine.EventManager.PreState -= OnPreState;
            engine.WindowManager.Exclusive -= OnRenderExclusive;

            deviceReadyTcs.TrySetCanceled();
            while (pendingGpuReloads.TryDequeue(out PendingReload req))
                req.Tcs.TrySetCanceled();
        }
    }
}
