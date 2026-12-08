using System.Buffers;
using System.Text;
using System.Text.Json;

namespace Horizon.UI.Components;

/// <summary>
/// NativeAOT-safe serializer for <see cref="DockLayoutState"/> built directly on <see cref="Utf8JsonWriter"/> and <see cref="JsonDocument"/>.
/// </summary>
public static class DockLayoutSerializer
{
    private const int MAX_TREE_DEPTH = 64;

    /// <summary>Serializes <paramref name="state"/> into formatted JSON.</summary>
    public static string Serialize(DockLayoutState state)
    {
        ArgumentNullException.ThrowIfNull(state);

        var buffer = new ArrayBufferWriter<byte>(1024);
        using (var writer = new Utf8JsonWriter(buffer, new JsonWriterOptions { Indented = true }))
        {
            writer.WriteStartObject();
            writer.WriteNumber("version", state.Version > 0 ? state.Version : DockLayoutState.CURRENT_VERSION);

            writer.WritePropertyName("root");
            if (state.Root is null)
                writer.WriteNullValue();
            else
                WriteNode(writer, state.Root);

            writer.WriteStartArray("floating");
            foreach (DockFloatingState item in state.Floating)
            {
                if (string.IsNullOrWhiteSpace(item.PaneId))
                    continue;
                WriteFloating(writer, item);
            }
            writer.WriteEndArray();

            writer.WriteStartObject("visibility");
            foreach (var (paneId, visible) in state.Visibility)
            {
                if (!string.IsNullOrWhiteSpace(paneId))
                    writer.WriteBoolean(paneId, visible);
            }
            writer.WriteEndObject();

            writer.WriteStartObject("externalZones");
            foreach (var (paneId, zoneId) in state.ExternalZones)
            {
                if (!string.IsNullOrWhiteSpace(paneId) && !string.IsNullOrWhiteSpace(zoneId))
                    writer.WriteString(paneId, zoneId);
            }
            writer.WriteEndObject();

            writer.WriteStartObject("rememberedPlacements");
            foreach (var (paneId, placement) in state.RememberedPlacements)
            {
                if (string.IsNullOrWhiteSpace(paneId) || placement is null)
                    continue;

                writer.WritePropertyName(paneId);
                WritePlacement(writer, placement);
            }
            writer.WriteEndObject();

            writer.WriteEndObject();
        }

        return Encoding.UTF8.GetString(buffer.WrittenSpan);
    }

    /// <summary>Parses a JSON string into a <see cref="DockLayoutState"/>; returns null on malformed or corrupt input without throwing.</summary>
    public static DockLayoutState? Deserialize(string? json)
    {
        if (string.IsNullOrWhiteSpace(json))
            return null;

        try
        {
            using JsonDocument doc = JsonDocument.Parse(json);
            if (doc.RootElement.ValueKind != JsonValueKind.Object)
                return null;

            JsonElement rootObj = doc.RootElement;
            int version = ReadInt(rootObj, "version") ?? DockLayoutState.CURRENT_VERSION;
            if (version <= 0)
                return null;

            var state = new DockLayoutState { Version = version };

            if (TryGetProperty(rootObj, "root", out JsonElement rootNodeEl) && rootNodeEl.ValueKind == JsonValueKind.Object)
                state.Root = ReadNode(rootNodeEl, 0);

            if (TryGetProperty(rootObj, "floating", out JsonElement floatingEl) && floatingEl.ValueKind == JsonValueKind.Array)
            {
                foreach (JsonElement item in floatingEl.EnumerateArray())
                {
                    if (ReadFloating(item) is { } floating)
                        state.Floating.Add(floating);
                }
            }

            if (TryGetProperty(rootObj, "visibility", out JsonElement visEl) && visEl.ValueKind == JsonValueKind.Object)
            {
                foreach (JsonProperty prop in visEl.EnumerateObject())
                {
                    if (prop.Value.ValueKind is JsonValueKind.True or JsonValueKind.False && !string.IsNullOrWhiteSpace(prop.Name))
                        state.Visibility[prop.Name] = prop.Value.GetBoolean();
                }
            }

            if (TryGetProperty(rootObj, "externalZones", out JsonElement extEl) && extEl.ValueKind == JsonValueKind.Object)
            {
                foreach (JsonProperty prop in extEl.EnumerateObject())
                {
                    if (prop.Value.ValueKind == JsonValueKind.String && !string.IsNullOrWhiteSpace(prop.Name) && prop.Value.GetString() is { Length: > 0 } zoneId)
                        state.ExternalZones[prop.Name] = zoneId;
                }
            }

            if (TryGetProperty(rootObj, "rememberedPlacements", out JsonElement placementsEl) && placementsEl.ValueKind == JsonValueKind.Object)
            {
                foreach (JsonProperty prop in placementsEl.EnumerateObject())
                {
                    if (!string.IsNullOrWhiteSpace(prop.Name) && ReadPlacement(prop.Value) is { } placement)
                        state.RememberedPlacements[prop.Name] = placement;
                }
            }

            return state;
        }
        catch
        {
            return null;
        }
    }

    /// <summary>Atomically writes <paramref name="state"/> to <paramref name="path"/> using a temporary file and overwrite move.</summary>
    public static void SaveToFile(string path, DockLayoutState state)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        ArgumentNullException.ThrowIfNull(state);

        string json = Serialize(state);
        string? directory = Path.GetDirectoryName(Path.GetFullPath(path));
        if (!string.IsNullOrEmpty(directory))
            Directory.CreateDirectory(directory);

        string tempPath = $"{path}.{Guid.NewGuid():N}.tmp";
        try
        {
            File.WriteAllText(tempPath, json, Encoding.UTF8);
            File.Move(tempPath, path, overwrite: true);
        }
        catch
        {
            try
            {
                if (File.Exists(tempPath))
                    File.Delete(tempPath);
            }
            catch
            {
                // Ignore cleanup failure when preserving original write error.
            }

            throw;
        }
    }

    /// <summary>Loads and parses a <see cref="DockLayoutState"/> from <paramref name="path"/>; returns null when missing or corrupt.</summary>
    public static DockLayoutState? LoadFromFile(string path)
    {
        if (string.IsNullOrWhiteSpace(path))
            return null;

        try
        {
            if (!File.Exists(path))
                return null;

            string json = File.ReadAllText(path, Encoding.UTF8);
            return Deserialize(json);
        }
        catch
        {
            return null;
        }
    }

    private static void WriteNode(Utf8JsonWriter writer, DockLayoutNode node)
    {
        switch (node)
        {
            case DockSplitNode split:
                writer.WriteStartObject();
                writer.WriteString("type", "split");
                writer.WriteString("orientation", split.Orientation == DockSplitOrientation.Vertical ? "vertical" : "horizontal");
                writer.WriteNumber("ratio", ClampFinite(split.Ratio, 0.5f));
                writer.WritePropertyName("first");
                WriteNode(writer, split.First);
                writer.WritePropertyName("second");
                WriteNode(writer, split.Second);
                writer.WriteEndObject();
                break;

            case DockTabGroupNode tabs:
                writer.WriteStartObject();
                writer.WriteString("type", "tabs");
                writer.WriteBoolean("isCenterSlot", tabs.IsCenterSlot);
                if (!string.IsNullOrWhiteSpace(tabs.ActivePaneId))
                    writer.WriteString("activePaneId", tabs.ActivePaneId);
                writer.WriteStartArray("paneIds");
                foreach (string paneId in tabs.PaneIds)
                {
                    if (!string.IsNullOrWhiteSpace(paneId))
                        writer.WriteStringValue(paneId);
                }
                writer.WriteEndArray();
                writer.WriteEndObject();
                break;
        }
    }

    private static void WriteFloating(Utf8JsonWriter writer, DockFloatingState item)
    {
        writer.WriteStartObject();
        writer.WriteString("paneId", item.PaneId);
        writer.WriteNumber("x", FiniteOr(item.X, 0.0f));
        writer.WriteNumber("y", FiniteOr(item.Y, 0.0f));
        writer.WriteNumber("width", FiniteOr(item.Width, 340.0f));
        writer.WriteNumber("height", FiniteOr(item.Height, 260.0f));
        writer.WriteEndObject();
    }

    private static void WritePlacement(Utf8JsonWriter writer, DockSavedPlacement placement)
    {
        writer.WriteStartObject();
        writer.WriteString("side", placement.Side.ToString().ToLowerInvariant());
        if (!string.IsNullOrWhiteSpace(placement.AnchorPaneId))
            writer.WriteString("anchorPaneId", placement.AnchorPaneId);
        if (placement.AnchorSubtreePaneIds is { Count: > 0 })
        {
            writer.WriteStartArray("anchorSubtreePaneIds");
            foreach (string id in placement.AnchorSubtreePaneIds)
            {
                if (!string.IsNullOrWhiteSpace(id))
                    writer.WriteStringValue(id);
            }
            writer.WriteEndArray();
        }
        if (placement.AnchorTargetIsCenter)
            writer.WriteBoolean("anchorTargetIsCenter", true);
        if (placement.TabIndex >= 0)
            writer.WriteNumber("tabIndex", placement.TabIndex);
        writer.WriteNumber("ratio", ClampFinite(placement.Ratio, 0.22f));
        if (placement.TabGroupPaneIds is { Count: > 0 })
        {
            writer.WriteStartArray("tabGroupPaneIds");
            foreach (string id in placement.TabGroupPaneIds)
            {
                if (!string.IsNullOrWhiteSpace(id))
                    writer.WriteStringValue(id);
            }
            writer.WriteEndArray();
        }
        if (placement.FloatingBounds is { } floating)
        {
            writer.WritePropertyName("floatingBounds");
            WriteFloating(writer, floating);
        }
        if (!string.IsNullOrWhiteSpace(placement.ExternalZoneId))
            writer.WriteString("externalZoneId", placement.ExternalZoneId);
        writer.WriteEndObject();
    }

    private static DockLayoutNode? ReadNode(JsonElement element, int depth)
    {
        if (depth >= MAX_TREE_DEPTH || element.ValueKind != JsonValueKind.Object)
            return null;

        string? type = ReadString(element, "type");
        if (string.Equals(type, "split", StringComparison.OrdinalIgnoreCase))
        {
            if (!TryGetProperty(element, "first", out JsonElement firstEl) || !TryGetProperty(element, "second", out JsonElement secondEl))
                return null;

            DockLayoutNode? first = ReadNode(firstEl, depth + 1);
            DockLayoutNode? second = ReadNode(secondEl, depth + 1);
            if (first is null && second is null)
                return null;
            if (first is null)
                return second;
            if (second is null)
                return first;

            string? orientStr = ReadString(element, "orientation");
            DockSplitOrientation orientation = string.Equals(orientStr, "vertical", StringComparison.OrdinalIgnoreCase)
                ? DockSplitOrientation.Vertical
                : DockSplitOrientation.Horizontal;

            float ratio = ClampFinite(ReadFloat(element, "ratio") ?? 0.5f, 0.5f);
            return new DockSplitNode
            {
                Orientation = orientation,
                Ratio = ratio,
                First = first,
                Second = second
            };
        }

        if (string.Equals(type, "tabs", StringComparison.OrdinalIgnoreCase) || TryGetProperty(element, "paneIds", out _))
        {
            var group = new DockTabGroupNode
            {
                IsCenterSlot = ReadBool(element, "isCenterSlot") ?? false,
                ActivePaneId = ReadString(element, "activePaneId")
            };

            if (TryGetProperty(element, "paneIds", out JsonElement idsEl) && idsEl.ValueKind == JsonValueKind.Array)
            {
                foreach (JsonElement idEl in idsEl.EnumerateArray())
                {
                    if (idEl.ValueKind == JsonValueKind.String && idEl.GetString() is { Length: > 0 } paneId)
                        group.PaneIds.Add(paneId);
                }
            }

            return group;
        }

        return null;
    }

    private static DockFloatingState? ReadFloating(JsonElement element)
    {
        if (element.ValueKind != JsonValueKind.Object)
            return null;

        string? paneId = ReadString(element, "paneId");
        if (string.IsNullOrWhiteSpace(paneId))
            return null;

        return new DockFloatingState
        {
            PaneId = paneId,
            X = FiniteOr(ReadFloat(element, "x") ?? 0.0f, 0.0f),
            Y = FiniteOr(ReadFloat(element, "y") ?? 0.0f, 0.0f),
            Width = FiniteOr(ReadFloat(element, "width") ?? 340.0f, 340.0f),
            Height = FiniteOr(ReadFloat(element, "height") ?? 260.0f, 260.0f)
        };
    }

    private static DockSavedPlacement? ReadPlacement(JsonElement element)
    {
        if (element.ValueKind != JsonValueKind.Object)
            return null;

        string? sideText = ReadString(element, "side");
        DockSide side = ParseSide(sideText);
        var placement = new DockSavedPlacement
        {
            Side = side,
            AnchorPaneId = ReadString(element, "anchorPaneId"),
            AnchorTargetIsCenter = ReadBool(element, "anchorTargetIsCenter") ?? false,
            TabIndex = ReadInt(element, "tabIndex") ?? -1,
            Ratio = ClampFinite(ReadFloat(element, "ratio") ?? 0.22f, 0.22f),
            ExternalZoneId = ReadString(element, "externalZoneId")
        };

        if (TryGetProperty(element, "anchorSubtreePaneIds", out JsonElement subtreeEl) && subtreeEl.ValueKind == JsonValueKind.Array)
        {
            placement.AnchorSubtreePaneIds = [];
            foreach (JsonElement idEl in subtreeEl.EnumerateArray())
            {
                if (idEl.ValueKind == JsonValueKind.String && idEl.GetString() is { Length: > 0 } id)
                    placement.AnchorSubtreePaneIds.Add(id);
            }
        }

        if (TryGetProperty(element, "tabGroupPaneIds", out JsonElement idsEl) && idsEl.ValueKind == JsonValueKind.Array)
        {
            placement.TabGroupPaneIds = [];
            foreach (JsonElement idEl in idsEl.EnumerateArray())
            {
                if (idEl.ValueKind == JsonValueKind.String && idEl.GetString() is { Length: > 0 } id)
                    placement.TabGroupPaneIds.Add(id);
            }
        }

        if (TryGetProperty(element, "floatingBounds", out JsonElement floatEl) && ReadFloating(floatEl) is { } floating)
            placement.FloatingBounds = floating;

        return placement;
    }

    private static DockSide ParseSide(string? value)
    {
        if (string.IsNullOrWhiteSpace(value))
            return DockSide.Left;

        if (value.Equals("left", StringComparison.OrdinalIgnoreCase)) return DockSide.Left;
        if (value.Equals("right", StringComparison.OrdinalIgnoreCase)) return DockSide.Right;
        if (value.Equals("top", StringComparison.OrdinalIgnoreCase)) return DockSide.Top;
        if (value.Equals("bottom", StringComparison.OrdinalIgnoreCase)) return DockSide.Bottom;
        if (value.Equals("center", StringComparison.OrdinalIgnoreCase)) return DockSide.Center;
        if (value.Equals("float", StringComparison.OrdinalIgnoreCase)) return DockSide.Float;
        return DockSide.Left;
    }

    private static bool TryGetProperty(JsonElement obj, string camelName, out JsonElement value)
    {
        if (obj.TryGetProperty(camelName, out value))
            return true;

        foreach (JsonProperty prop in obj.EnumerateObject())
        {
            if (prop.Name.Equals(camelName, StringComparison.OrdinalIgnoreCase))
            {
                value = prop.Value;
                return true;
            }
        }

        value = default;
        return false;
    }

    private static string? ReadString(JsonElement obj, string name) =>
        TryGetProperty(obj, name, out JsonElement el) && el.ValueKind == JsonValueKind.String ? el.GetString() : null;

    private static bool? ReadBool(JsonElement obj, string name) =>
        TryGetProperty(obj, name, out JsonElement el) && el.ValueKind is JsonValueKind.True or JsonValueKind.False ? el.GetBoolean() : null;

    private static int? ReadInt(JsonElement obj, string name) =>
        TryGetProperty(obj, name, out JsonElement el) && el.ValueKind == JsonValueKind.Number && el.TryGetInt32(out int v) ? v : null;

    private static float? ReadFloat(JsonElement obj, string name) =>
        TryGetProperty(obj, name, out JsonElement el) && el.ValueKind == JsonValueKind.Number && el.TryGetSingle(out float v) ? v : null;

    private static float FiniteOr(float value, float fallback) => float.IsFinite(value) ? value : fallback;

    private static float ClampFinite(float value, float fallback) =>
        float.IsFinite(value) ? Math.Clamp(value, 0.05f, 0.95f) : fallback;
}
