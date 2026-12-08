using System.Collections;
using System.Collections.Concurrent;
using System.Diagnostics.CodeAnalysis;
using System.Drawing;
using System.Globalization;
using System.Numerics;
using System.Runtime.CompilerServices;
using System.Text.Json;
using System.Text.Json.Nodes;

using Horizon.Content;
using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Core.Threading;
using Horizon.Engine.Bridge;
using Horizon.Engine.Components;
using Horizon.Graphics;
using Horizon.Logging;

namespace Horizon.Engine.Debugging;

/// <summary>
/// Full runtime debugging backend owned by <see cref="SkylineDebugger"/> (compiled only in Debug builds inside
/// <c>Horizon.UI/Engine/Debugging/</c>). Owns object IDs, reflection inspection via <see cref="Inspectable"/>,
/// scene tree serialization, simulation-thread mutation queueing, metrics/content inventories, viewport picking,
/// gizmo transforms, state snapshots, `.scene.hor` saving, and early log buffering for <see cref="HorizonBridgeAgent"/>.
/// </summary>
#pragma warning disable IL2070, IL2075, IL2026, IL2067, IL2072
public sealed class SkylineBridgeService : IBridgeDebugger
{
    private const int MAX_COLLECTION_ITEMS = 64;
    private const int MAX_LOG_RING = 500;

    private sealed class BoxedId(long id, bool wasAttached)
    {
        public readonly long Id = id;
        public bool WasAttached = wasAttached;
    }

    private sealed class BridgeSpawnedEntity : Entity
    {
        public BridgeSpawnedEntity(string name) => Name = name;
    }

    private readonly record struct BufferedLog(LogLevel Level, string Message);
    private readonly record struct PathFrame(object Container, InspectedMember? Member, int? ElementIndex);

    private readonly Func<Entity?> rootProvider;
    private readonly Func<SceneManager?> sceneManagerProvider;
    private readonly Func<ObjectManager?> objectManagerProvider;
    private readonly Func<GameEngine?> engineProvider;
    private readonly SkylineDebugger? ownerDebugger;

    private readonly ConditionalWeakTable<object, BoxedId> idsByObject = new();
    private readonly Dictionary<long, WeakReference<object>> objectsById = [];
    private readonly HashSet<long> expiredIds = [];
    private readonly ConditionalWeakTable<object, HashSet<string>> trackedOverrideMembers = new();
    private readonly Lock registryLock = new();
    private readonly ConcurrentQueue<Action> pendingMutations = new();

    private readonly Lock logLock = new();
    private readonly Queue<BufferedLog> logRing = new(MAX_LOG_RING);

    private volatile IBridgeDebugSink? bridgeSink;
    private bool standaloneLogSubscribed;
    private long nextId;
    private int lookupCounter;

    /// <summary>Creates a service backed by a live <see cref="SkylineDebugger"/>.</summary>
    internal SkylineBridgeService(SkylineDebugger owner)
    {
        ArgumentNullException.ThrowIfNull(owner);
        ownerDebugger = owner;
        rootProvider = () => owner.OwnerEngine ?? GameEngine.Instance;
        engineProvider = () => owner.OwnerEngine ?? GameEngine.Instance;
        sceneManagerProvider = () => (owner.OwnerEngine ?? GameEngine.Instance)?.SceneManager;
        objectManagerProvider = () => (owner.OwnerEngine ?? GameEngine.Instance)?.ObjectManager;
    }

    /// <summary>Creates a standalone service bound to a root <see cref="Entity"/> for deterministic unit tests.</summary>
    public SkylineBridgeService(Entity root, SceneManager? scenes = null, ObjectManager? objects = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        rootProvider = () => root;
        engineProvider = () => root as GameEngine;
        sceneManagerProvider = () => scenes ?? (root as GameEngine)?.SceneManager;
        objectManagerProvider = () => objects ?? (root as GameEngine)?.ObjectManager;
    }

    /// <summary>Whether a bridge sink (Hex) is currently connected.</summary>
    public bool IsBridged => bridgeSink is not null;

    /// <summary>Number of pending simulation-thread mutations queued.</summary>
    public int PendingMutationCount => pendingMutations.Count;

    public bool Paused
    {
        get => sceneManagerProvider()?.Paused ?? false;
        set
        {
            if (sceneManagerProvider() is { } sm)
                sm.Paused = value;
        }
    }

    public float TimeScale
    {
        get => sceneManagerProvider()?.TimeScale ?? 1.0f;
        set
        {
            if (sceneManagerProvider() is { } sm)
                sm.TimeScale = value;
        }
    }

    public void Step()
    {
        if (sceneManagerProvider() is { } sm)
        {
            sm.Paused = true;
            sm.Step();
        }
        if (engineProvider() is { } engine && engine.WindowManager.IsRunning)
            engine.WindowManager.RequestFrames();
    }

    public void AttachBridge(IBridgeDebugSink? sink)
    {
        bridgeSink = sink;
        if (ownerDebugger is not null)
        {
            ownerDebugger.OnBridgeAttachmentChanged(sink);
        }
        else if (sink is not null)
        {
            if (!standaloneLogSubscribed)
            {
                Log.Written += RecordLog;
                standaloneLogSubscribed = true;
            }
        }
        else if (standaloneLogSubscribed)
        {
            Log.Written -= RecordLog;
            standaloneLogSubscribed = false;
        }

        if (sink is null)
            return;

        BufferedLog[] startupSnapshot;
        lock (logLock)
        {
            startupSnapshot = [.. logRing];
        }

        for (int i = 0; i < startupSnapshot.Length; i++)
            sink.SendLog(startupSnapshot[i].Level, startupSnapshot[i].Message);
    }

    /// <summary>Records a log message into the bounded 500-entry ring buffer and forwards immediately if bridged.</summary>
    public void RecordLog(LogLevel level, string message)
    {
        lock (logLock)
        {
            if (logRing.Count >= MAX_LOG_RING)
                logRing.Dequeue();
            logRing.Enqueue(new BufferedLog(level, message));
        }

        bridgeSink?.SendLog(level, message);
    }

    /// <summary>Returns buffered startup/recent log entries for testing or local inspection.</summary>
    internal IReadOnlyList<(LogLevel Level, string Message)> GetBufferedLogs()
    {
        lock (logLock)
            return [.. logRing.Select(static x => (x.Level, x.Message))];
    }

    public JsonObject GetDebugState() =>
        ownerDebugger is not null
            ? ownerDebugger.BuildDebugStateJson()
            : HorizonBridgeProtocol.CreateDebugState(false, false, 0);

    public JsonObject SetDebugOverlay(string overlay, bool? enabled, int? detail = null, long? requestId = null)
    {
        if (ownerDebugger is not null)
            return ownerDebugger.ApplyBridgeDebugOverlay(overlay, enabled, detail, requestId);

        return HorizonBridgeProtocol.CreateDebugOverlayResult(
            ok: false,
            layoutOutlines: false,
            physicsOutlines: false,
            performanceOverlayDetail: 0,
            error: "No SkylineDebugger host attached for debug overlays.",
            requestId: requestId);
    }

    public void ClearCache() => Inspectable.ClearCache();

    /* Weak Object Registry */

    public long GetOrAssignId(object obj)
    {
        ArgumentNullException.ThrowIfNull(obj);

        lock (registryLock)
        {
            bool attachedNow = IsCurrentlyAttached(obj);
            if (idsByObject.TryGetValue(obj, out BoxedId? existing))
            {
                if (attachedNow)
                    existing.WasAttached = true;
                return existing.Id;
            }

            long id = Interlocked.Increment(ref nextId);
            var boxed = new BoxedId(id, attachedNow);
            idsByObject.Add(obj, boxed);
            objectsById[id] = new WeakReference<object>(obj);

            if ((++lookupCounter & 0xFF) == 0)
                PruneDeadEntriesLocked();

            return id;
        }
    }

    public bool TryResolve(long id, [NotNullWhen(true)] out object? obj) =>
        TryResolveWithReason(id, out obj, out _);

    private bool TryResolveWithReason(long id, [NotNullWhen(true)] out object? obj, out string error)
    {
        obj = null;
        if (id <= 0)
        {
            error = $"Object ID {id} does not exist.";
            return false;
        }

        lock (registryLock)
        {
            if (!objectsById.TryGetValue(id, out WeakReference<object>? weak))
            {
                error = expiredIds.Contains(id)
                    ? $"Object ID {id} is no longer alive."
                    : $"Object ID {id} does not exist.";
                return false;
            }

            if (!weak.TryGetTarget(out object? target))
            {
                objectsById.Remove(id);
                expiredIds.Add(id);
                error = $"Object ID {id} is no longer alive.";
                return false;
            }

            idsByObject.TryGetValue(target, out BoxedId? boxed);
            if (!IsObjectAliveLocked(target, boxed))
            {
                expiredIds.Add(id);
                error = $"Object ID {id} is no longer alive.";
                return false;
            }

            obj = target;
            error = string.Empty;
            return true;
        }
    }

    private static bool IsCurrentlyAttached(object obj) => obj switch
    {
        Entity e => e.Parent is not null || e is Scene,
        GameComponent gc => gc.Parent is not null,
        _ => false
    };

    private bool IsObjectAliveLocked(object target, BoxedId? meta)
    {
        if (target is Entity ent)
            return IsEntityLiveInHierarchy(ent, meta);

        if (target is GameComponent gc)
        {
            Entity? owner = gc.Parent;
            if (owner is null)
                return meta is not { WasAttached: true };

            if (meta is not null)
                meta.WasAttached = true;

            if (owner.IsDisposed || !ContainsReference(owner.Components, gc))
                return false;

            idsByObject.TryGetValue(owner, out BoxedId? ownerMeta);
            return IsEntityLiveInHierarchy(owner, ownerMeta);
        }

        return true;
    }

    private bool IsEntityLiveInHierarchy(Entity ent, BoxedId? meta)
    {
        if (ent.IsDisposed)
            return false;

        Entity? activeRoot = rootProvider();
        Entity? activeEngine = engineProvider();
        SceneManager? sm = sceneManagerProvider();

        Entity? cur = ent;
        while (cur is not null)
        {
            if (cur.IsDisposed)
                return false;

            if (cur is Scene sc)
            {
                if (meta is not null)
                    meta.WasAttached = true;

                if (sm is null)
                    return true;

                if (sm.CurrentInstance is null && sm.ActiveScene is null)
                    return true;

                return ReferenceEquals(sc, sm.CurrentInstance)
                    || ReferenceEquals(sc, sm.ActiveScene);
            }

            if (ReferenceEquals(cur, activeRoot) || ReferenceEquals(cur, activeEngine))
                return true;

            if (cur.Parent is { } parent)
            {
                if (meta is not null)
                    meta.WasAttached = true;

                if (parent.IsDisposed)
                    return false;

                if (parent is not SceneManager && !ContainsReference(parent.Children, cur))
                    return false;

                cur = parent;
                continue;
            }

            idsByObject.TryGetValue(cur, out BoxedId? curMeta);
            if ((meta is { WasAttached: true } || curMeta is { WasAttached: true })
                && !ReferenceEquals(cur, activeRoot)
                && !ReferenceEquals(cur, activeEngine))
            {
                return false;
            }

            break;
        }

        return true;
    }

    private static bool ContainsReference<T>(IReadOnlyList<T> items, T target) where T : class
    {
        for (int i = 0; i < items.Count; i++)
        {
            if (ReferenceEquals(items[i], target))
                return true;
        }
        return false;
    }

    private void PruneDeadEntriesLocked()
    {
        List<long>? dead = null;
        foreach (var (id, weak) in objectsById)
        {
            if (!weak.TryGetTarget(out _))
                (dead ??= []).Add(id);
        }

        if (dead is null)
            return;

        for (int i = 0; i < dead.Count; i++)
        {
            objectsById.Remove(dead[i]);
            expiredIds.Add(dead[i]);
        }
    }

    /* Simulation-Thread Mutation Queue */

    public void EnqueueMutation(Action mutation)
    {
        ArgumentNullException.ThrowIfNull(mutation);
        pendingMutations.Enqueue(mutation);
    }

    public int DrainPendingMutations()
    {
        int count = 0;
        while (pendingMutations.TryDequeue(out Action? work))
        {
            work();
            count++;
        }
        return count;
    }

    /* Scene Tree */

    public JsonObject BuildSceneTree()
    {
        Entity? root = rootProvider();
        if (root is null)
        {
            return new JsonObject
            {
                ["type"] = "scene_tree",
                ["sceneName"] = string.Empty
            };
        }

        SceneManager? sm = sceneManagerProvider();
        string sceneName = sm?.CurrentInstance?.GetType().Name
            ?? sm?.ActiveScene?.GetType().Name
            ?? string.Empty;
        return BuildEntityTree(root, sceneName);
    }

    public JsonObject BuildEntityTree(Entity root, string sceneName = "")
    {
        ArgumentNullException.ThrowIfNull(root);
        return new JsonObject
        {
            ["type"] = "scene_tree",
            ["sceneName"] = sceneName,
            ["root"] = SerializeEntityNode(root)
        };
    }

    private JsonObject SerializeEntityNode(Entity entity)
    {
        long id = GetOrAssignId(entity);
        string kind = ClassifyEntityKind(entity);

        var componentsArr = new JsonArray();
        IReadOnlyList<IGameComponent> components = entity.Components;
        for (int i = 0; i < components.Count; i++)
        {
            IGameComponent comp = components[i];
            long compId = GetOrAssignId(comp);
            string compName = comp.Name is { Length: > 0 } n ? n : Inspectable.NameOf(comp.GetType());
            componentsArr.Add((JsonNode)new JsonObject
            {
                ["id"] = compId,
                ["name"] = compName,
                ["type"] = Inspectable.NameOf(comp.GetType()),
                ["enabled"] = comp.Enabled,
                ["kind"] = "component"
            });
        }

        var childrenArr = new JsonArray();
        IReadOnlyList<Entity> children = entity.Children;
        for (int i = 0; i < children.Count; i++)
        {
            Entity child = children[i];
            if (child.IsDisposed || child is SkylineDebugger)
                continue;
            childrenArr.Add((JsonNode)SerializeEntityNode(child));
        }

        if (entity is SceneManager { CurrentInstance: { IsDisposed: false } activeScene })
            childrenArr.Add((JsonNode)SerializeEntityNode(activeScene));

        string name = entity.Name is { Length: > 0 } entityName ? entityName : Inspectable.NameOf(entity.GetType());
        return new JsonObject
        {
            ["id"] = id,
            ["name"] = name,
            ["type"] = Inspectable.NameOf(entity.GetType()),
            ["enabled"] = entity.Enabled,
            ["kind"] = kind,
            ["components"] = componentsArr,
            ["children"] = childrenArr
        };
    }

    public JsonObject SetEntityEnabled(long id, bool enabled)
    {
        bool ok = false;
        if (TryResolve(id, out object? obj))
        {
            if (obj is Entity e && !e.IsDisposed)
            {
                e.Enabled = enabled;
                ok = true;
            }
            else if (obj is IGameComponent c)
            {
                c.Enabled = enabled;
                ok = true;
            }
        }

        return new JsonObject
        {
            ["type"] = "entity_enabled",
            ["id"] = id,
            ["enabled"] = enabled,
            ["ok"] = ok
        };
    }

    public JsonObject CreateEntity(long? parentId, string? name)
    {
        Entity? parent = null;
        if (parentId is { } pid && TryResolve(pid, out object? pObj))
            parent = pObj as Entity;

        if (parent is not null && !parent.IsDisposed && parentId is { } resolvedParentId)
        {
            var created = new BridgeSpawnedEntity(string.IsNullOrWhiteSpace(name) ? "Entity" : name);
            parent.AddEntity(created);
            long newId = GetOrAssignId(created);
            return new JsonObject
            {
                ["type"] = "entity_created",
                ["id"] = newId,
                ["parentId"] = resolvedParentId,
                ["name"] = created.Name,
                ["ok"] = true
            };
        }

        return new JsonObject
        {
            ["type"] = "entity_created",
            ["ok"] = false,
            ["error"] = "Parent entity not found."
        };
    }

    public JsonObject DestroyEntity(long id)
    {
        bool ok = false;
        if (TryResolve(id, out object? obj) && obj is Entity entity && !entity.IsDisposed)
        {
            entity.Destroy();
            ok = true;
        }

        return new JsonObject
        {
            ["type"] = "entity_destroyed",
            ["id"] = id,
            ["ok"] = ok
        };
    }

    public JsonObject CreateEntityPreset(long? parentId, string preset, string? name = null)
    {
        Entity? parent = ResolveParentOrActiveScene(parentId);
        if (parent is null || parent.IsDisposed)
        {
            return new JsonObject
            {
                ["type"] = "entity_created",
                ["ok"] = false,
                ["error"] = "Target parent or active scene not found."
            };
        }

        Entity created = HidlTypeRegistry.CreatePreset(preset, string.IsNullOrWhiteSpace(name) ? null : name);
        parent.AddEntity(created);
        long newId = GetOrAssignId(created);
        return new JsonObject
        {
            ["type"] = "entity_created",
            ["id"] = newId,
            ["parentId"] = GetOrAssignId(parent),
            ["name"] = created.Name,
            ["ok"] = true
        };
    }

    public JsonObject RenameEntity(long id, string name)
    {
        if (string.IsNullOrWhiteSpace(name))
            return new JsonObject { ["type"] = "entity_renamed", ["id"] = id, ["ok"] = false, ["error"] = "Name cannot be empty." };

        if (TryResolve(id, out object? obj))
        {
            if (obj is Entity e && !e.IsDisposed)
            {
                e.Name = name.Trim();
                return new JsonObject { ["type"] = "entity_renamed", ["id"] = id, ["name"] = e.Name, ["ok"] = true };
            }
            if (obj is IGameComponent c)
            {
                c.Name = name.Trim();
                return new JsonObject { ["type"] = "entity_renamed", ["id"] = id, ["name"] = c.Name, ["ok"] = true };
            }
        }

        return new JsonObject { ["type"] = "entity_renamed", ["id"] = id, ["ok"] = false, ["error"] = "Target not found." };
    }

    public JsonObject DuplicateEntity(long id)
    {
        if (!TryResolve(id, out object? obj) || obj is not Entity source || source.IsDisposed || source.Parent is not { IsDisposed: false } parent)
            return new JsonObject { ["type"] = "entity_duplicated", ["ok"] = false, ["error"] = "Entity or parent not found." };

        try
        {
            string prefabCode = HidlPrefab.Serialize(source);
            HidlPrefabSpec spec = HidlPrefab.Parse(prefabCode);
            string baseName = string.IsNullOrWhiteSpace(source.Name) ? source.GetType().Name : source.Name;
            Vector2? posOverride = source.TryGetComponent(out TransformComponent2D t2)
                ? t2.Position + new Vector2(16.0f, -16.0f)
                : null;
            Entity clone = HidlPrefab.Instantiate(spec, parent, nameOverride: $"{baseName} (Copy)", positionOverride: posOverride);
            long cloneId = GetOrAssignId(clone);
            return new JsonObject
            {
                ["type"] = "entity_duplicated",
                ["id"] = cloneId,
                ["parentId"] = GetOrAssignId(parent),
                ["name"] = clone.Name,
                ["ok"] = true
            };
        }
        catch (Exception ex)
        {
            return new JsonObject { ["type"] = "entity_duplicated", ["ok"] = false, ["error"] = ex.Message };
        }
    }

    public JsonObject ReparentEntity(long id, long newParentId, int? index = null)
    {
        if (!TryResolve(id, out object? obj) || obj is not Entity entity || entity.IsDisposed)
            return new JsonObject { ["type"] = "entity_reparented", ["id"] = id, ["ok"] = false, ["error"] = "Entity not found." };
        if (!TryResolve(newParentId, out object? pObj) || pObj is not Entity newParent || newParent.IsDisposed)
            return new JsonObject { ["type"] = "entity_reparented", ["id"] = id, ["ok"] = false, ["error"] = "Target parent not found." };

        bool ok = entity.SetParent(newParent, keepWorldTransform: true);
        if (ok && index is { } idx)
            newParent.ReorderChild(entity, idx);

        return new JsonObject
        {
            ["type"] = "entity_reparented",
            ["id"] = id,
            ["parentId"] = newParentId,
            ["ok"] = ok,
            ["error"] = ok ? null : "Cannot reparent entity into itself or its descendant."
        };
    }

    public JsonObject AddComponent(long entityId, string componentType)
    {
        if (!TryResolve(entityId, out object? obj) || obj is not Entity entity || entity.IsDisposed)
            return new JsonObject { ["type"] = "component_added", ["entityId"] = entityId, ["ok"] = false, ["error"] = "Entity not found." };

        if (!HidlTypeRegistry.TryCreateComponent(componentType, out IGameComponent? comp) || comp is null)
            return new JsonObject { ["type"] = "component_added", ["entityId"] = entityId, ["ok"] = false, ["error"] = $"Unknown component type '{componentType}'." };

        entity.AddComponent(comp);
        long compId = GetOrAssignId(comp);
        return new JsonObject
        {
            ["type"] = "component_added",
            ["id"] = compId,
            ["entityId"] = entityId,
            ["name"] = comp.Name,
            ["componentType"] = Inspectable.NameOf(comp.GetType()),
            ["ok"] = true
        };
    }

    public JsonObject RemoveComponent(long componentId)
    {
        if (!TryResolve(componentId, out object? obj) || obj is not IGameComponent comp || comp.Parent is not { } owner)
            return new JsonObject { ["type"] = "component_removed", ["id"] = componentId, ["ok"] = false, ["error"] = "Component not found." };

        bool ok = owner.RemoveComponent(comp);
        if (ok && comp is IDisposable disp)
            disp.Dispose();

        return new JsonObject
        {
            ["type"] = "component_removed",
            ["id"] = componentId,
            ["ok"] = ok
        };
    }

    public JsonObject ListComponentTypes()
    {
        var arr = new JsonArray();
        RegisteredComponentInfo[] list = HidlTypeRegistry.GetRegisteredComponents();
        for (int i = 0; i < list.Length; i++)
        {
            arr.Add((JsonNode)new JsonObject
            {
                ["fullName"] = list[i].FullName,
                ["shortName"] = list[i].ShortName,
                ["category"] = list[i].Category
            });
        }

        return new JsonObject
        {
            ["type"] = "component_types",
            ["components"] = arr
        };
    }

    public JsonObject SavePrefabHor(long entityId, string path)
    {
        if (!TryResolve(entityId, out object? obj) || obj is not Entity entity || entity.IsDisposed)
            return new JsonObject { ["type"] = "prefab_saved", ["ok"] = false, ["error"] = "Entity not found." };
        if (string.IsNullOrWhiteSpace(path))
            return new JsonObject { ["type"] = "prefab_saved", ["ok"] = false, ["error"] = "Prefab path is empty." };

        try
        {
            HidlPrefab.Save(entity, path);
            return new JsonObject { ["type"] = "prefab_saved", ["ok"] = true, ["path"] = Path.GetFullPath(path) };
        }
        catch (Exception ex)
        {
            return new JsonObject { ["type"] = "prefab_saved", ["ok"] = false, ["error"] = ex.Message };
        }
    }

    public JsonObject InstantiatePrefabHor(long? parentId, string path, double? worldX = null, double? worldY = null)
    {
        Entity? parent = ResolveParentOrActiveScene(parentId);
        if (parent is null || parent.IsDisposed)
            return new JsonObject { ["type"] = "entity_created", ["ok"] = false, ["error"] = "Target parent or active scene not found." };
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            return new JsonObject { ["type"] = "entity_created", ["ok"] = false, ["error"] = $"Prefab file not found: '{path}'." };

        try
        {
            HidlPrefabSpec spec = HidlPrefab.Load(path);
            Vector2? pos = worldX.HasValue && worldY.HasValue ? new Vector2((float)worldX.Value, (float)worldY.Value) : null;
            Entity spawned = HidlPrefab.Instantiate(spec, parent, positionOverride: pos);
            long newId = GetOrAssignId(spawned);
            return new JsonObject
            {
                ["type"] = "entity_created",
                ["id"] = newId,
                ["parentId"] = GetOrAssignId(parent),
                ["name"] = spawned.Name,
                ["ok"] = true
            };
        }
        catch (Exception ex)
        {
            return new JsonObject { ["type"] = "entity_created", ["ok"] = false, ["error"] = ex.Message };
        }
    }

    public JsonObject LoadSceneHor(string path)
    {
        Scene? active = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        if (active is null || active.IsDisposed)
            return new JsonObject { ["type"] = "scene_loaded", ["ok"] = false, ["error"] = "No active scene." };
        if (string.IsNullOrWhiteSpace(path) || !File.Exists(path))
            return new JsonObject { ["type"] = "scene_loaded", ["ok"] = false, ["error"] = $"Scene file not found: '{path}'." };

        try
        {
            HidlSceneSpec spec = HidlScene.LoadInto(active, path);
            return new JsonObject
            {
                ["type"] = "scene_loaded",
                ["ok"] = true,
                ["path"] = Path.GetFullPath(path),
                ["sceneName"] = spec.Name,
                ["entityCount"] = spec.Entities.Count
            };
        }
        catch (Exception ex)
        {
            return new JsonObject { ["type"] = "scene_loaded", ["ok"] = false, ["error"] = ex.Message };
        }
    }

    private bool editorCameraActive;
    private WeakReference<Camera2D>? editorCameraTarget;
    private Vector3 savedGameCameraPosition;
    private float savedGameCameraZoom = 1.0f;

    public JsonObject SetEditorCamera(
        bool enabled,
        double? x = null,
        double? y = null,
        double? zoom = null,
        double? deltaX = null,
        double? deltaY = null,
        long? frameEntityId = null,
        bool reset = false)
    {
        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        GameEngine? engine = engineProvider();
        Camera? activeCam = scene?.ActiveCamera ?? engine?.ActiveCamera;
        if (activeCam is not Camera2D cam2D)
        {
            return HorizonBridgeProtocol.CreateEditorCameraResult(
                ok: false,
                enabled: false,
                x: activeCam?.Position.X ?? 0.0,
                y: activeCam?.Position.Y ?? 0.0,
                zoom: 1.0,
                error: "Active camera is not a Camera2D.");
        }

        if (reset || !enabled)
        {
            if (editorCameraActive && editorCameraTarget is not null && editorCameraTarget.TryGetTarget(out Camera2D? savedCam) && ReferenceEquals(savedCam, cam2D))
            {
                cam2D.Position = savedGameCameraPosition;
                cam2D.Zoom = savedGameCameraZoom;
            }
            editorCameraActive = false;
            editorCameraTarget = null;
            return HorizonBridgeProtocol.CreateEditorCameraResult(
                ok: true,
                enabled: false,
                x: cam2D.Position.X,
                y: cam2D.Position.Y,
                zoom: cam2D.Zoom);
        }

        // Capture game camera pose once on entering Scene View (or if the active Camera2D changed).
        if (!editorCameraActive || editorCameraTarget is null || !editorCameraTarget.TryGetTarget(out Camera2D? prev) || !ReferenceEquals(prev, cam2D))
        {
            savedGameCameraPosition = cam2D.Position;
            savedGameCameraZoom = cam2D.Zoom;
            editorCameraTarget = new WeakReference<Camera2D>(cam2D);
            editorCameraActive = true;
        }

        Vector3 pos = cam2D.Position;
        float targetZoom = cam2D.Zoom;

        if (frameEntityId is { } fid && fid > 0 && TryResolve(fid, out object? targetObj))
        {
            Entity? entity = targetObj as Entity ?? (targetObj as GameComponent)?.Parent;
            if (entity is not null && entity.TryGetComponent(out TransformComponent2D t2))
            {
                Vector2 wp = t2.WorldPosition;
                pos = new Vector3(wp.X, wp.Y, pos.Z);
                float extent = MathF.Max(MathF.Abs(t2.Size.X * t2.WorldScale.X), MathF.Abs(t2.Size.Y * t2.WorldScale.Y));
                if (extent > 1.0f && cam2D.ViewSize.Y > 1.0f)
                    targetZoom = Math.Clamp((extent * 2.5f) / MathF.Min(cam2D.ViewSize.X, cam2D.ViewSize.Y), 0.1f, 4.0f);
            }
        }
        else
        {
            if (x.HasValue) pos.X = (float)x.Value;
            if (y.HasValue) pos.Y = (float)y.Value;
            if (deltaX.HasValue) pos.X += (float)deltaX.Value;
            if (deltaY.HasValue) pos.Y += (float)deltaY.Value;
            if (zoom.HasValue) targetZoom = Math.Clamp((float)zoom.Value, 0.05f, 16.0f);
        }

        cam2D.Position = pos;
        cam2D.Zoom = targetZoom;

        return HorizonBridgeProtocol.CreateEditorCameraResult(
            ok: true,
            enabled: true,
            x: cam2D.Position.X,
            y: cam2D.Position.Y,
            zoom: cam2D.Zoom);
    }

    private Entity? ResolveParentOrActiveScene(long? parentId)
    {
        if (parentId is { } pid && pid > 0 && TryResolve(pid, out object? pObj) && pObj is Entity explicitParent)
            return explicitParent;

        SceneManager? sm = sceneManagerProvider();
        return sm?.CurrentInstance ?? sm?.ActiveScene ?? rootProvider();
    }

    public JsonObject SelectObject(long id)
    {
        if (!TryResolveWithReason(id, out object? obj, out string resolveError))
        {
            return new JsonObject
            {
                ["type"] = "object_selected",
                ["id"] = id,
                ["ok"] = false,
                ["error"] = resolveError
            };
        }

        if (ownerDebugger is not null)
            ownerDebugger.Select(obj, reveal: false);
        else
            NotifySelection(obj);

        return new JsonObject
        {
            ["type"] = "object_selected",
            ["id"] = id,
            ["ok"] = true
        };
    }

    internal void NotifyDebugStateChanged() =>
        bridgeSink?.SendDebugState(GetDebugState());

    internal void NotifySelection(object? target)
    {
        if (target is null || bridgeSink is null)
            return;

        long id = GetOrAssignId(target);
        string name = DescribeObject(target, null);
        string typeName = Inspectable.NameOf(target.GetType());
        string kind = target switch
        {
            Entity e => ClassifyEntityKind(e),
            IGameComponent => "component",
            GpuResource => "resource",
            _ => "object"
        };

        bridgeSink.SendSelectionChanged(id, name, typeName, kind);
    }

    private static string ClassifyEntityKind(Entity entity) => entity switch
    {
        GameEngine => "engine",
        Scene => "scene",
        SceneManager => "scene_manager",
        _ => "entity"
    };

    /* Object Inspection & Mutation */

    public JsonObject InspectObject(long id, string[]? path = null) =>
        InspectObject(id, (IReadOnlyList<string>?)path);

    public JsonObject InspectObject(long id, IReadOnlyList<string>? path)
    {
        if (!TryResolveWithReason(id, out object? root, out string resolveError))
        {
            return new JsonObject
            {
                ["type"] = "object_inspected",
                ["id"] = id,
                ["found"] = false,
                ["error"] = resolveError,
                ["members"] = new JsonArray()
            };
        }

        if (!TryWalkPath(root, path, out object? target, out _, out string? walkError))
        {
            return new JsonObject
            {
                ["type"] = "object_inspected",
                ["id"] = id,
                ["found"] = false,
                ["error"] = walkError ?? "Invalid inspection path.",
                ["members"] = new JsonArray()
            };
        }

        Type targetType = target!.GetType();
        string typeName = Inspectable.NameOf(targetType);
        string ns = targetType.Namespace ?? string.Empty;
        string displayName = DescribeObject(target, path);
        var membersArr = new JsonArray();

        if (target is IEnumerable enumerable && target is not string)
        {
            int index = 0;
            foreach (object? item in enumerable)
            {
                if (index >= MAX_COLLECTION_ITEMS)
                    break;
                string itemName = $"[{index}]";
                Type itemType = item?.GetType() ?? typeof(object);
                membersArr.Add((JsonNode)BuildMemberJson(
                    itemName,
                    typeName,
                    itemType,
                    item,
                    writable: target is IList list && !list.IsReadOnly && IsSimpleWritableType(itemType),
                    hint: null));
                index++;
            }
        }
        else
        {
            IReadOnlyList<InspectedMember> members = Inspectable.MembersOf(targetType);
            for (int i = 0; i < members.Count; i++)
            {
                InspectedMember m = members[i];
                object? val;
                try
                {
                    val = m.Get(target);
                }
                catch
                {
                    continue;
                }

                membersArr.Add((JsonNode)BuildMemberJson(
                    m.Name,
                    Inspectable.NameOf(m.DeclaredBy),
                    m.Type,
                    val,
                    m.CanWrite,
                    m.Hint));
            }
        }

        var pathArr = new JsonArray();
        if (path is not null)
        {
            for (int i = 0; i < path.Count; i++)
                pathArr.Add((JsonNode)JsonValue.Create(path[i])!);
        }

        return new JsonObject
        {
            ["type"] = "object_inspected",
            ["found"] = true,
            ["id"] = id,
            ["name"] = displayName,
            ["objectType"] = typeName,
            ["namespace"] = ns,
            ["path"] = pathArr,
            ["members"] = membersArr
        };
    }

    public JsonObject ApplySetMember(long id, string[]? path, string memberName, JsonNode? valueNode) =>
        ApplySetMember(id, (IReadOnlyList<string>?)path, memberName, valueNode);

    public JsonObject ApplySetMember(long id, IReadOnlyList<string>? path, string memberName, JsonNode? valueNode)
    {
        if (!TryResolveWithReason(id, out object? root, out string resolveError))
            return CreateMemberSetResult(id, memberName, false, resolveError, null);

        if (string.IsNullOrWhiteSpace(memberName))
            return CreateMemberSetResult(id, memberName ?? string.Empty, false, "Member name is required.", null);

        if (!TryWalkPath(root, path, out object? target, out List<PathFrame> chain, out string? walkError))
            return CreateMemberSetResult(id, memberName, false, walkError ?? "Invalid path.", null);

        if (TryParseIndexSegment(memberName, out int elementIndex))
        {
            if (target is not IList list || list.IsReadOnly)
                return CreateMemberSetResult(id, memberName, false, "Target collection is read-only.", null);
            if (elementIndex < 0 || elementIndex >= list.Count)
                return CreateMemberSetResult(id, memberName, false, $"Index {elementIndex} out of range.", null);

            object? currentElem = list[elementIndex];
            Type elemType = currentElem?.GetType() ?? typeof(object);
            if (!TryConvertJsonValue(valueNode, elemType, out object? converted, out string? convError, hint: null, currentValue: currentElem))
                return CreateMemberSetResult(id, memberName, false, convError ?? "Failed to convert value.", null);

            list[elementIndex] = converted;
            WriteBackStructs(chain, target);
            return CreateMemberSetResult(id, memberName, true, null, SerializeValue(converted, elemType, null));
        }

        InspectedMember? found = FindMember(target!.GetType(), memberName);
        if (found is null)
            return CreateMemberSetResult(id, memberName, false, $"Member '{memberName}' not found on {Inspectable.NameOf(target.GetType())}.", null);
        if (!found.CanWrite)
            return CreateMemberSetResult(id, memberName, false, $"Member '{memberName}' is read-only.", null);

        object? currentVal = null;
        try { currentVal = found.Get(target); }
        catch { }

        if (!TryConvertJsonValue(valueNode, found.Type, out object? newVal, out string? err, hint: found.Hint, currentValue: currentVal))
            return CreateMemberSetResult(id, memberName, false, err ?? $"Cannot convert value to {Inspectable.NameOf(found.Type)}.", null);

        try
        {
            found.Set!(target, newVal);
            WriteBackStructs(chain, target);
            RecordOverride(root, path, memberName);
            object? updated = found.Get(target);
            bool deferred = !ValuesApproximatelyEqual(newVal, currentVal)
                && ValuesApproximatelyEqual(updated, currentVal)
                && !ValuesApproximatelyEqual(updated, newVal);
            return CreateMemberSetResult(id, memberName, true, null, SerializeValue(updated, found.Type, found.Hint), deferred);
        }
        catch (Exception ex)
        {
            return CreateMemberSetResult(id, memberName, false, ex.InnerException?.Message ?? ex.Message, null);
        }
    }

    private static bool ValuesApproximatelyEqual(object? a, object? b)
    {
        if (ReferenceEquals(a, b))
            return true;
        if (a is null || b is null)
            return false;
        if (a is float fa && b is float fb)
            return MathF.Abs(fa - fb) <= 1e-5f;
        if (a is double da && b is double db)
            return Math.Abs(da - db) <= 1e-7;
        if (a is Vector2 v2a && b is Vector2 v2b)
            return Vector2.DistanceSquared(v2a, v2b) <= 1e-9f;
        if (a is Vector3 v3a && b is Vector3 v3b)
            return Vector3.DistanceSquared(v3a, v3b) <= 1e-9f;
        if (a is Vector4 v4a && b is Vector4 v4b)
            return Vector4.DistanceSquared(v4a, v4b) <= 1e-9f;
        return Equals(a, b);
    }

    private static JsonObject CreateMemberSetResult(long id, string member, bool ok, string? error, JsonNode? value, bool deferred = false)
    {
        var obj = new JsonObject
        {
            ["type"] = "member_set",
            ["id"] = id,
            ["member"] = member,
            ["ok"] = ok
        };
        if (deferred) obj["deferred"] = true;
        if (error is not null) obj["error"] = error;
        if (value is not null) obj["value"] = value;
        return obj;
    }

    /* Metrics & Content */

    public JsonObject BuildMetrics()
    {
        if (engineProvider() is not { } engine)
        {
            return new JsonObject
            {
                ["type"] = "metrics",
                ["paused"] = Paused,
                ["timeScale"] = TimeScale,
                ["gpuScopes"] = new JsonArray()
            };
        }

        WindowManager window = engine.WindowManager;
        LoopStatistics? render = FindLoop(window.Loops, "Render");
        LoopStatistics? simulation = FindLoop(window.Loops, "Simulation");
        LoopStatistics? logic = FindLoop(window.Loops, "Logic");
        LoopStatistics? physics = FindLoop(window.Loops, "Physics");

        var scopesArr = new JsonArray();
        int textures = engine.ObjectManager.Textures.OwnedAssets.Count;
        int renderTargets = engine.ObjectManager.RenderTargets.OwnedAssets.Count;
        int shaders = engine.ObjectManager.Shaders.OwnedAssets.Count;
        int buffers = engine.ObjectManager.Buffers.OwnedAssets.Count;

        double gpuFrameMs = 0.0;
        long memInUse = 0;
        int memBlocks = 0;
        int drawCalls = 0, instances = 0, dispatches = 0;
        int statTextures = textures, statBuffers = buffers, statPipelines = 0;

        if (GraphicsDevice.IsAvailable)
        {
            GraphicsDevice device = GraphicsDevice.Current;
            gpuFrameMs = device.GpuFrameMilliseconds;
            GraphicsStatistics stats = device.Statistics;
            memInUse = stats.MemoryInUse;
            memBlocks = stats.MemoryBlocks;
            statTextures = stats.Textures;
            statBuffers = stats.Buffers;
            statPipelines = stats.Pipelines;

            var last = stats.Last;
            drawCalls = last.DrawCalls;
            instances = last.Instances;
            dispatches = last.Dispatches;

            try
            {
                ReadOnlySpan<GpuScope> scopes = device.GpuScopes;
                for (int i = 0; i < scopes.Length; i++)
                {
                    GpuScope scope = scopes[i];
                    if (string.IsNullOrEmpty(scope.Name))
                        continue;
                    scopesArr.Add((JsonNode)new JsonObject
                    {
                        ["name"] = scope.Name,
                        ["ms"] = scope.Milliseconds,
                        ["depth"] = scope.Depth
                    });
                }
            }
            catch
            {
                // Ignore transient cross-thread resize of GpuScopes span.
            }
        }

        return new JsonObject
        {
            ["type"] = "metrics",
            ["renderFps"] = render?.Rate ?? 0.0,
            ["renderCpuMs"] = render?.WorkMs ?? 0.0,
            ["simRate"] = simulation?.Rate ?? 0.0,
            ["simTargetRate"] = simulation?.TargetRate ?? 0.0,
            ["simCpuMs"] = simulation?.WorkMs ?? 0.0,
            ["logicCpuMs"] = logic?.WorkMs ?? 0.0,
            ["physicsCpuMs"] = physics?.WorkMs ?? 0.0,
            ["gpuFrameMs"] = gpuFrameMs,
            ["paused"] = engine.SceneManager.Paused,
            ["timeScale"] = engine.SceneManager.TimeScale,
            ["drawCalls"] = drawCalls,
            ["instances"] = instances,
            ["dispatches"] = dispatches,
            ["memoryInUseBytes"] = memInUse,
            ["memoryBlocks"] = memBlocks,
            ["gcHeapBytes"] = GC.GetTotalMemory(false),
            ["textures"] = statTextures,
            ["renderTargets"] = renderTargets,
            ["shaders"] = shaders,
            ["buffers"] = statBuffers,
            ["pipelines"] = statPipelines,
            ["gpuScopes"] = scopesArr
        };
    }

    public JsonObject BuildContent()
    {
        if (objectManagerProvider() is not { } objects)
        {
            return new JsonObject
            {
                ["type"] = "content",
                ["textures"] = new JsonArray(),
                ["renderTargets"] = new JsonArray(),
                ["shaders"] = new JsonArray(),
                ["buffers"] = new JsonArray()
            };
        }

        var texturesArr = new JsonArray();
        foreach (Texture tex in objects.Textures.CopyAll())
        {
            var entry = new JsonObject
            {
                ["id"] = GetOrAssignId(tex),
                ["name"] = tex.Name ?? string.Empty,
                ["width"] = (int)tex.Width,
                ["height"] = (int)tex.Height,
                ["format"] = tex.Definition.Format.ToString(),
                ["valid"] = tex.IsValid
            };
            if (!string.IsNullOrEmpty(tex.SourcePath))
                entry["sourcePath"] = tex.SourcePath;
            texturesArr.Add((JsonNode)entry);
        }

        var targetsArr = new JsonArray();
        foreach (RenderTarget rt in objects.RenderTargets.CopyAll())
        {
            targetsArr.Add((JsonNode)new JsonObject
            {
                ["id"] = GetOrAssignId(rt),
                ["name"] = rt.Name ?? string.Empty,
                ["width"] = (int)rt.Width,
                ["height"] = (int)rt.Height,
                ["format"] = rt.Color.IsValid ? rt.Color.Definition.Format.ToString() : "None",
                ["attachments"] = rt.Attachments.Count,
                ["valid"] = rt.IsValid
            });
        }

        var shadersArr = new JsonArray();
        foreach (Shader shader in objects.Shaders.CopyAll())
        {
            var depsArr = new JsonArray();
            foreach (string dep in shader.SourceDependencies)
                depsArr.Add((JsonNode)JsonValue.Create(dep)!);

            shadersArr.Add((JsonNode)new JsonObject
            {
                ["id"] = GetOrAssignId(shader),
                ["name"] = shader.Name ?? string.Empty,
                ["generation"] = shader.Generation,
                ["isCompute"] = shader.IsCompute,
                ["valid"] = shader.IsValid,
                ["dependencies"] = depsArr
            });
        }

        var buffersArr = new JsonArray();
        foreach (GpuBuffer buf in objects.Buffers.CopyAll())
        {
            buffersArr.Add((JsonNode)new JsonObject
            {
                ["id"] = GetOrAssignId(buf),
                ["name"] = buf.Name ?? string.Empty,
                ["sizeBytes"] = (long)buf.Size,
                ["capacityBytes"] = (long)buf.Capacity,
                ["usage"] = buf.Usage.ToString(),
                ["valid"] = buf.IsValid
            });
        }

        return new JsonObject
        {
            ["type"] = "content",
            ["textures"] = texturesArr,
            ["renderTargets"] = targetsArr,
            ["shaders"] = shadersArr,
            ["buffers"] = buffersArr
        };
    }

    private static LoopStatistics? FindLoop(IReadOnlyList<LoopStatistics> loops, string name)
    {
        for (int i = 0; i < loops.Count; i++)
        {
            if (loops[i].Name == name)
                return loops[i];
        }
        return null;
    }

    /* Reflection & Value Mapping */

    private static InspectedMember? FindMember(Type type, string name)
    {
        IReadOnlyList<InspectedMember> members = Inspectable.MembersOf(type);
        for (int i = 0; i < members.Count; i++)
        {
            if (string.Equals(members[i].Name, name, StringComparison.Ordinal))
                return members[i];
        }
        return null;
    }

    private static bool TryWalkPath(
        object root,
        IReadOnlyList<string>? path,
        out object? target,
        out List<PathFrame> chain,
        out string? error)
    {
        target = root;
        chain = [];
        error = null;

        if (path is null || path.Count == 0)
            return true;

        object current = root;
        for (int i = 0; i < path.Count; i++)
        {
            string segment = path[i];
            if (TryParseIndexSegment(segment, out int index))
            {
                if (current is not IEnumerable enumerable || current is string)
                {
                    error = $"Segment '{segment}' requires a collection.";
                    return false;
                }

                object? element = null;
                bool foundElement = false;
                int cursor = 0;
                foreach (object? item in enumerable)
                {
                    if (cursor == index)
                    {
                        element = item;
                        foundElement = true;
                        break;
                    }
                    cursor++;
                }

                if (!foundElement || element is null)
                {
                    error = $"Collection element '{segment}' not found or null.";
                    return false;
                }

                chain.Add(new PathFrame(current, null, index));
                current = element;
                continue;
            }

            InspectedMember? member = FindMember(current.GetType(), segment);
            if (member is null)
            {
                error = $"Member '{segment}' not found on {Inspectable.NameOf(current.GetType())}.";
                return false;
            }

            object? next = member.Get(current);
            if (next is null)
            {
                error = $"Member '{segment}' is null.";
                return false;
            }

            chain.Add(new PathFrame(current, member, null));
            current = next;
        }

        target = current;
        return true;
    }

    private static void WriteBackStructs(List<PathFrame> chain, object target)
    {
        if (chain.Count == 0)
            return;

        object? childValue = target.GetType().IsValueType ? target : null;
        for (int i = chain.Count - 1; i >= 0; i--)
        {
            PathFrame frame = chain[i];
            if (childValue is not null)
            {
                if (frame.Member is { CanWrite: true } m)
                    m.Set!(frame.Container, childValue);
                else if (frame.ElementIndex is { } idx && frame.Container is IList list && !list.IsReadOnly)
                    list[idx] = childValue;
            }

            childValue = frame.Container.GetType().IsValueType ? frame.Container : null;
        }
    }

    private static bool TryParseIndexSegment(string segment, out int index)
    {
        index = -1;
        return segment.Length >= 3 && segment[0] == '[' && segment[^1] == ']' &&
            int.TryParse(segment.AsSpan(1, segment.Length - 2), NumberStyles.Integer, CultureInfo.InvariantCulture, out index);
    }

    private JsonObject BuildMemberJson(
        string name,
        string declaredBy,
        Type memberType,
        object? value,
        bool writable,
        InspectAttribute? hint)
    {
        string kind = ClassifyKind(name, memberType, value, writable, hint, out int childCount);
        var obj = new JsonObject
        {
            ["name"] = name,
            ["declaredBy"] = declaredBy,
            ["typeName"] = Inspectable.NameOf(memberType),
            ["kind"] = kind,
            ["value"] = SerializeValue(value, memberType, hint),
            ["writable"] = writable && kind != "readonly",
            ["min"] = hint?.Min ?? 0.0f,
            ["max"] = hint?.Max ?? 0.0f,
            ["hasRange"] = hint?.HasRange ?? false,
            ["childCount"] = childCount
        };

        Type underlying = Inspectable.Underlying(memberType);
        if (underlying.IsEnum)
        {
            var enumArr = new JsonArray();
            foreach (string enumName in Enum.GetNames(underlying))
                enumArr.Add((JsonNode)JsonValue.Create(enumName)!);
            obj["enumNames"] = enumArr;
        }

        if (value is Entity or IGameComponent or GpuResource)
            obj["targetId"] = GetOrAssignId(value);

        return obj;
    }

    private static string ClassifyKind(
        string name,
        Type memberType,
        object? value,
        bool writable,
        InspectAttribute? hint,
        out int childCount)
    {
        childCount = 0;
        Type underlying = Inspectable.Underlying(memberType);

        if (underlying == typeof(bool)) return "bool";
        if (Inspectable.IsWhole(underlying)) return "int";
        if (Inspectable.IsNumber(underlying) || underlying == typeof(decimal)) return "float";
        if (underlying == typeof(string)) return "string";
        if (underlying.IsEnum) return "enum";
        if (underlying == typeof(Vector2)) return "vec2";
        if (underlying == typeof(Vector3)) return Inspectable.IsColour(name, hint) ? "color" : "vec3";
        if (underlying == typeof(Vector4)) return Inspectable.IsColour(name, hint) ? "color" : "vec4";
        if (underlying == typeof(Quaternion)) return "vec4";
        if (underlying == typeof(Color)) return "color";

        if (value is IEnumerable enumerable && value is not string)
        {
            childCount = CountUpTo(enumerable, MAX_COLLECTION_ITEMS);
            return "collection";
        }

        if (typeof(IEnumerable).IsAssignableFrom(underlying) && underlying != typeof(string))
            return "collection";

        Type inspectType = value?.GetType() ?? underlying;
        if (!inspectType.IsPrimitive && !inspectType.IsEnum && inspectType != typeof(string) && inspectType != typeof(decimal))
        {
            int innerCount = Inspectable.MembersOf(inspectType).Count;
            if (innerCount > 0)
            {
                childCount = innerCount;
                return "object";
            }
        }

        return writable ? "object" : "readonly";
    }

    private static JsonNode? SerializeValue(object? value, Type memberType, InspectAttribute? hint)
    {
        if (value is null)
            return null;

        Type underlying = Inspectable.Underlying(memberType);
        if (underlying == typeof(bool)) return JsonValue.Create((bool)value);
        if (underlying == typeof(float)) return JsonValue.Create((float)value);
        if (underlying == typeof(double)) return JsonValue.Create((double)value);
        if (underlying == typeof(decimal)) return JsonValue.Create((double)(decimal)value);
        if (underlying == typeof(int)) return JsonValue.Create((int)value);
        if (underlying == typeof(uint)) return JsonValue.Create((long)(uint)value);
        if (underlying == typeof(long)) return JsonValue.Create((long)value);
        if (underlying == typeof(ulong)) return JsonValue.Create((ulong)value <= long.MaxValue ? (long)(ulong)value : (double)(ulong)value);
        if (underlying == typeof(short)) return JsonValue.Create((short)value);
        if (underlying == typeof(ushort)) return JsonValue.Create((int)(ushort)value);
        if (underlying == typeof(byte)) return JsonValue.Create((int)(byte)value);
        if (underlying == typeof(sbyte)) return JsonValue.Create((int)(sbyte)value);
        if (underlying == typeof(nint)) return JsonValue.Create((long)(nint)value);
        if (underlying == typeof(nuint)) return JsonValue.Create((long)(nuint)value);
        if (underlying == typeof(string)) return JsonValue.Create((string)value);
        if (underlying.IsEnum) return JsonValue.Create(value.ToString());

        if (value is Vector2 v2)
            return new JsonObject { ["x"] = v2.X, ["y"] = v2.Y };
        if (value is Vector3 v3)
            return new JsonObject { ["x"] = v3.X, ["y"] = v3.Y, ["z"] = v3.Z };
        if (value is Vector4 v4)
            return new JsonObject { ["x"] = v4.X, ["y"] = v4.Y, ["z"] = v4.Z, ["w"] = v4.W };
        if (value is Quaternion q)
            return new JsonObject { ["x"] = q.X, ["y"] = q.Y, ["z"] = q.Z, ["w"] = q.W };
        if (value is Color c)
            return new JsonObject { ["r"] = c.R / 255.0f, ["g"] = c.G / 255.0f, ["b"] = c.B / 255.0f, ["a"] = c.A / 255.0f };

        if (value is IEnumerable enumerable && value is not string)
            return JsonValue.Create($"[{CountUpTo(enumerable, MAX_COLLECTION_ITEMS)} items]");

        return JsonValue.Create(DescribeObject(value, null));
    }

    private static bool TryConvertJsonValue(
        JsonNode? node,
        Type targetType,
        out object? result,
        out string? error,
        InspectAttribute? hint = null,
        object? currentValue = null)
    {
        result = null;
        error = null;

        Type? nullableInner = Nullable.GetUnderlyingType(targetType);
        if (node is null || node.GetValueKind() == JsonValueKind.Null)
        {
            if (nullableInner is not null || !targetType.IsValueType)
            {
                result = null;
                return true;
            }
            error = $"Null cannot be assigned to non-nullable {Inspectable.NameOf(targetType)}.";
            return false;
        }

        Type underlying = nullableInner ?? targetType;

        if (underlying == typeof(bool))
        {
            if (node is JsonValue v && v.TryGetValue<bool>(out bool b)) { result = b; return true; }
            if (node is JsonValue vs && vs.TryGetValue<string>(out string? s))
            {
                if (bool.TryParse(s, out bool pb)) { result = pb; return true; }
                if (s == "1") { result = true; return true; }
                if (s == "0") { result = false; return true; }
            }
            if (TryReadDouble(node, out double numBool) && (numBool == 0.0 || numBool == 1.0))
            {
                result = numBool == 1.0;
                return true;
            }
            error = "Expected boolean or 0/1.";
            return false;
        }

        if (underlying == typeof(string))
        {
            if (node is JsonValue v && v.TryGetValue<string>(out string? s)) { result = s; return true; }
            result = node.ToString();
            return true;
        }

        if (underlying.IsEnum)
        {
            if (node is JsonValue v)
            {
                if (v.TryGetValue<string>(out string? s) && Enum.TryParse(underlying, s, ignoreCase: true, out object? parsed))
                {
                    result = parsed;
                    return true;
                }
                if (v.TryGetValue<int>(out int num))
                {
                    result = Enum.ToObject(underlying, num);
                    return true;
                }
            }
            error = $"Invalid {Inspectable.NameOf(underlying)} enum value.";
            return false;
        }

        if (Inspectable.IsNumber(underlying) || underlying == typeof(decimal))
        {
            if (TryReadDouble(node, out double num))
            {
                if (hint is { HasRange: true } && double.IsFinite(hint.Min) && double.IsFinite(hint.Max))
                    num = Math.Clamp(num, hint.Min, hint.Max);

                result = Inspectable.ToNumber(num, underlying);
                return true;
            }
            error = $"Expected number for {Inspectable.NameOf(underlying)}.";
            return false;
        }

        if (underlying == typeof(Vector2))
        {
            Vector2 seed = currentValue is Vector2 cur2 ? cur2 : Vector2.Zero;
            if (TryReadFloats(node, 2, ["x", "y"], ["r", "g"], [seed.X, seed.Y], allowThreeForFour: false, out float[]? v2, out string? vecErr))
            {
                result = new Vector2(v2[0], v2[1]);
                return true;
            }
            error = vecErr ?? $"Expected Vector2 for {Inspectable.NameOf(targetType)}.";
            return false;
        }

        if (underlying == typeof(Vector3))
        {
            if (node is JsonValue hv3 && hv3.TryGetValue<string>(out string? hex3) && TryParseHexColor(hex3, out Vector4 parsedHex3))
            {
                result = new Vector3(parsedHex3.X, parsedHex3.Y, parsedHex3.Z);
                return true;
            }

            Vector3 seed = currentValue is Vector3 cur3 ? cur3 : Vector3.Zero;
            if (TryReadFloats(node, 3, ["x", "y", "z"], ["r", "g", "b"], [seed.X, seed.Y, seed.Z], allowThreeForFour: false, out float[]? v3, out string? vecErr))
            {
                result = new Vector3(v3[0], v3[1], v3[2]);
                return true;
            }
            error = vecErr ?? $"Expected Vector3 for {Inspectable.NameOf(targetType)}.";
            return false;
        }

        if (underlying == typeof(Vector4))
        {
            if (node is JsonValue hv4 && hv4.TryGetValue<string>(out string? hex4) && TryParseHexColor(hex4, out Vector4 parsedHex4))
            {
                result = parsedHex4;
                return true;
            }

            Vector4 seed = currentValue is Vector4 cur4 ? cur4 : new Vector4(0, 0, 0, 1);
            if (TryReadFloats(node, 4, ["x", "y", "z", "w"], ["r", "g", "b", "a"], [seed.X, seed.Y, seed.Z, seed.W], allowThreeForFour: true, out float[]? v4, out string? vecErr))
            {
                result = new Vector4(v4[0], v4[1], v4[2], v4[3]);
                return true;
            }
            error = vecErr ?? $"Expected Vector4 or color for {Inspectable.NameOf(targetType)}.";
            return false;
        }

        if (underlying == typeof(Quaternion))
        {
            if (node is JsonObject qObj && (qObj.ContainsKey("yaw") || qObj.ContainsKey("pitch") || qObj.ContainsKey("roll")))
            {
                Quaternion curQ = currentValue is Quaternion cq ? cq : Quaternion.Identity;
                ExtractYawPitchRollRadians(curQ, out float cy, out float cp, out float cr);
                float yawDeg = qObj["yaw"] is { } yNode && TryReadDouble(yNode, out double yd) ? (float)yd : cy * (180.0f / MathF.PI);
                float pitchDeg = qObj["pitch"] is { } pNode && TryReadDouble(pNode, out double pd) ? (float)pd : cp * (180.0f / MathF.PI);
                float rollDeg = qObj["roll"] is { } rNode && TryReadDouble(rNode, out double rd) ? (float)rd : cr * (180.0f / MathF.PI);
                result = Quaternion.CreateFromYawPitchRoll(
                    float.DegreesToRadians(yawDeg),
                    float.DegreesToRadians(pitchDeg),
                    float.DegreesToRadians(rollDeg));
                return true;
            }

            Quaternion seedQ = currentValue is Quaternion cq2 ? cq2 : Quaternion.Identity;
            if (TryReadFloats(node, 4, ["x", "y", "z", "w"], ["i", "j", "k", "w"], [seedQ.X, seedQ.Y, seedQ.Z, seedQ.W], allowThreeForFour: false, out float[]? q4, out string? qErr))
            {
                var rawQ = new Quaternion(q4[0], q4[1], q4[2], q4[3]);
                result = rawQ.LengthSquared() > 1e-8f ? Quaternion.Normalize(rawQ) : Quaternion.Identity;
                return true;
            }
            error = qErr ?? $"Expected Quaternion for {Inspectable.NameOf(targetType)}.";
            return false;
        }

        if (underlying == typeof(Color))
        {
            if (node is JsonValue hvc && hvc.TryGetValue<string>(out string? hexC) && TryParseHexColor(hexC, out Vector4 parsedHexC))
            {
                result = Color.FromArgb(
                    Math.Clamp((int)MathF.Round(parsedHexC.W * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(parsedHexC.X * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(parsedHexC.Y * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(parsedHexC.Z * 255.0f), 0, 255));
                return true;
            }

            Color curC = currentValue is Color cc ? cc : Color.White;
            float[] seed = [curC.R / 255.0f, curC.G / 255.0f, curC.B / 255.0f, curC.A / 255.0f];
            if (TryReadFloats(node, 4, ["r", "g", "b", "a"], ["x", "y", "z", "w"], seed, allowThreeForFour: true, out float[]? col, out string? colErr))
            {
                result = Color.FromArgb(
                    Math.Clamp((int)MathF.Round(col[3] * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(col[0] * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(col[1] * 255.0f), 0, 255),
                    Math.Clamp((int)MathF.Round(col[2] * 255.0f), 0, 255));
                return true;
            }
            error = colErr ?? $"Expected Color for {Inspectable.NameOf(targetType)}.";
            return false;
        }

        error = $"Unsupported member assignment type {Inspectable.NameOf(targetType)}.";
        return false;
    }

    private static bool TryParseHexColor(string? text, out Vector4 color)
    {
        color = Vector4.Zero;
        if (string.IsNullOrWhiteSpace(text))
            return false;

        ReadOnlySpan<char> span = text.AsSpan().Trim();
        if (!span.StartsWith("#"))
            return false;

        span = span[1..];
        if (span.Length == 3 || span.Length == 4)
        {
            if (!TryHexNibble(span[0], out int r)
                || !TryHexNibble(span[1], out int g)
                || !TryHexNibble(span[2], out int b))
                return false;

            int a = 15;
            if (span.Length == 4 && !TryHexNibble(span[3], out a))
                return false;

            color = new Vector4((r * 17) / 255.0f, (g * 17) / 255.0f, (b * 17) / 255.0f, (a * 17) / 255.0f);
            return true;
        }

        if (span.Length == 6 || span.Length == 8)
        {
            if (!byte.TryParse(span[..2], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte r)
                || !byte.TryParse(span[2..4], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte g)
                || !byte.TryParse(span[4..6], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out byte b))
                return false;

            byte a = 255;
            if (span.Length == 8 && !byte.TryParse(span[6..8], NumberStyles.HexNumber, CultureInfo.InvariantCulture, out a))
                return false;

            color = new Vector4(r / 255.0f, g / 255.0f, b / 255.0f, a / 255.0f);
            return true;
        }

        return false;
    }

    private static bool TryHexNibble(char c, out int value)
    {
        if (c is >= '0' and <= '9') { value = c - '0'; return true; }
        if (c is >= 'a' and <= 'f') { value = c - 'a' + 10; return true; }
        if (c is >= 'A' and <= 'F') { value = c - 'A' + 10; return true; }
        value = 0;
        return false;
    }

    private static bool TryReadDouble(JsonNode node, out double value)
    {
        value = 0.0;
        if (node is not JsonValue v)
            return false;
        if (v.TryGetValue<double>(out value)) return true;
        if (v.TryGetValue<long>(out long l)) { value = l; return true; }
        if (v.TryGetValue<int>(out int i)) { value = i; return true; }
        if (v.TryGetValue<float>(out float f)) { value = f; return true; }
        if (v.TryGetValue<string>(out string? s) && double.TryParse(s, CultureInfo.InvariantCulture, out value)) return true;
        return false;
    }

    private static bool TryReadFloats(
        JsonNode node,
        int count,
        string[] primaryKeys,
        string[] altKeys,
        float[]? fallbackValues,
        bool allowThreeForFour,
        [NotNullWhen(true)] out float[]? values,
        out string? error)
    {
        values = null;
        error = null;
        var arrOut = new float[count];
        if (node is JsonArray arr)
        {
            if (allowThreeForFour && count == 4 && arr.Count == 3)
            {
                for (int i = 0; i < 3; i++)
                {
                    if (arr[i] is null || !TryReadDouble(arr[i]!, out double d))
                    {
                        error = "Array elements must be numbers.";
                        return false;
                    }
                    arrOut[i] = (float)d;
                }
                arrOut[3] = 1.0f;
                values = arrOut;
                return true;
            }

            if (arr.Count != count)
            {
                error = allowThreeForFour && count == 4
                    ? $"Expected 3 or 4 array elements, got {arr.Count}."
                    : $"Expected {count} array elements, got {arr.Count}.";
                return false;
            }

            for (int i = 0; i < count; i++)
            {
                if (arr[i] is null || !TryReadDouble(arr[i]!, out double d))
                {
                    error = "Array elements must be numbers.";
                    return false;
                }
                arrOut[i] = (float)d;
            }
            values = arrOut;
            return true;
        }

        if (node is JsonObject obj)
        {
            int matchedCount = 0;
            for (int i = 0; i < count; i++)
            {
                JsonNode? elem = obj[primaryKeys[i]] ?? obj[altKeys[i]];
                if (elem is not null)
                {
                    if (!TryReadDouble(elem, out double d))
                        return false;
                    arrOut[i] = (float)d;
                    matchedCount++;
                }
                else if (fallbackValues is not null)
                {
                    arrOut[i] = fallbackValues[i];
                }
                else
                {
                    return false;
                }
            }

            if (matchedCount == 0)
                return false;

            values = arrOut;
            return true;
        }

        return false;
    }

    private static bool IsSimpleWritableType(Type type)
    {
        Type underlying = Inspectable.Underlying(type);
        return underlying == typeof(bool) || underlying == typeof(string) || underlying.IsEnum ||
               Inspectable.IsNumber(underlying) || underlying == typeof(decimal) ||
               underlying == typeof(Vector2) || underlying == typeof(Vector3) || underlying == typeof(Vector4) ||
               underlying == typeof(Color);
    }

    private static int CountUpTo(IEnumerable enumerable, int max)
    {
        if (enumerable is ICollection col)
            return col.Count;

        int n = 0;
        foreach (object? _ in enumerable)
        {
            n++;
            if (n >= max)
                break;
        }
        return n;
    }

    private void RecordOverride(object root, IReadOnlyList<string>? path, string memberName)
    {
        string key = path is { Count: > 0 } ? string.Join('.', path) + "." + memberName : memberName;
        lock (registryLock)
        {
            if (!trackedOverrideMembers.TryGetValue(root, out HashSet<string>? set))
            {
                set = new HashSet<string>(StringComparer.Ordinal);
                trackedOverrideMembers.Add(root, set);
            }
            set.Add(key);
        }
    }

    /* Scene-State Snapshot, Restore & .scene.hor Save */

    public JsonObject CaptureStateSnapshot()
    {
        GameEngine? engine = engineProvider();
        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        Camera? camera = scene?.ActiveCamera ?? engine?.ActiveCamera;
        Entity? root = scene ?? rootProvider();
        if (root is null)
            return new JsonObject { ["sceneType"] = string.Empty, ["overrides"] = new JsonArray() };

        JsonObject snapshot = CaptureEntityTreeSnapshot(
            root,
            scene?.GetType().FullName ?? string.Empty,
            camera);
        if (sceneManagerProvider() is { } sm)
        {
            snapshot["paused"] = sm.Paused;
            snapshot["timeScale"] = sm.TimeScale;
        }
        return snapshot;
    }

    public JsonObject CaptureEntityTreeSnapshot(Entity root, string sceneType, Camera? camera = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        var overrides = new JsonArray();
        var pathStack = new List<string>();
        CaptureEntityRecursive(root, pathStack, overrides);

        var obj = new JsonObject
        {
            ["sceneType"] = sceneType,
            ["overrides"] = overrides
        };

        if (camera is not null)
            obj["camera"] = SerializeCameraSnapshot(camera);

        return obj;
    }

    public int RestoreStateSnapshot(JsonObject snapshot)
    {
        ArgumentNullException.ThrowIfNull(snapshot);

        int restored = 0;
        if (sceneManagerProvider() is { } sm)
        {
            if (HorizonBridgeProtocol.TryGetNullableBool(snapshot, "paused") is { } paused)
            {
                sm.Paused = paused;
                restored++;
            }
            if (HorizonBridgeProtocol.TryGetSingle(snapshot, "timeScale") is { } ts)
            {
                sm.TimeScale = ts;
                restored++;
            }
        }

        GameEngine? engine = engineProvider();
        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        Camera? camera = scene?.ActiveCamera ?? engine?.ActiveCamera;
        Entity? root = scene ?? rootProvider();
        if (root is not null)
            restored += RestoreEntityTreeSnapshot(root, snapshot, camera);
        return restored;
    }

    public int RestoreEntityTreeSnapshot(Entity root, JsonObject snapshot, Camera? camera = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        ArgumentNullException.ThrowIfNull(snapshot);

        int restored = 0;
        if (camera is not null && snapshot["camera"] is JsonObject camObj)
            restored += ApplyCameraSnapshot(camera, camObj);

        if (snapshot["overrides"] is JsonArray arr)
        {
            for (int i = 0; i < arr.Count; i++)
            {
                if (arr[i] is not JsonObject entry)
                    continue;

                string[] entityPath = HorizonBridgeProtocol.ReadStringArray(entry, "entityPath");
                string? componentType = HorizonBridgeProtocol.TryGetString(entry, "componentType");
                string? member = HorizonBridgeProtocol.TryGetString(entry, "member");
                if (string.IsNullOrEmpty(member))
                    continue;

                Entity? targetEntity = ResolveEntityByPath(root, entityPath);
                if (targetEntity is null || targetEntity.IsDisposed)
                    continue;

                object? targetObj = string.IsNullOrEmpty(componentType)
                    ? targetEntity
                    : FindComponentByType(targetEntity, componentType);

                if (targetObj is null)
                    continue;

                entry.TryGetPropertyValue("value", out JsonNode? valNode);
                string[] memberSegments = member.Split('.');
                string leaf = memberSegments[^1];
                string[]? nestedPath = memberSegments.Length > 1 ? memberSegments[..^1] : null;
                long id = GetOrAssignId(targetObj);
                JsonObject res = ApplySetMember(id, nestedPath, leaf, valNode);
                if (HorizonBridgeProtocol.TryGetBool(res, "ok", false))
                    restored++;
            }
        }

        return restored;
    }

    public JsonObject SaveSceneHor(string path, long? requestId = null)
    {
        if (string.IsNullOrWhiteSpace(path))
            return HorizonBridgeProtocol.CreateSceneSavedResult(false, path, 0, "Empty scene path.", requestId: requestId);

        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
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

    private void CaptureEntityRecursive(Entity entity, List<string> pathStack, JsonArray overrides)
    {
        if (entity.IsDisposed || entity is SkylineDebugger)
            return;

        CaptureObjectMembers(entity, pathStack, componentType: null, overrides);

        IReadOnlyList<IGameComponent> components = entity.Components;
        for (int i = 0; i < components.Count; i++)
        {
            IGameComponent comp = components[i];
            string compType = comp.GetType().FullName ?? comp.GetType().Name;
            CaptureObjectMembers(comp, pathStack, compType, overrides);
        }

        IReadOnlyList<Entity> children = entity.Children;
        for (int i = 0; i < children.Count; i++)
        {
            Entity child = children[i];
            if (child.IsDisposed || child is SkylineDebugger)
                continue;

            string segment = child.Name is { Length: > 0 } n ? n : $"{child.GetType().Name}#{i}";
            pathStack.Add(segment);
            CaptureEntityRecursive(child, pathStack, overrides);
            pathStack.RemoveAt(pathStack.Count - 1);
        }
    }

    private void CaptureObjectMembers(object target, List<string> entityPath, string? componentType, JsonArray overrides)
    {
        var emitted = new HashSet<string>(StringComparer.Ordinal);
        IReadOnlyList<InspectedMember> members = Inspectable.MembersOf(target.GetType());

        for (int i = 0; i < members.Count; i++)
        {
            InspectedMember m = members[i];
            if (!m.CanWrite || m.Hint is null || !IsSimpleWritableType(m.Type))
                continue;

            object? val;
            try { val = m.Get(target); }
            catch { continue; }

            emitted.Add(m.Name);
            overrides.Add((JsonNode)BuildOverrideEntry(entityPath, componentType, m.Name, SerializeValue(val, m.Type, m.Hint)));
        }

        HashSet<string>? tracked = null;
        lock (registryLock)
        {
            if (trackedOverrideMembers.TryGetValue(target, out HashSet<string>? existing))
                tracked = [.. existing];
        }

        if (tracked is null)
            return;

        foreach (string dottedMember in tracked)
        {
            if (!emitted.Add(dottedMember))
                continue;

            string[] segs = dottedMember.Split('.');
            if (!TryWalkPath(target, segs.Length > 1 ? segs[..^1] : null, out object? leafContainer, out _, out _))
                continue;

            InspectedMember? leafMember = FindMember(leafContainer!.GetType(), segs[^1]);
            if (leafMember is null || !leafMember.CanWrite || !IsSimpleWritableType(leafMember.Type))
                continue;

            object? val;
            try { val = leafMember.Get(leafContainer); }
            catch { continue; }

            overrides.Add((JsonNode)BuildOverrideEntry(entityPath, componentType, dottedMember, SerializeValue(val, leafMember.Type, leafMember.Hint)));
        }
    }

    private static JsonObject BuildOverrideEntry(List<string> entityPath, string? componentType, string member, JsonNode? value)
    {
        var pathArr = new JsonArray();
        for (int i = 0; i < entityPath.Count; i++)
            pathArr.Add((JsonNode)JsonValue.Create(entityPath[i])!);

        var obj = new JsonObject
        {
            ["entityPath"] = pathArr,
            ["member"] = member,
            ["value"] = value
        };
        if (!string.IsNullOrEmpty(componentType))
            obj["componentType"] = componentType;
        return obj;
    }

    private static JsonObject SerializeCameraSnapshot(Camera camera)
    {
        var obj = new JsonObject
        {
            ["kind"] = camera is Camera3D ? "3d" : camera is Camera2D ? "2d" : "base",
            ["position"] = SerializeValue(camera.Position, typeof(Vector3), null),
            ["pixelSnap"] = camera.PixelSnap
        };

        if (camera is Camera2D cam2d)
        {
            obj["zoom"] = cam2d.Zoom;
        }
        else if (camera is Camera3D cam3d)
        {
            obj["fieldOfView"] = cam3d.FieldOfView;
            obj["orthographicSize"] = cam3d.OrthographicSize;
            obj["look"] = SerializeValue(cam3d.Look, typeof(Vector3), null);
            obj["up"] = SerializeValue(cam3d.Up, typeof(Vector3), null);
        }

        return obj;
    }

    private static int ApplyCameraSnapshot(Camera camera, JsonObject camObj)
    {
        int applied = 0;
        if (camObj["position"] is { } posNode && TryConvertJsonValue(posNode, typeof(Vector3), out object? pos, out _))
        {
            camera.Position = (Vector3)pos!;
            applied++;
        }
        if (HorizonBridgeProtocol.TryGetSingle(camObj, "pixelSnap") is { } snap)
        {
            camera.PixelSnap = snap;
            applied++;
        }

        if (camera is Camera2D cam2d && HorizonBridgeProtocol.TryGetSingle(camObj, "zoom") is { } zoom)
        {
            cam2d.Zoom = zoom;
            applied++;
        }
        else if (camera is Camera3D cam3d)
        {
            if (HorizonBridgeProtocol.TryGetSingle(camObj, "fieldOfView") is { } fov)
            {
                cam3d.FieldOfView = fov;
                applied++;
            }
            if (HorizonBridgeProtocol.TryGetSingle(camObj, "orthographicSize") is { } ortho)
            {
                cam3d.OrthographicSize = ortho;
                applied++;
            }
            if (camObj["look"] is { } lookNode && TryConvertJsonValue(lookNode, typeof(Vector3), out object? look, out _))
            {
                cam3d.Look = (Vector3)look!;
                applied++;
            }
            if (camObj["up"] is { } upNode && TryConvertJsonValue(upNode, typeof(Vector3), out object? up, out _))
            {
                cam3d.Up = (Vector3)up!;
                applied++;
            }
        }

        return applied;
    }

    private static Entity? ResolveEntityByPath(Entity root, string[] path)
    {
        Entity current = root;
        for (int i = 0; i < path.Length; i++)
        {
            string segment = path[i];
            Entity? next = null;
            IReadOnlyList<Entity> children = current.Children;
            for (int c = 0; c < children.Count; c++)
            {
                Entity candidate = children[c];
                string candidateName = candidate.Name is { Length: > 0 } n ? n : $"{candidate.GetType().Name}#{c}";
                if (string.Equals(candidateName, segment, StringComparison.Ordinal))
                {
                    next = candidate;
                    break;
                }
            }

            if (next is null)
                return null;
            current = next;
        }
        return current;
    }

    private static IGameComponent? FindComponentByType(Entity entity, string componentType)
    {
        IReadOnlyList<IGameComponent> components = entity.Components;
        for (int i = 0; i < components.Count; i++)
        {
            Type t = components[i].GetType();
            if (string.Equals(t.FullName, componentType, StringComparison.Ordinal) ||
                string.Equals(t.Name, componentType, StringComparison.Ordinal))
            {
                return components[i];
            }
        }
        return null;
    }

    private static string DescribeObject(object target, IReadOnlyList<string>? path)
    {
        if (path is { Count: > 0 })
            return path[^1];

        return target switch
        {
            Entity { Name.Length: > 0 } entity => entity.Name,
            IGameComponent { Name.Length: > 0 } comp => comp.Name,
            GpuResource { Name.Length: > 0 } res => res.Name!,
            _ => Inspectable.NameOf(target.GetType())
        };
    }

    /* Viewport Entity Picking & 2D/3D Gizmo Transform Bridge */

    public JsonObject PickEntity(double x, double y, double viewportWidth, double viewportHeight, long? requestId = null)
    {
        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        GameEngine? engine = engineProvider();
        Camera? camera = scene?.ActiveCamera ?? engine?.ActiveCamera;
        Entity? root = scene ?? rootProvider();
        if (root is null)
            return HorizonBridgeProtocol.CreateEntityPickedResult(found: false, requestId: requestId);

        return PickEntity(root, camera, x, y, viewportWidth, viewportHeight, requestId);
    }

    public JsonObject PickEntity(Entity root, Camera? camera, double x, double y, double viewportWidth, double viewportHeight, long? requestId = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        float vpW = MathF.Max(1.0f, (float)viewportWidth);
        float vpH = MathF.Max(1.0f, (float)viewportHeight);
        var pointer = new Vector2((float)x, (float)y);

        bool is3DCam = camera is Camera3D;
        Vector3 rayOrigin = Vector3.Zero;
        Vector3 rayDir = -Vector3.UnitZ;
        bool hasRay = TryComputeRay(camera, pointer, vpW, vpH, out rayOrigin, out rayDir);

        Vector2 world2D = TryScreenToWorld2D(camera, pointer, vpW, vpH, out Vector2 unprojected2D)
            ? unprojected2D
            : pointer;

        Entity? best = null;
        double bestScore = double.MaxValue;
        Vector3 bestWorld = Vector3.Zero;

        void Visit(Entity entity)
        {
            if (entity.IsDisposed || !entity.Enabled || entity is SkylineDebugger)
                return;

            if (entity.TryGetComponent(out TransformComponent3D t3))
            {
                GetWorldTransform3D(t3, out Vector3 pos, out _, out Vector3 worldScale, out _, out _, out _);
                if (TryProjectToScreen(pos, camera, vpW, vpH, is3DCam, out Vector2 screen))
                {
                    float screenDist = Vector2.Distance(screen, pointer);
                    float maxScale = MathF.Max(MathF.Abs(worldScale.X), MathF.Max(MathF.Abs(worldScale.Y), MathF.Abs(worldScale.Z)));
                    float rayDist = hasRay ? RayPointDistance(rayOrigin, rayDir, pos) : float.MaxValue;
                    float worldHitRadius = MathF.Max(0.75f, maxScale * 0.6f);

                    if (screenDist <= 32.0f || rayDist <= worldHitRadius)
                    {
                        double depth = Vector3.DistanceSquared(rayOrigin, pos);
                        double score = screenDist + Math.Min(depth, 10000.0) * 0.001;
                        if (score < bestScore)
                        {
                            bestScore = score;
                            best = entity;
                            bestWorld = pos;
                        }
                    }
                }
            }
            else if (entity.TryGetComponent(out TransformComponent2D t2))
            {
                Vector2 pos2 = t2.WorldPosition;
                var pos3 = new Vector3(pos2, t2.ZOffset);
                Vector2 worldScale = t2.WorldScale;
                float halfW = MathF.Abs(t2.Size.X * worldScale.X) * 0.5f;
                float halfH = MathF.Abs(t2.Size.Y * worldScale.Y) * 0.5f;

                Vector2 delta = world2D - pos2;
                float worldRot = t2.WorldRotation;
                if (MathF.Abs(worldRot) > 1e-4f)
                {
                    float rad = -float.DegreesToRadians(worldRot);
                    float c = MathF.Cos(rad);
                    float s = MathF.Sin(rad);
                    delta = new Vector2(delta.X * c - delta.Y * s, delta.X * s + delta.Y * c);
                }

                bool insideWorldBox = halfW > 0.0f && halfH > 0.0f
                    && MathF.Abs(delta.X) <= halfW && MathF.Abs(delta.Y) <= halfH;

                bool hasScreen = TryProjectToScreen(pos3, camera, vpW, vpH, isPerspective: false, out Vector2 screen);
                float screenDist = hasScreen ? Vector2.Distance(screen, pointer) : Vector2.Distance(pos2, pointer);

                if (insideWorldBox || screenDist <= 14.0f)
                {
                    double score = insideWorldBox ? screenDist * 0.01 : 1000.0 + screenDist;
                    if (score < bestScore)
                    {
                        bestScore = score;
                        best = entity;
                        bestWorld = pos3;
                    }
                }
            }

            IReadOnlyList<Entity> children = entity.Children;
            for (int i = 0; i < children.Count; i++)
                Visit(children[i]);
        }

        Visit(root);

        if (best is null)
            return HorizonBridgeProtocol.CreateEntityPickedResult(found: false, requestId: requestId);

        long id = GetOrAssignId(best);
        return HorizonBridgeProtocol.CreateEntityPickedResult(
            found: true,
            id: id,
            name: DescribeObject(best, null),
            typeName: Inspectable.NameOf(best.GetType()),
            worldX: bestWorld.X,
            worldY: bestWorld.Y,
            worldZ: bestWorld.Z,
            requestId: requestId);
    }

    public JsonObject GetGizmoState(long objectId, double viewportWidth, double viewportHeight, long? requestId = null)
    {
        Scene? scene = sceneManagerProvider()?.CurrentInstance ?? sceneManagerProvider()?.ActiveScene;
        GameEngine? engine = engineProvider();
        Camera? camera = scene?.ActiveCamera ?? engine?.ActiveCamera;
        return GetGizmoState(objectId, camera, viewportWidth, viewportHeight, requestId);
    }

    public JsonObject GetGizmoState(long objectId, Camera? camera, double viewportWidth, double viewportHeight, long? requestId = null)
    {
        if (!TryResolveWithReason(objectId, out object? target, out _) || target is null)
            return HorizonBridgeProtocol.CreateGizmoStateResult(found: false, objectId, requestId: requestId);

        if (target is Entity entity && entity.IsDisposed)
            return HorizonBridgeProtocol.CreateGizmoStateResult(found: false, objectId, requestId: requestId);

        float vpW = MathF.Max(1.0f, (float)viewportWidth);
        float vpH = MathF.Max(1.0f, (float)viewportHeight);
        bool is3DCam = camera is Camera3D;

        TransformComponent3D? t3 = target as TransformComponent3D
            ?? (target as Entity)?.GetComponent<TransformComponent3D>();
        if (t3 is not null)
        {
            GetWorldTransform3D(t3, out Vector3 p, out Quaternion worldRot, out Vector3 worldScale, out _, out Quaternion parentRot, out _);
            TryProjectToScreen(p, camera, vpW, vpH, is3DCam, out Vector2 screen);
            (double uppX, double uppY) = ComputeUnitsPerPixel(p, camera, vpW, vpH, is3DCam);
            ExtractYawPitchRollRadians(worldRot, out float yawRad, out float pitchRad, out float rollRad);
            double yawDeg = yawRad * (180.0 / Math.PI);
            double pitchDeg = pitchRad * (180.0 / Math.PI);
            double rollDeg = rollRad * (180.0 / Math.PI);

            float axisStep = (float)Math.Max(0.25, Math.Max(uppX, uppY) * 40.0);
            Vector2 axisXDir = ProjectAxisDirection(p, Vector3.UnitX * axisStep, screen, camera, vpW, vpH, is3DCam, new Vector2(1.0f, 0.0f));
            Vector2 axisYDir = ProjectAxisDirection(p, Vector3.UnitY * axisStep, screen, camera, vpW, vpH, is3DCam, new Vector2(0.0f, -1.0f));
            Vector2 axisZDir = ProjectAxisDirection(p, Vector3.UnitZ * axisStep, screen, camera, vpW, vpH, is3DCam, new Vector2(-0.70710678f, 0.70710678f));

            JsonObject gizmoJson = HorizonBridgeProtocol.CreateGizmoStateResult(
                found: true,
                id: objectId,
                is3D: true,
                screenX: screen.X,
                screenY: screen.Y,
                worldX: p.X,
                worldY: p.Y,
                worldZ: p.Z,
                rotation: yawDeg,
                scaleX: worldScale.X,
                scaleY: worldScale.Y,
                scaleZ: worldScale.Z,
                unitsPerPixelX: uppX,
                unitsPerPixelY: uppY,
                requestId: requestId);
            gizmoJson["pitch"] = pitchDeg;
            gizmoJson["roll"] = rollDeg;
            gizmoJson["axisXX"] = axisXDir.X;
            gizmoJson["axisXY"] = axisXDir.Y;
            gizmoJson["axisYX"] = axisYDir.X;
            gizmoJson["axisYY"] = axisYDir.Y;
            gizmoJson["axisZX"] = axisZDir.X;
            gizmoJson["axisZY"] = axisZDir.Y;
            gizmoJson["transformId"] = GetOrAssignId(t3);
            gizmoJson["parentRotX"] = parentRot.X;
            gizmoJson["parentRotY"] = parentRot.Y;
            gizmoJson["parentRotZ"] = parentRot.Z;
            gizmoJson["parentRotW"] = parentRot.W;
            return gizmoJson;
        }

        TransformComponent2D? t2 = target as TransformComponent2D
            ?? (target as Entity)?.GetComponent<TransformComponent2D>();
        if (t2 is not null)
        {
            Vector2 worldPos = t2.WorldPosition;
            Vector2 worldScale = t2.WorldScale;
            var p3 = new Vector3(worldPos, t2.ZOffset);
            TryProjectToScreen(p3, camera, vpW, vpH, isPerspective: false, out Vector2 screen);
            (double uppX, double uppY) = ComputeUnitsPerPixel(p3, camera, vpW, vpH, isPerspective: false);
            return HorizonBridgeProtocol.CreateGizmoStateResult(
                found: true,
                id: objectId,
                is3D: false,
                screenX: screen.X,
                screenY: screen.Y,
                worldX: worldPos.X,
                worldY: worldPos.Y,
                worldZ: t2.ZOffset,
                rotation: t2.WorldRotation,
                scaleX: t2.Size.X * worldScale.X,
                scaleY: t2.Size.Y * worldScale.Y,
                scaleZ: 1.0,
                unitsPerPixelX: uppX,
                unitsPerPixelY: uppY,
                requestId: requestId);
        }

        return HorizonBridgeProtocol.CreateGizmoStateResult(found: false, objectId, requestId: requestId);
    }

    public JsonObject ApplyGizmoTransform(
        long objectId,
        double? worldX,
        double? worldY,
        double? worldZ,
        double? rotation,
        double? scaleX,
        double? scaleY,
        double? scaleZ,
        long? requestId = null)
    {
        if (!TryResolveWithReason(objectId, out object? target, out string resolveError) || target is null)
            return HorizonBridgeProtocol.CreateGizmoAppliedResult(false, resolveError, requestId);

        if (target is Entity ent && ent.IsDisposed)
            return HorizonBridgeProtocol.CreateGizmoAppliedResult(false, $"Object ID {objectId} is no longer alive.", requestId);

        TransformComponent3D? t3 = target as TransformComponent3D
            ?? (target as Entity)?.GetComponent<TransformComponent3D>();
        if (t3 is not null)
        {
            GetWorldTransform3D(t3, out Vector3 curWorldPos, out Quaternion curWorldRot, out Vector3 curWorldScale, out _, out _, out _);

            Vector3? nextWorldPos = (worldX.HasValue || worldY.HasValue || worldZ.HasValue)
                ? new Vector3(
                    worldX.HasValue ? (float)worldX.Value : curWorldPos.X,
                    worldY.HasValue ? (float)worldY.Value : curWorldPos.Y,
                    worldZ.HasValue ? (float)worldZ.Value : curWorldPos.Z)
                : null;

            Quaternion? nextWorldRot = null;
            if (rotation.HasValue)
            {
                ExtractYawPitchRollRadians(curWorldRot, out _, out float pitchRad, out float rollRad);
                nextWorldRot = Quaternion.CreateFromYawPitchRoll(
                    float.DegreesToRadians((float)rotation.Value),
                    pitchRad,
                    rollRad);
            }

            Vector3? nextWorldScale = (scaleX.HasValue || scaleY.HasValue || scaleZ.HasValue)
                ? new Vector3(
                    scaleX.HasValue ? (float)scaleX.Value : curWorldScale.X,
                    scaleY.HasValue ? (float)scaleY.Value : curWorldScale.Y,
                    scaleZ.HasValue ? (float)scaleZ.Value : curWorldScale.Z)
                : null;

            ApplyWorldTransform3D(t3, nextWorldPos, nextWorldRot, nextWorldScale);

            RecordOverride(t3, null, nameof(TransformComponent3D.Position));
            RecordOverride(t3, null, nameof(TransformComponent3D.Rotation));
            RecordOverride(t3, null, nameof(TransformComponent3D.Scale));
            return HorizonBridgeProtocol.CreateGizmoAppliedResult(true, requestId: requestId);
        }

        TransformComponent2D? t2 = target as TransformComponent2D
            ?? (target as Entity)?.GetComponent<TransformComponent2D>();
        if (t2 is not null)
        {
            if (worldX.HasValue || worldY.HasValue)
            {
                Vector2 curWorld = t2.WorldPosition;
                t2.WorldPosition = new Vector2(
                    worldX.HasValue ? (float)worldX.Value : curWorld.X,
                    worldY.HasValue ? (float)worldY.Value : curWorld.Y);
            }
            if (worldZ.HasValue)
                t2.ZOffset = (float)worldZ.Value;
            if (rotation.HasValue)
                t2.WorldRotation = (float)rotation.Value;

            if (scaleX.HasValue || scaleY.HasValue)
            {
                Vector2 sz = t2.Size;
                Vector2 ws = t2.WorldScale;
                t2.Size = new Vector2(
                    scaleX.HasValue ? (MathF.Abs(ws.X) > 1e-6f ? (float)scaleX.Value / ws.X : (float)scaleX.Value) : sz.X,
                    scaleY.HasValue ? (MathF.Abs(ws.Y) > 1e-6f ? (float)scaleY.Value / ws.Y : (float)scaleY.Value) : sz.Y);
            }

            t2.Snap();
            RecordOverride(t2, null, nameof(TransformComponent2D.Position));
            RecordOverride(t2, null, nameof(TransformComponent2D.Rotation));
            RecordOverride(t2, null, nameof(TransformComponent2D.Size));
            return HorizonBridgeProtocol.CreateGizmoAppliedResult(true, requestId: requestId);
        }

        return HorizonBridgeProtocol.CreateGizmoAppliedResult(false, "Target has no TransformComponent2D or TransformComponent3D.", requestId);
    }

    /// <summary>Computes the accumulated parent world matrix for <paramref name="t3"/> by walking ancestor <see cref="TransformComponent3D"/>s.</summary>
    public static Matrix4x4 ComputeParentWorldMatrix3D(TransformComponent3D t3)
    {
        ArgumentNullException.ThrowIfNull(t3);
        Matrix4x4 parentWorld = Matrix4x4.Identity;
        Entity? cursor = t3.Parent?.Parent;
        while (cursor is not null)
        {
            if (cursor.TryGetComponent(out TransformComponent3D ancestor))
                parentWorld = parentWorld * ancestor.Model;
            cursor = cursor.Parent;
        }
        return parentWorld;
    }

    /// <summary>Computes the world-space position, rotation, and scale of <paramref name="t3"/> including ancestor transforms.</summary>
    public static void GetWorldTransform3D(
        TransformComponent3D t3,
        out Vector3 worldPosition,
        out Quaternion worldRotation,
        out Vector3 worldScale,
        out Matrix4x4 parentWorldMatrix,
        out Quaternion parentWorldRotation,
        out Vector3 parentWorldScale)
    {
        ArgumentNullException.ThrowIfNull(t3);
        parentWorldMatrix = ComputeParentWorldMatrix3D(t3);
        if (!Matrix4x4.Decompose(parentWorldMatrix, out parentWorldScale, out parentWorldRotation, out _))
        {
            parentWorldScale = Vector3.One;
            parentWorldRotation = Quaternion.Identity;
        }

        Matrix4x4 worldMatrix = t3.Model * parentWorldMatrix;
        if (!Matrix4x4.Decompose(worldMatrix, out worldScale, out worldRotation, out worldPosition))
        {
            worldPosition = Vector3.Transform(t3.Position, parentWorldMatrix);
            worldRotation = Quaternion.Normalize(Quaternion.Concatenate(t3.Rotation, parentWorldRotation));
            worldScale = t3.Scale * parentWorldScale;
        }
    }

    /// <summary>Converts world-space transform overrides back into local space for <paramref name="t3"/> using the inverse parent transform.</summary>
    public static void ApplyWorldTransform3D(
        TransformComponent3D t3,
        Vector3? worldPosition,
        Quaternion? worldRotation,
        Vector3? worldScale)
    {
        ArgumentNullException.ThrowIfNull(t3);
        GetWorldTransform3D(t3, out _, out _, out _, out Matrix4x4 parentWorld, out Quaternion parentRot, out Vector3 parentScale);

        if (worldPosition is { } wp)
        {
            t3.Position = Matrix4x4.Invert(parentWorld, out Matrix4x4 invParent)
                ? Vector3.Transform(wp, invParent)
                : wp - parentWorld.Translation;
        }

        if (worldRotation is { } wr)
            t3.Rotation = Quaternion.Normalize(Quaternion.Concatenate(wr, Quaternion.Inverse(parentRot)));

        if (worldScale is { } ws)
        {
            t3.Scale = new Vector3(
                MathF.Abs(parentScale.X) > 1e-6f ? ws.X / parentScale.X : ws.X,
                MathF.Abs(parentScale.Y) > 1e-6f ? ws.Y / parentScale.Y : ws.Y,
                MathF.Abs(parentScale.Z) > 1e-6f ? ws.Z / parentScale.Z : ws.Z);
        }
    }

    private static Vector2 ProjectAxisDirection(
        Vector3 originWorld,
        Vector3 axisOffsetWorld,
        Vector2 originScreen,
        Camera? camera,
        float vpW,
        float vpH,
        bool is3DCam,
        Vector2 fallback)
    {
        if (!TryProjectToScreen(originWorld + axisOffsetWorld, camera, vpW, vpH, is3DCam, out Vector2 tipScreen))
            return fallback;
        Vector2 delta = tipScreen - originScreen;
        float lenSq = delta.LengthSquared();
        return lenSq > 1e-4f ? delta / MathF.Sqrt(lenSq) : fallback;
    }

    private static bool TryProjectToScreen(Vector3 worldPos, Camera? camera, float vpW, float vpH, bool isPerspective, out Vector2 screen)
    {
        if (camera is null)
        {
            screen = new Vector2(worldPos.X, worldPos.Y);
            return true;
        }

        Vector4 clip = Vector4.Transform(new Vector4(worldPos, 1.0f), camera.ViewProj);
        if (isPerspective && clip.W <= 1e-5f)
        {
            screen = Vector2.Zero;
            return false;
        }

        if (MathF.Abs(clip.W) > 1e-6f && clip.W != 1.0f)
            clip /= clip.W;

        screen = new Vector2(
            (clip.X * 0.5f + 0.5f) * vpW,
            (0.5f - clip.Y * 0.5f) * vpH);
        return float.IsFinite(screen.X) && float.IsFinite(screen.Y);
    }

    private static bool TryScreenToWorld2D(Camera? camera, Vector2 pointer, float vpW, float vpH, out Vector2 world)
    {
        if (camera is null)
        {
            world = pointer;
            return true;
        }

        if (!Matrix4x4.Invert(camera.ViewProj, out Matrix4x4 inv))
        {
            world = Vector2.Zero;
            return false;
        }

        var clip = new Vector4(
            pointer.X / vpW * 2.0f - 1.0f,
            1.0f - pointer.Y / vpH * 2.0f,
            0.0f,
            1.0f);
        Vector4 res = Vector4.Transform(clip, inv);
        if (MathF.Abs(res.W) > 1e-6f && res.W != 1.0f)
            res /= res.W;
        world = new Vector2(res.X, res.Y);
        return true;
    }

    private static bool TryComputeRay(Camera? camera, Vector2 pointer, float vpW, float vpH, out Vector3 origin, out Vector3 direction)
    {
        if (camera is null || !Matrix4x4.Invert(camera.ViewProj, out Matrix4x4 inv))
        {
            origin = Vector3.Zero;
            direction = -Vector3.UnitZ;
            return false;
        }

        float ndcX = pointer.X / vpW * 2.0f - 1.0f;
        float ndcY = 1.0f - pointer.Y / vpH * 2.0f;
        Vector4 near = Vector4.Transform(new Vector4(ndcX, ndcY, 0.0f, 1.0f), inv);
        Vector4 far = Vector4.Transform(new Vector4(ndcX, ndcY, 1.0f, 1.0f), inv);
        if (MathF.Abs(near.W) < 1e-9f || MathF.Abs(far.W) < 1e-9f)
        {
            origin = camera.Position;
            direction = camera.Direction == Vector3.Zero ? -Vector3.UnitZ : Vector3.Normalize(camera.Direction);
            return false;
        }

        Vector3 from = new Vector3(near.X, near.Y, near.Z) / near.W;
        Vector3 to = new Vector3(far.X, far.Y, far.Z) / far.W;
        Vector3 delta = to - from;
        origin = from;
        direction = delta.LengthSquared() > 1e-12f ? Vector3.Normalize(delta) : -Vector3.UnitZ;
        return true;
    }

    private static float RayPointDistance(Vector3 origin, Vector3 dir, Vector3 point)
    {
        Vector3 toPoint = point - origin;
        float t = MathF.Max(0.0f, Vector3.Dot(toPoint, dir));
        Vector3 closest = origin + dir * t;
        return Vector3.Distance(closest, point);
    }

    private static (double X, double Y) ComputeUnitsPerPixel(Vector3 worldPos, Camera? camera, float vpW, float vpH, bool isPerspective)
    {
        if (camera is null)
            return (1.0, 1.0);

        if (camera is Camera2D cam2D)
        {
            double ux = Math.Abs(cam2D.ViewSize.X * cam2D.Zoom) / Math.Max(1.0f, vpW);
            double uy = Math.Abs(cam2D.ViewSize.Y * cam2D.Zoom) / Math.Max(1.0f, vpH);
            return (ux > 0.0 && double.IsFinite(ux) ? ux : 1.0, uy > 0.0 && double.IsFinite(uy) ? uy : 1.0);
        }

        Vector4 clip = Vector4.Transform(new Vector4(worldPos, 1.0f), camera.ViewProj);
        if ((isPerspective && clip.W <= 1e-5f) || MathF.Abs(clip.W) <= 1e-6f)
            return (1.0, 1.0);

        if (!Matrix4x4.Invert(camera.ViewProj, out Matrix4x4 inv))
            return (1.0, 1.0);

        float ndcX = clip.X / clip.W;
        float ndcY = clip.Y / clip.W;
        float ndcZ = clip.Z / clip.W;

        Vector4 stepXClip = Vector4.Transform(new Vector4(ndcX + 2.0f / vpW, ndcY, ndcZ, 1.0f), inv);
        Vector4 stepYClip = Vector4.Transform(new Vector4(ndcX, ndcY - 2.0f / vpH, ndcZ, 1.0f), inv);
        if (MathF.Abs(stepXClip.W) <= 1e-6f || MathF.Abs(stepYClip.W) <= 1e-6f)
            return (1.0, 1.0);

        var stepXWorld = new Vector3(stepXClip.X, stepXClip.Y, stepXClip.Z) / stepXClip.W;
        var stepYWorld = new Vector3(stepYClip.X, stepYClip.Y, stepYClip.Z) / stepYClip.W;
        double dx = Vector3.Distance(worldPos, stepXWorld);
        double dy = Vector3.Distance(worldPos, stepYWorld);
        return (dx > 0.0 && double.IsFinite(dx) ? dx : 1.0, dy > 0.0 && double.IsFinite(dy) ? dy : 1.0);
    }

    private static double ExtractYawDegrees(Quaternion q)
    {
        ExtractYawPitchRollRadians(q, out float yawRad, out _, out _);
        return yawRad * (180.0 / Math.PI);
    }

    private static void ExtractYawPitchRollRadians(Quaternion q, out float yaw, out float pitch, out float roll)
    {
        Matrix4x4 m = Matrix4x4.CreateFromQuaternion(Quaternion.Normalize(q));
        float sinPitch = Math.Clamp(-m.M32, -1.0f, 1.0f);
        pitch = MathF.Asin(sinPitch);

        if (MathF.Abs(sinPitch) < 0.9998f)
        {
            yaw = MathF.Atan2(m.M31, m.M33);
            roll = MathF.Atan2(m.M12, m.M22);
        }
        else
        {
            yaw = MathF.Atan2(-m.M13, m.M11);
            roll = 0.0f;
        }
    }
}
#pragma warning restore IL2070, IL2075, IL2026, IL2067, IL2072
