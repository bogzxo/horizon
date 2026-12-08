using System.Buffers;
using System.Buffers.Binary;
using System.Diagnostics;
using System.Globalization;
using System.Numerics;
using System.Text.Json;
using System.Text.Json.Nodes;

using Horizon.Graphics;
using Horizon.Input;
using Horizon.Logging;

namespace Horizon.Engine.Bridge;

/// <summary>Control actions sent from Hex to the running game over the preview bridge.</summary>
public enum BridgeControlAction
{
    Unknown = 0,
    Pause,
    Resume,
    Step,
    TimeScale,
    Mute,
    Stop
}

/// <summary>
/// Versioned length-prefixed UTF-8 JSON protocol helpers for <see cref="HorizonBridgeAgent"/> and Hex.
/// Uses <see cref="System.Text.Json.Nodes"/> exclusively so it is 100% NativeAOT and trim safe.
/// </summary>
public static class HorizonBridgeProtocol
{
    public const int PROTOCOL_VERSION = 1;
    public const int MAX_MESSAGE_BYTES = 4 * 1024 * 1024;
    public const string ENVIRONMENT_VARIABLE = "HORIZON_EDITOR_BRIDGE";

    /// <summary>Serializes <paramref name="message"/> into a 4-byte LE length-prefixed UTF-8 JSON frame.</summary>
    public static byte[] EncodeFrame(JsonObject message)
    {
        ArgumentNullException.ThrowIfNull(message);

        var buffer = new ArrayBufferWriter<byte>(256);
        // Reserve 4 bytes for the length prefix
        Span<byte> header = buffer.GetSpan(4);
        buffer.Advance(4);

        using (var writer = new Utf8JsonWriter(buffer))
            message.WriteTo(writer);

        int payloadLength = buffer.WrittenCount - 4;
        if (payloadLength > MAX_MESSAGE_BYTES)
            throw new InvalidOperationException($"Bridge message of {payloadLength} bytes exceeds maximum {MAX_MESSAGE_BYTES}.");

        byte[] result = buffer.WrittenSpan.ToArray();
        BinaryPrimitives.WriteInt32LittleEndian(result.AsSpan(0, 4), payloadLength);
        return result;
    }

    /// <summary>Writes a length-prefixed UTF-8 JSON message to <paramref name="stream"/>.</summary>
    public static async Task WriteFrameAsync(Stream stream, JsonObject message, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(stream);
        byte[] frame = EncodeFrame(message);
        await stream.WriteAsync(frame, cancellationToken).ConfigureAwait(false);
        await stream.FlushAsync(cancellationToken).ConfigureAwait(false);
    }

    /// <summary>
    /// Reads the next length-prefixed UTF-8 JSON <see cref="JsonObject"/> from <paramref name="stream"/>.
    /// Returns null on clean end-of-stream before the next frame header.
    /// </summary>
    public static async Task<JsonObject?> ReadFrameAsync(Stream stream, CancellationToken cancellationToken = default)
    {
        ArgumentNullException.ThrowIfNull(stream);

        byte[] lenBuf = new byte[4];
        int read = await ReadAtLeastOrEofAsync(stream, lenBuf, cancellationToken).ConfigureAwait(false);
        if (read == 0)
            return null;
        if (read < 4)
            throw new EndOfStreamException("Unexpected end of stream reading bridge frame length.");

        int length = BinaryPrimitives.ReadInt32LittleEndian(lenBuf);
        if (length <= 0 || length > MAX_MESSAGE_BYTES)
            throw new InvalidDataException($"Invalid bridge frame length {length}.");

        byte[] payload = ArrayPool<byte>.Shared.Rent(length);
        try
        {
            await stream.ReadExactlyAsync(payload.AsMemory(0, length), cancellationToken).ConfigureAwait(false);
            JsonNode? node = JsonNode.Parse(payload.AsSpan(0, length));
            return node as JsonObject ?? throw new InvalidDataException("Bridge frame root JSON must be an object.");
        }
        finally
        {
            ArrayPool<byte>.Shared.Return(payload);
        }
    }

    private static async Task<int> ReadAtLeastOrEofAsync(Stream stream, byte[] buffer, CancellationToken cancellationToken)
    {
        int total = 0;
        while (total < buffer.Length)
        {
            int n = await stream.ReadAsync(buffer.AsMemory(total, buffer.Length - total), cancellationToken).ConfigureAwait(false);
            if (n == 0)
                return total;
            total += n;
        }
        return total;
    }

    /* Outbound message builders (Game -> Hex) */

    public static JsonObject CreateHello(
        int pid,
        string processName,
        string sceneName,
        int width,
        int height,
        int protocolVersion = PROTOCOL_VERSION,
        ExternalMemoryTransportKind externalMemoryKind = ExternalMemoryTransportKind.None,
        bool hdrSupported = false,
        string? debugger = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "hello",
            ["protocolVersion"] = protocolVersion,
            ["pid"] = pid,
            ["processName"] = processName,
            ["sceneName"] = sceneName,
            ["width"] = width,
            ["height"] = height
        };
        if (externalMemoryKind != ExternalMemoryTransportKind.None)
            obj["externalMemoryKind"] = ExternalMemoryKindToWire(externalMemoryKind);
        if (hdrSupported)
            obj["hdr"] = true;
        if (!string.IsNullOrEmpty(debugger))
            obj["debugger"] = debugger;
        return obj;
    }

    public static JsonObject CreateHelloAck(
        bool accepted = true,
        int? width = null,
        int? height = null,
        float? scale = null,
        int protocolVersion = PROTOCOL_VERSION,
        string? transport = null,
        bool? hdr = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "hello_ack",
            ["protocolVersion"] = protocolVersion,
            ["accepted"] = accepted
        };
        if (width.HasValue) obj["width"] = width.Value;
        if (height.HasValue) obj["height"] = height.Value;
        if (scale.HasValue) obj["scale"] = scale.Value;
        if (!string.IsNullOrWhiteSpace(transport)) obj["transport"] = transport;
        if (hdr.HasValue) obj["hdr"] = hdr.Value;
        return obj;
    }

    public static JsonObject CreateFrameReady(
        long generation,
        string mappingName,
        int slot,
        int width,
        int height,
        int stride,
        long seq,
        double frameTimeMs,
        double fps) => new()
    {
        ["type"] = "frame_ready",
        ["transport"] = "shared_memory",
        ["generation"] = generation,
        ["mappingName"] = mappingName,
        ["slot"] = slot,
        ["width"] = width,
        ["height"] = height,
        ["stride"] = stride,
        ["seq"] = seq,
        ["frameTimeMs"] = frameTimeMs,
        ["fps"] = fps
    };

    public static JsonObject CreateExternalFrameReady(
        in ExternalTextureHandle handle,
        long seq,
        double frameTimeMs,
        double fps) => new()
    {
        ["type"] = "frame_ready",
        ["transport"] = "vulkan_shared",
        ["generation"] = handle.Generation,
        ["width"] = (int)handle.Width,
        ["height"] = (int)handle.Height,
        ["seq"] = seq,
        ["frameTimeMs"] = frameTimeMs,
        ["fps"] = fps,
        ["externalHandle"] = SerializeExternalHandle(in handle)
    };

    public static JsonObject SerializeExternalHandle(in ExternalTextureHandle handle) => new()
    {
        ["kind"] = ExternalMemoryKindToWire(handle.Kind),
        ["handle"] = (long)handle.Handle,
        ["sourceProcessId"] = handle.SourceProcessId,
        ["allocationSize"] = (long)handle.AllocationSize,
        ["width"] = (int)handle.Width,
        ["height"] = (int)handle.Height,
        ["format"] = handle.Format.ToString(),
        ["generation"] = handle.Generation
    };

    public static bool TryDeserializeExternalHandle(JsonObject? obj, out ExternalTextureHandle handle)
    {
        handle = default;
        if (obj is null)
            return false;

        ExternalMemoryTransportKind kind = ParseExternalMemoryKind(TryGetString(obj, "kind"));
        long rawHandle = TryGetInt64(obj, "handle") ?? 0;
        int pid = TryGetInt32(obj, "sourceProcessId") ?? 0;
        long allocSize = TryGetInt64(obj, "allocationSize") ?? 0;
        int width = TryGetInt32(obj, "width") ?? 0;
        int height = TryGetInt32(obj, "height") ?? 0;
        long generation = TryGetInt64(obj, "generation") ?? 0;
        string? fmtStr = TryGetString(obj, "format");
        if (!Enum.TryParse(fmtStr, ignoreCase: true, out PixelFormat format))
            format = PixelFormat.Rgba8;

        if (kind == ExternalMemoryTransportKind.None || rawHandle == 0 || width <= 0 || height <= 0)
            return false;

        handle = new ExternalTextureHandle(
            kind,
            (nint)rawHandle,
            pid,
            (ulong)Math.Max(0, allocSize),
            (uint)width,
            (uint)height,
            format,
            generation);
        return true;
    }

    public static string ExternalMemoryKindToWire(ExternalMemoryTransportKind kind) => kind switch
    {
        ExternalMemoryTransportKind.Win32NtHandle => "win32_nt_handle",
        ExternalMemoryTransportKind.OpaqueFd => "opaque_fd",
        ExternalMemoryTransportKind.MetalIoSurface => "metal_io_surface",
        _ => "none"
    };

    public static ExternalMemoryTransportKind ParseExternalMemoryKind(string? value) => value?.Trim().ToLowerInvariant() switch
    {
        "win32_nt_handle" or "win32nthandle" or "win32" => ExternalMemoryTransportKind.Win32NtHandle,
        "opaque_fd" or "opaquefd" or "fd" => ExternalMemoryTransportKind.OpaqueFd,
        "metal_io_surface" or "metaliosurface" or "metal" => ExternalMemoryTransportKind.MetalIoSurface,
        _ => ExternalMemoryTransportKind.None
    };

    public static JsonObject CreateLog(LogLevel level, string message) => new()
    {
        ["type"] = "log",
        ["level"] = level.ToString().ToLowerInvariant(),
        ["message"] = message
    };

    public static JsonObject CreateState(bool paused, float timeScale, string sceneName, bool muted = false) => new()
    {
        ["type"] = "state",
        ["paused"] = paused,
        ["timeScale"] = timeScale,
        ["sceneName"] = sceneName,
        ["muted"] = muted
    };

    public static JsonObject CreateError(string message, string? stack = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "error",
            ["message"] = message
        };
        if (!string.IsNullOrEmpty(stack))
            obj["stack"] = stack;
        return obj;
    }

    public static JsonObject CreatePong(long? id = null)
    {
        var obj = new JsonObject { ["type"] = "pong" };
        if (id.HasValue)
            obj["id"] = id.Value;
        return obj;
    }

    public static JsonObject CreatePing(long? id = null)
    {
        var obj = new JsonObject { ["type"] = "ping" };
        if (id.HasValue)
            obj["id"] = id.Value;
        return obj;
    }

    /* Inbound message builders (also useful for Hex & tests) */

    public static JsonObject CreateResize(int width, int height, float scale = 1.0f) => new()
    {
        ["type"] = "resize",
        ["width"] = width,
        ["height"] = height,
        ["scale"] = scale
    };

    /* Phase 3 & 4 message builders (requests & responses) */

    public static JsonObject CreateGetSceneTree(long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "get_scene_tree" }, requestId);

    public static JsonObject CreateInspectObject(long id, IReadOnlyList<string>? path = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "inspect_object",
            ["id"] = id
        };
        if (path is { Count: > 0 })
        {
            var arr = new JsonArray();
            for (int i = 0; i < path.Count; i++)
                arr.Add((JsonNode)JsonValue.Create(path[i])!);
            obj["path"] = arr;
        }
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateSetMember(long id, string member, JsonNode? value, IReadOnlyList<string>? path = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "set_member",
            ["id"] = id,
            ["member"] = member,
            ["value"] = value?.DeepClone()
        };
        if (path is { Count: > 0 })
        {
            var arr = new JsonArray();
            for (int i = 0; i < path.Count; i++)
                arr.Add((JsonNode)JsonValue.Create(path[i])!);
            obj["path"] = arr;
        }
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateSetEntityEnabled(long id, bool enabled, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "set_entity_enabled",
            ["id"] = id,
            ["enabled"] = enabled
        }, requestId);

    public static JsonObject CreateDestroyEntity(long id, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "destroy_entity",
            ["id"] = id
        }, requestId);

    public static JsonObject CreateEntity(long? parentId = null, string? name = null, long? requestId = null)
    {
        var obj = new JsonObject { ["type"] = "create_entity" };
        if (parentId.HasValue) obj["parentId"] = parentId.Value;
        if (!string.IsNullOrEmpty(name)) obj["name"] = name;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateGetMetrics(long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "get_metrics" }, requestId);

    public static JsonObject CreateGetContent(long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "get_content" }, requestId);

    public static JsonObject CreateReloadAsset(string path, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "reload_asset",
            ["path"] = path
        }, requestId);

    public static JsonObject CreateReloadResult(
        string path,
        string kind,
        bool ok,
        int reloadedCount,
        JsonArray? diagnostics = null,
        string? error = null,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "reload_result",
            ["path"] = path,
            ["kind"] = kind,
            ["ok"] = ok,
            ["reloadedCount"] = reloadedCount,
            ["diagnostics"] = diagnostics ?? new JsonArray()
        };
        if (!string.IsNullOrEmpty(error))
            obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    /* Phase 5 Hot Reload & Scene-State Snapshot builders */

    public static JsonObject CreateHotReloadApplied(IReadOnlyList<string> updatedTypes, double elapsedMs)
    {
        var arr = new JsonArray();
        for (int i = 0; i < updatedTypes.Count; i++)
            arr.Add((JsonNode)JsonValue.Create(updatedTypes[i])!);

        return new JsonObject
        {
            ["type"] = "hot_reload_applied",
            ["updatedTypes"] = arr,
            ["elapsedMs"] = elapsedMs
        };
    }

    public static JsonObject CreateCaptureStateSnapshot(long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "capture_state_snapshot" }, requestId);

    public static JsonObject CreateStateSnapshotResult(JsonObject snapshot, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "state_snapshot",
            ["snapshot"] = snapshot.DeepClone()
        };
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateRestoreStateSnapshot(JsonObject snapshot, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "restore_state_snapshot",
            ["snapshot"] = snapshot.DeepClone()
        };
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateStateRestoredResult(bool ok, int restoredCount, string? error = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "state_restored",
            ["ok"] = ok,
            ["restoredCount"] = restoredCount
        };
        if (!string.IsNullOrEmpty(error))
            obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    /* Phase 6 Picking, Gizmo & HIDL Scene Authoring builders */

    public static JsonObject CreatePickEntity(double x, double y, double viewportWidth, double viewportHeight, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "pick_entity",
            ["x"] = x,
            ["y"] = y,
            ["viewportWidth"] = viewportWidth,
            ["viewportHeight"] = viewportHeight
        }, requestId);

    public static JsonObject CreateEntityPickedResult(
        bool found,
        long id = 0,
        string? name = null,
        string? typeName = null,
        double worldX = 0,
        double worldY = 0,
        double worldZ = 0,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "entity_picked",
            ["found"] = found
        };
        if (found)
        {
            obj["id"] = id;
            obj["name"] = name ?? string.Empty;
            obj["entityType"] = typeName ?? string.Empty;
            obj["worldX"] = worldX;
            obj["worldY"] = worldY;
            obj["worldZ"] = worldZ;
        }
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateGetGizmoState(long id, double viewportWidth, double viewportHeight, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "get_gizmo_state",
            ["id"] = id,
            ["viewportWidth"] = viewportWidth,
            ["viewportHeight"] = viewportHeight
        }, requestId);

    public static JsonObject CreateGizmoStateResult(
        bool found,
        long id,
        bool is3D = false,
        double screenX = 0,
        double screenY = 0,
        double worldX = 0,
        double worldY = 0,
        double worldZ = 0,
        double rotation = 0,
        double scaleX = 1,
        double scaleY = 1,
        double scaleZ = 1,
        double unitsPerPixelX = 1.0,
        double unitsPerPixelY = 1.0,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "gizmo_state",
            ["found"] = found,
            ["id"] = id
        };
        if (found)
        {
            obj["is3D"] = is3D;
            obj["screenX"] = screenX;
            obj["screenY"] = screenY;
            obj["worldX"] = worldX;
            obj["worldY"] = worldY;
            obj["worldZ"] = worldZ;
            obj["rotation"] = rotation;
            obj["scaleX"] = scaleX;
            obj["scaleY"] = scaleY;
            obj["scaleZ"] = scaleZ;
            obj["unitsPerPixelX"] = unitsPerPixelX;
            obj["unitsPerPixelY"] = unitsPerPixelY;
        }
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateApplyGizmoTransform(
        long id,
        double? worldX = null,
        double? worldY = null,
        double? worldZ = null,
        double? rotation = null,
        double? scaleX = null,
        double? scaleY = null,
        double? scaleZ = null,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "apply_gizmo_transform",
            ["id"] = id
        };
        if (worldX.HasValue) obj["worldX"] = worldX.Value;
        if (worldY.HasValue) obj["worldY"] = worldY.Value;
        if (worldZ.HasValue) obj["worldZ"] = worldZ.Value;
        if (rotation.HasValue) obj["rotation"] = rotation.Value;
        if (scaleX.HasValue) obj["scaleX"] = scaleX.Value;
        if (scaleY.HasValue) obj["scaleY"] = scaleY.Value;
        if (scaleZ.HasValue) obj["scaleZ"] = scaleZ.Value;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateGizmoAppliedResult(bool ok, string? error = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "gizmo_applied",
            ["ok"] = ok
        };
        if (!string.IsNullOrEmpty(error))
            obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateSaveSceneHor(string path, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "save_scene_hor",
            ["path"] = path
        }, requestId);

    public static JsonObject CreateSceneSavedResult(bool ok, string path, int entityCount, string? error = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "scene_saved",
            ["ok"] = ok,
            ["path"] = path,
            ["entityCount"] = entityCount
        };
        if (!string.IsNullOrEmpty(error))
            obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    /* Phase 7 Skyline Debugger Ownership & Overlay builders */

    public static JsonObject CreateSelectionChanged(long id, string name, string typeName, string kind) => new()
    {
        ["type"] = "selection_changed",
        ["id"] = id,
        ["name"] = name,
        ["objectType"] = typeName,
        ["kind"] = kind
    };

    public static JsonObject CreateDebugState(bool layoutOutlines, bool physicsOutlines, int performanceOverlayDetail) => new()
    {
        ["type"] = "debug_state",
        ["layoutOutlines"] = layoutOutlines,
        ["physicsOutlines"] = physicsOutlines,
        ["performanceOverlayDetail"] = performanceOverlayDetail
    };

    public static JsonObject CreateSetDebugOverlay(string overlay, bool? enabled = null, int? detail = null, long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "set_debug_overlay",
            ["overlay"] = overlay
        };
        if (enabled.HasValue) obj["enabled"] = enabled.Value;
        if (detail.HasValue) obj["detail"] = detail.Value;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateDebugOverlayResult(
        bool ok,
        bool layoutOutlines,
        bool physicsOutlines,
        int performanceOverlayDetail,
        string? message = null,
        string? error = null,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "debug_overlay_set",
            ["ok"] = ok,
            ["layoutOutlines"] = layoutOutlines,
            ["physicsOutlines"] = physicsOutlines,
            ["performanceOverlayDetail"] = performanceOverlayDetail
        };
        if (!string.IsNullOrEmpty(message)) obj["message"] = message;
        if (!string.IsNullOrEmpty(error)) obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateSelectObject(long id, long? requestId = null) =>
        WithRequestId(new JsonObject
        {
            ["type"] = "select_object",
            ["id"] = id
        }, requestId);

    public static string[] ReadStringArray(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonArray arr || arr.Count == 0)
            return [];

        var list = new List<string>(arr.Count);
        for (int i = 0; i < arr.Count; i++)
        {
            if (arr[i] is JsonValue val && val.TryGetValue<string>(out string? s))
                list.Add(s);
        }
        return [.. list];
    }

    internal static JsonObject WithRequestId(JsonObject obj, long? requestId)
    {
        if (requestId.HasValue)
            obj["requestId"] = requestId.Value;
        return obj;
    }

    public static JsonObject CreateControl(BridgeControlAction action, double? numericValue = null, bool? boolValue = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "control",
            ["action"] = ControlActionToWire(action)
        };
        if (numericValue.HasValue)
            obj["value"] = numericValue.Value;
        else if (boolValue.HasValue)
            obj["value"] = boolValue.Value;
        return obj;
    }

    public static JsonObject CreateFocus(bool focused) => new()
    {
        ["type"] = "focus",
        ["focused"] = focused
    };

    public static JsonObject CreateInputBatch(ReadOnlySpan<InputEvent> events)
    {
        var arr = new JsonArray();
        for (int i = 0; i < events.Length; i++)
            arr.Add((JsonNode)SerializeInputEvent(events[i]));

        return new JsonObject
        {
            ["type"] = "input",
            ["events"] = arr
        };
    }

    public static JsonObject SerializeInputEvent(in InputEvent ev)
    {
        var obj = new JsonObject
        {
            ["kind"] = ev.Kind.ToString()
        };

        if (ev.Timestamp != 0) obj["timestamp"] = ev.Timestamp;

        switch (ev.Kind)
        {
            case InputEventKind.KeyDown:
            case InputEventKind.KeyUp:
                obj["key"] = ev.Key.ToString();
                if (ev.Modifiers != KeyModifiers.None) obj["modifiers"] = (int)ev.Modifiers;
                if (ev.HasModifierSnapshot) obj["hasModifierSnapshot"] = true;
                break;

            case InputEventKind.Text:
                obj["text"] = ev.Text ?? string.Empty;
                break;

            case InputEventKind.Composition:
                obj["text"] = ev.Text ?? string.Empty;
                obj["compositionCursor"] = ev.CompositionCursor;
                obj["compositionLength"] = ev.CompositionLength;
                break;

            case InputEventKind.PointerDown:
            case InputEventKind.PointerUp:
            case InputEventKind.PointerMove:
            case InputEventKind.PointerCancel:
                obj["pointerKind"] = ev.PointerKind.ToString();
                if (ev.PointerId != 0) obj["pointerId"] = ev.PointerId;
                obj["x"] = ev.Position.X;
                obj["y"] = ev.Position.Y;
                if (ev.Kind is InputEventKind.PointerDown or InputEventKind.PointerUp)
                    obj["button"] = ev.Button.ToString();
                if (ev.Modifiers != KeyModifiers.None) obj["modifiers"] = (int)ev.Modifiers;
                break;

            case InputEventKind.Scroll:
                obj["scrollX"] = ev.ScrollX;
                obj["scrollY"] = ev.ScrollY;
                if (ev.ScrollPrecise) obj["scrollPrecise"] = true;
                if (ev.ScrollByPage) obj["scrollByPage"] = true;
                if (ev.ScrollPhase != ScrollPhase.None) obj["scrollPhase"] = ev.ScrollPhase.ToString();
                break;
        }

        return obj;
    }

    public static bool TryDeserializeInputEvent(JsonObject obj, out InputEvent ev, out bool? focusChanged)
    {
        ev = default;
        focusChanged = null;

        string? kindStr = TryGetString(obj, "kind");
        if (string.IsNullOrWhiteSpace(kindStr))
            return false;

        if (kindStr.Equals("Focus", StringComparison.OrdinalIgnoreCase))
        {
            focusChanged = TryGetBool(obj, "focused", true);
            return true;
        }

        if (!Enum.TryParse<InputEventKind>(kindStr, ignoreCase: true, out var kind))
            return false;

        long timestamp = TryGetInt64(obj, "timestamp") ?? Stopwatch.GetTimestamp();
        var modifiers = (KeyModifiers)(TryGetInt32(obj, "modifiers") ?? 0);
        bool hasModifiers = TryGetBool(obj, "hasModifierSnapshot", false);

        switch (kind)
        {
            case InputEventKind.KeyDown:
            case InputEventKind.KeyUp:
                if (!TryParseKey(obj["key"], out Key key))
                    return false;
                ev = new InputEvent
                {
                    Kind = kind,
                    Timestamp = timestamp,
                    Key = key,
                    Modifiers = modifiers,
                    HasModifierSnapshot = hasModifiers
                };
                return true;

            case InputEventKind.Text:
                ev = new InputEvent
                {
                    Kind = InputEventKind.Text,
                    Timestamp = timestamp,
                    Text = TryGetString(obj, "text") ?? string.Empty
                };
                return true;

            case InputEventKind.Composition:
                ev = new InputEvent
                {
                    Kind = InputEventKind.Composition,
                    Timestamp = timestamp,
                    Text = TryGetString(obj, "text") ?? string.Empty,
                    CompositionCursor = TryGetInt32(obj, "compositionCursor") ?? 0,
                    CompositionLength = TryGetInt32(obj, "compositionLength") ?? 0
                };
                return true;

            case InputEventKind.PointerDown:
            case InputEventKind.PointerUp:
            case InputEventKind.PointerMove:
            case InputEventKind.PointerCancel:
            {
                PointerKind pointerKind = PointerKind.Mouse;
                if (TryGetString(obj, "pointerKind") is { } pk && Enum.TryParse<PointerKind>(pk, ignoreCase: true, out var parsedPk))
                    pointerKind = parsedPk;

                MouseButton button = MouseButton.Left;
                if (obj["button"] is { } btnNode)
                    TryParseMouseButton(btnNode, out button);

                float x = TryGetSingle(obj, "x") ?? 0.0f;
                float y = TryGetSingle(obj, "y") ?? 0.0f;

                ev = new InputEvent
                {
                    Kind = kind,
                    Timestamp = timestamp,
                    PointerKind = pointerKind,
                    PointerId = TryGetInt32(obj, "pointerId") ?? 0,
                    Position = new Vector2(x, y),
                    Button = button,
                    Modifiers = modifiers,
                    HasModifierSnapshot = hasModifiers
                };
                return true;
            }

            case InputEventKind.Scroll:
            {
                ScrollPhase phase = ScrollPhase.None;
                if (TryGetString(obj, "scrollPhase") is { } sp && Enum.TryParse<ScrollPhase>(sp, ignoreCase: true, out var parsedPhase))
                    phase = parsedPhase;

                ev = new InputEvent
                {
                    Kind = InputEventKind.Scroll,
                    Timestamp = timestamp,
                    ScrollX = TryGetSingle(obj, "scrollX") ?? 0.0f,
                    ScrollY = TryGetSingle(obj, "scrollY") ?? 0.0f,
                    ScrollPrecise = TryGetBool(obj, "scrollPrecise", false),
                    ScrollByPage = TryGetBool(obj, "scrollByPage", false),
                    ScrollPhase = phase
                };
                return true;
            }

            default:
                return false;
        }
    }

    public static string ControlActionToWire(BridgeControlAction action) => action switch
    {
        BridgeControlAction.Pause => "pause",
        BridgeControlAction.Resume => "resume",
        BridgeControlAction.Step => "step",
        BridgeControlAction.TimeScale => "time_scale",
        BridgeControlAction.Mute => "mute",
        BridgeControlAction.Stop => "stop",
        _ => "unknown"
    };

    public static BridgeControlAction ParseControlAction(string? action) => action?.Trim().ToLowerInvariant() switch
    {
        "pause" => BridgeControlAction.Pause,
        "resume" => BridgeControlAction.Resume,
        "step" => BridgeControlAction.Step,
        "time_scale" or "timescale" => BridgeControlAction.TimeScale,
        "mute" => BridgeControlAction.Mute,
        "stop" => BridgeControlAction.Stop,
        _ => BridgeControlAction.Unknown
    };

    private static bool TryParseKey(JsonNode? node, out Key key)
    {
        key = Key.Unknown;
        if (node is null)
            return false;

        if (node is JsonValue val)
        {
            if (val.TryGetValue<int>(out int num))
            {
                key = (Key)num;
                return Enum.IsDefined(key);
            }
            if (val.TryGetValue<string>(out string? str))
                return Enum.TryParse(str, ignoreCase: true, out key);
        }

        return false;
    }

    private static bool TryParseMouseButton(JsonNode? node, out MouseButton button)
    {
        button = MouseButton.Left;
        if (node is null)
            return false;

        if (node is JsonValue val)
        {
            if (val.TryGetValue<int>(out int num))
            {
                button = (MouseButton)num;
                return Enum.IsDefined(button);
            }
            if (val.TryGetValue<string>(out string? str))
                return Enum.TryParse(str, ignoreCase: true, out button);
        }

        return false;
    }

    /* JsonNode value helpers */

    public static string? TryGetString(JsonObject obj, string property)
    {
        if (obj.TryGetPropertyValue(property, out JsonNode? node) && node is JsonValue val && val.TryGetValue<string>(out string? s))
            return s;
        return null;
    }

    public static int? TryGetInt32(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return null;
        if (val.TryGetValue<int>(out int i)) return i;
        if (val.TryGetValue<long>(out long l)) return (int)l;
        if (val.TryGetValue<double>(out double d)) return (int)d;
        return null;
    }

    public static long? TryGetInt64(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return null;
        if (val.TryGetValue<long>(out long l)) return l;
        if (val.TryGetValue<int>(out int i)) return i;
        if (val.TryGetValue<double>(out double d)) return (long)d;
        return null;
    }

    public static float? TryGetSingle(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return null;
        if (val.TryGetValue<float>(out float f)) return f;
        if (val.TryGetValue<double>(out double d)) return (float)d;
        if (val.TryGetValue<int>(out int i)) return i;
        if (val.TryGetValue<string>(out string? s) && float.TryParse(s, CultureInfo.InvariantCulture, out float parsed)) return parsed;
        return null;
    }

    public static double? TryGetDouble(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return null;
        if (val.TryGetValue<double>(out double d)) return d;
        if (val.TryGetValue<float>(out float f)) return f;
        if (val.TryGetValue<long>(out long l)) return l;
        if (val.TryGetValue<int>(out int i)) return i;
        return null;
    }

    public static bool TryGetBool(JsonObject obj, string property, bool defaultValue)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return defaultValue;
        if (val.TryGetValue<bool>(out bool b)) return b;
        if (val.TryGetValue<int>(out int i)) return i != 0;
        return defaultValue;
    }

    public static JsonObject CreateEntityPreset(long? parentId, string preset, string? name = null, long? requestId = null)
    {
        var obj = new JsonObject { ["type"] = "create_entity_preset", ["preset"] = preset ?? "Empty" };
        if (parentId is { } pid) obj["parentId"] = pid;
        if (!string.IsNullOrEmpty(name)) obj["name"] = name;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateRenameEntity(long id, string name, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "rename_entity", ["id"] = id, ["name"] = name ?? string.Empty }, requestId);

    public static JsonObject CreateDuplicateEntity(long id, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "duplicate_entity", ["id"] = id }, requestId);

    public static JsonObject CreateReparentEntity(long id, long newParentId, int? index = null, long? requestId = null)
    {
        var obj = new JsonObject { ["type"] = "reparent_entity", ["id"] = id, ["newParentId"] = newParentId };
        if (index is { } idx) obj["index"] = idx;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateAddComponent(long entityId, string componentType, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "add_component", ["entityId"] = entityId, ["componentType"] = componentType ?? string.Empty }, requestId);

    public static JsonObject CreateRemoveComponent(long componentId, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "remove_component", ["id"] = componentId }, requestId);

    public static JsonObject CreateListComponentTypes(long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "list_component_types" }, requestId);

    public static JsonObject CreateSavePrefabHor(long entityId, string path, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "save_prefab_hor", ["id"] = entityId, ["path"] = path ?? string.Empty }, requestId);

    public static JsonObject CreateInstantiatePrefabHor(long? parentId, string path, double? worldX = null, double? worldY = null, long? requestId = null)
    {
        var obj = new JsonObject { ["type"] = "instantiate_prefab_hor", ["path"] = path ?? string.Empty };
        if (parentId is { } pid) obj["parentId"] = pid;
        if (worldX is { } wx) obj["worldX"] = wx;
        if (worldY is { } wy) obj["worldY"] = wy;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateLoadSceneHor(string path, long? requestId = null) =>
        WithRequestId(new JsonObject { ["type"] = "load_scene_hor", ["path"] = path ?? string.Empty }, requestId);

    public static JsonObject CreateSetEditorCamera(
        bool enabled,
        double? x = null,
        double? y = null,
        double? zoom = null,
        double? deltaX = null,
        double? deltaY = null,
        long? frameEntityId = null,
        bool reset = false,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "set_editor_camera",
            ["enabled"] = enabled,
            ["reset"] = reset
        };
        if (x is { } vx) obj["x"] = vx;
        if (y is { } vy) obj["y"] = vy;
        if (zoom is { } vz) obj["zoom"] = vz;
        if (deltaX is { } dx) obj["deltaX"] = dx;
        if (deltaY is { } dy) obj["deltaY"] = dy;
        if (frameEntityId is { } fid && fid > 0) obj["frameEntityId"] = fid;
        return WithRequestId(obj, requestId);
    }

    public static JsonObject CreateEditorCameraResult(
        bool ok,
        bool enabled,
        double x,
        double y,
        double zoom,
        string? error = null,
        long? requestId = null)
    {
        var obj = new JsonObject
        {
            ["type"] = "editor_camera",
            ["ok"] = ok,
            ["enabled"] = enabled,
            ["x"] = x,
            ["y"] = y,
            ["zoom"] = zoom
        };
        if (!string.IsNullOrEmpty(error)) obj["error"] = error;
        return WithRequestId(obj, requestId);
    }

    public static bool? TryGetNullableBool(JsonObject obj, string property)
    {
        if (!obj.TryGetPropertyValue(property, out JsonNode? node) || node is not JsonValue val)
            return null;
        if (val.TryGetValue<bool>(out bool b)) return b;
        if (val.TryGetValue<int>(out int i)) return i != 0;
        return null;
    }
}
