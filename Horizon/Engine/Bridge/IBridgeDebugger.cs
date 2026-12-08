using System.Text.Json.Nodes;

using Horizon.Logging;

namespace Horizon.Engine.Bridge;

/// <summary>
/// Downstream bridge transport sink implemented by <see cref="HorizonBridgeAgent"/> so an attached
/// <see cref="IBridgeDebugger"/> (such as <c>SkylineDebugger</c> in <c>Horizon.UI</c>) can forward
/// logs, runtime state, selection changes, and debug overlay updates over IPC cleanly without coupling
/// <c>Horizon.dll</c> to reflection or debugger UI.
/// </summary>
public interface IBridgeDebugSink
{
    /// <summary>Forwards a log line to Hex.</summary>
    void SendLog(LogLevel level, string message);

    /// <summary>Pushes an updated playback/scene <c>state</c> snapshot to Hex.</summary>
    void SendState();

    /// <summary>Notifies Hex when the selected entity/component/asset changes in Skyline.</summary>
    void SendSelectionChanged(long id, string name, string typeName, string kind);

    /// <summary>Notifies Hex of active debug overlay flags (<c>layoutOutlines</c>, <c>physicsOutlines</c>, <c>performanceOverlayDetail</c>).</summary>
    void SendDebugState(JsonObject debugState);

    /// <summary>Queues an arbitrary outbound protocol message to Hex.</summary>
    void SendMessage(JsonObject message);
}

/// <summary>
/// Runtime debugging service contract owned by <c>SkylineDebugger</c> (in <c>Horizon.UI</c>, Debug builds)
/// and consumed by <see cref="HorizonBridgeAgent"/> without any compile-time or AOT dependency on reflection.
/// </summary>
public interface IBridgeDebugger
{
    /// <summary>Attaches or detaches the live bridge sink (flushing buffered startup logs when attached).</summary>
    void AttachBridge(IBridgeDebugSink? sink);

    /// <summary>Current debug overlay toggles serialized as a <c>debug_state</c> payload.</summary>
    JsonObject GetDebugState();

    /// <summary>Drains queued simulation-thread mutations and returns how many executed.</summary>
    int DrainPendingMutations();

    /// <summary>Queues a mutation to execute safely on the simulation thread.</summary>
    void EnqueueMutation(Action mutation);

    /// <summary>Clears cached reflection metadata after a C# Hot Reload delta.</summary>
    void ClearCache();

    /// <summary>Builds the live <c>scene_tree</c> payload.</summary>
    JsonObject BuildSceneTree();

    /// <summary>Inspects object <paramref name="id"/> (and optional nested member/element path).</summary>
    JsonObject InspectObject(long id, string[]? path = null);

    /// <summary>Sets a member on object <paramref name="id"/> on the simulation thread.</summary>
    JsonObject ApplySetMember(long id, string[]? path, string memberName, JsonNode? value);

    /// <summary>Enables or disables an entity or component on the simulation thread.</summary>
    JsonObject SetEntityEnabled(long id, bool enabled);

    /// <summary>Creates a child entity under <paramref name="parentId"/> on the simulation thread.</summary>
    JsonObject CreateEntity(long? parentId, string? name);

    /// <summary>Destroys entity <paramref name="id"/> on the simulation thread.</summary>
    JsonObject DestroyEntity(long id);

    /// <summary>Selects object <paramref name="id"/> in the debugger and emits <c>selection_changed</c>.</summary>
    JsonObject SelectObject(long id);

    /// <summary>Builds the <c>metrics</c> frame/GPU/timing snapshot.</summary>
    JsonObject BuildMetrics();

    /// <summary>Builds the <c>content</c> GPU asset inventory snapshot.</summary>
    JsonObject BuildContent();

    /// <summary>Picks the nearest entity under viewport pixel coordinates (<paramref name="x"/>, <paramref name="y"/>).</summary>
    JsonObject PickEntity(double x, double y, double viewportWidth, double viewportHeight, long? requestId);

    /// <summary>Projects gizmo overlay state for <paramref name="id"/>.</summary>
    JsonObject GetGizmoState(long id, double viewportWidth, double viewportHeight, long? requestId);

    /// <summary>Applies gizmo transform updates on the simulation thread (calling <c>Snap()</c> in 2D).</summary>
    JsonObject ApplyGizmoTransform(
        long id,
        double? worldX,
        double? worldY,
        double? worldZ,
        double? rotation,
        double? scaleX,
        double? scaleY,
        double? scaleZ,
        long? requestId);

    /// <summary>Captures scene type, camera pose, and <c>[Inspect]</c>/edited overrides for rude-edit restore.</summary>
    JsonObject CaptureStateSnapshot();

    /// <summary>Restores a previously captured state snapshot onto the live engine.</summary>
    int RestoreStateSnapshot(JsonObject snapshot);

    /// <summary>Saves the live scene to a declarative <c>.scene.hor</c> file.</summary>
    JsonObject SaveSceneHor(string path, long? requestId);

    /// <summary>Toggles or updates a visual debug overlay (<c>layout_outlines</c>, <c>physics_outlines</c>, <c>performance_overlay</c>).</summary>
    JsonObject SetDebugOverlay(string overlay, bool? enabled, int? detail = null, long? requestId = null);

    /// <summary>Creates a preset entity ("Empty", "Sprite2D", "Camera2D", "PhysicsBody2D", "AudioSource2D", "Text2D") under <paramref name="parentId"/>.</summary>
    JsonObject CreateEntityPreset(long? parentId, string preset, string? name = null) =>
        new() { ["type"] = "entity_created", ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Renames entity <paramref name="id"/> on the simulation thread.</summary>
    JsonObject RenameEntity(long id, string name) =>
        new() { ["type"] = "entity_renamed", ["id"] = id, ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Duplicates entity <paramref name="id"/> (including components &amp; children) under the same parent.</summary>
    JsonObject DuplicateEntity(long id) =>
        new() { ["type"] = "entity_duplicated", ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Reparents (and optionally reorders) entity <paramref name="id"/> under <paramref name="newParentId"/>.</summary>
    JsonObject ReparentEntity(long id, long newParentId, int? index = null) =>
        new() { ["type"] = "entity_reparented", ["id"] = id, ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Attaches a registered component by type name to entity <paramref name="entityId"/>.</summary>
    JsonObject AddComponent(long entityId, string componentType) =>
        new() { ["type"] = "component_added", ["entityId"] = entityId, ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Removes component <paramref name="componentId"/> from its owning entity.</summary>
    JsonObject RemoveComponent(long componentId) =>
        new() { ["type"] = "component_removed", ["id"] = componentId, ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Returns the list of registered NativeAOT-safe component types available for Add Component menus.</summary>
    JsonObject ListComponentTypes() =>
        new() { ["type"] = "component_types", ["components"] = new JsonArray() };

    /// <summary>Saves entity <paramref name="entityId"/> as a reusable <c>.prefab.hor</c> asset.</summary>
    JsonObject SavePrefabHor(long entityId, string path) =>
        new() { ["type"] = "prefab_saved", ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Instantiates a <c>.prefab.hor</c> file under <paramref name="parentId"/> at an optional 2D world position.</summary>
    JsonObject InstantiatePrefabHor(long? parentId, string path, double? worldX = null, double? worldY = null) =>
        new() { ["type"] = "entity_created", ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Loads and applies a <c>.scene.hor</c> file onto the active scene.</summary>
    JsonObject LoadSceneHor(string path) =>
        new() { ["type"] = "scene_loaded", ["ok"] = false, ["error"] = "Not supported." };

    /// <summary>Controls the detached 2D Scene View editor camera (pan, zoom, frame entity, or restore game camera).</summary>
    JsonObject SetEditorCamera(
        bool enabled,
        double? x = null,
        double? y = null,
        double? zoom = null,
        double? deltaX = null,
        double? deltaY = null,
        long? frameEntityId = null,
        bool reset = false) =>
        new() { ["type"] = "editor_camera", ["ok"] = false, ["enabled"] = false, ["error"] = "Not supported." };

    bool Paused { get; set; }
    float TimeScale { get; set; }
    void Step();
}
