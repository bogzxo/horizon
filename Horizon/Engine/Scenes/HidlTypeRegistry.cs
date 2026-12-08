using System.Collections.Concurrent;
using System.Numerics;

using Horizon.Audio;
using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Core.Timing;
using Horizon.Physics;
using Horizon.Rendering;
using Horizon.Rendering.Primitives;
using Horizon.Rendering.Spriting;
using Horizon.Rendering.Spriting.Components;
using Horizon.Rendering.Text;

namespace Horizon.Engine;

/// <summary>Generic concrete <see cref="GameObject"/> used for scene/prefab authored entities that compose behavior via components.</summary>
public sealed class SceneNode2D : GameObject
{
    public SceneNode2D()
    {
        AddComponent<TransformComponent2D>();
    }

    public SceneNode2D(string name) : this()
    {
        Name = name;
    }
}

/// <summary>Descriptor for a registered NativeAOT-safe component factory available in scenes, prefabs, and Hex's Add Component menu.</summary>
public readonly record struct RegisteredComponentInfo(string FullName, string ShortName, string Category);

/// <summary>
/// Global NativeAOT-safe registry mapping entity and component type names to factory delegates for
/// <see cref="HidlScene"/>, <see cref="HidlPrefab"/>, and editor Add Component / Create Preset commands.
/// </summary>
public static class HidlTypeRegistry
{
    private readonly record struct ComponentEntry(RegisteredComponentInfo Info, Func<IGameComponent> Factory);

    private static readonly ConcurrentDictionary<string, Func<Entity>> _entities = new(StringComparer.Ordinal);
    private static readonly ConcurrentDictionary<string, ComponentEntry> _components = new(StringComparer.Ordinal);
    private static readonly List<RegisteredComponentInfo> _componentCatalog = [];
    private static readonly Lock _catalogLock = new();

    static HidlTypeRegistry()
    {
        RegisterBuiltIns();
    }

    private static void RegisterBuiltIns()
    {
        // Entities
        RegisterEntity<SceneNode2D>(() => new SceneNode2D());
        RegisterEntity<Sprite>(() => new Sprite(new Vector2(64.0f, 64.0f)));
        RegisterEntity<Camera2D>(() => new Camera2D(new Vector2(1280.0f, 720.0f)));
        RegisterEntity<PrimitiveRenderer>(() => new PrimitiveRenderer());

        // 2D Core & Transform
        RegisterComponent<TransformComponent2D>(() => new TransformComponent2D(), "Core");
        RegisterComponent<TimerScheduler>(() => new TimerScheduler(), "Core");

        // 2D Rendering & Animation
        RegisterComponent<SpriteRendererComponent>(() => new SpriteRendererComponent(), "Rendering 2D");
        RegisterComponent<SpriteAnimatorComponent>(() => new SpriteAnimatorComponent(), "Rendering 2D");
        RegisterComponent<Text2DComponent>(() => new Text2DComponent(), "Rendering 2D");

        // 2D Camera
        RegisterComponent<Camera2DController>(() => new Camera2DController(), "Camera");

        // 2D Audio
        RegisterComponent<AudioSource2D>(() => new AudioSource2D(), "Audio");
        RegisterComponent<AudioListener2D>(() => new AudioListener2D(), "Audio");

        // 2D Physics
        RegisterComponent<PhysicsBodyComponent2D>(() => new PhysicsBodyComponent2D(), "Physics 2D");
        RegisterComponent<PhysicsWorld>(() => new PhysicsWorld(), "Physics 2D");
    }

    /// <summary>Registers an entity factory under both its full name and short name.</summary>
    public static void RegisterEntity<T>(Func<T> factory) where T : Entity
    {
        ArgumentNullException.ThrowIfNull(factory);
        Type t = typeof(T);
        Func<Entity> boxed = () => factory();
        _entities[t.Name] = boxed;
        if (t.FullName is { Length: > 0 } full)
            _entities[full] = boxed;
    }

    /// <summary>Registers a component factory under both its full name and short name.</summary>
    public static void RegisterComponent<T>(Func<T> factory, string category = "Gameplay") where T : IGameComponent
    {
        ArgumentNullException.ThrowIfNull(factory);
        Type t = typeof(T);
        string full = t.FullName ?? t.Name;
        var info = new RegisteredComponentInfo(full, t.Name, category);
        var entry = new ComponentEntry(info, () => factory());

        bool added = _components.TryAdd(full, entry);
        _components[full] = entry;
        _components[t.Name] = entry;

        if (added)
        {
            lock (_catalogLock)
            {
                _componentCatalog.Add(info);
            }
        }
    }

    public static bool TryCreateEntity(string typeName, out Entity? entity)
    {
        if (!string.IsNullOrWhiteSpace(typeName) && _entities.TryGetValue(typeName, out Func<Entity>? factory))
        {
            entity = factory();
            return true;
        }

        entity = null;
        return false;
    }

    public static bool TryCreateComponent(string typeName, out IGameComponent? component)
    {
        if (!string.IsNullOrWhiteSpace(typeName) && _components.TryGetValue(typeName, out ComponentEntry entry))
        {
            component = entry.Factory();
            return true;
        }

        component = null;
        return false;
    }

    /// <summary>Returns a snapshot of all registered component types for editor Add Component menus.</summary>
    public static RegisteredComponentInfo[] GetRegisteredComponents()
    {
        lock (_catalogLock)
        {
            return [.. _componentCatalog];
        }
    }

    /// <summary>Creates a ready-to-use 2D entity from a named preset ("Empty", "Sprite2D", "Camera2D", "PhysicsBody2D", "AudioSource2D", "Text2D").</summary>
    public static Entity CreatePreset(string presetName, string? entityName = null)
    {
        string key = (presetName ?? "Empty").Trim();
        switch (key.ToLowerInvariant())
        {
            case "sprite2d":
            case "sprite":
            {
                var node = new SceneNode2D(entityName ?? "Sprite2D");
                node.GetComponent<TransformComponent2D>()!.Size = new Vector2(64.0f, 64.0f);
                node.AddComponent<SpriteRendererComponent>();
                return node;
            }
            case "animatedsprite2d":
            {
                var node = new SceneNode2D(entityName ?? "AnimatedSprite2D");
                node.GetComponent<TransformComponent2D>()!.Size = new Vector2(64.0f, 64.0f);
                node.AddComponent<SpriteRendererComponent>();
                node.AddComponent<SpriteAnimatorComponent>();
                return node;
            }
            case "camera2d":
            case "camera":
            {
                var cam = new Camera2D(new Vector2(1280.0f, 720.0f)) { Name = entityName ?? "Camera2D" };
                cam.AddComponent<Camera2DController>();
                return cam;
            }
            case "physicsbody2d":
            case "rigidbody2d":
            {
                var node = new SceneNode2D(entityName ?? "PhysicsBody2D");
                node.GetComponent<TransformComponent2D>()!.Size = new Vector2(48.0f, 48.0f);
                var body = node.AddComponent<PhysicsBodyComponent2D>();
                body.CreateRectangularFixture(Vector2.Zero, new Vector2(48.0f, 48.0f));
                return node;
            }
            case "audiosource2d":
            case "audio":
            {
                var node = new SceneNode2D(entityName ?? "AudioSource2D");
                node.AddComponent<AudioSource2D>();
                return node;
            }
            case "text2d":
            case "text":
            {
                var node = new SceneNode2D(entityName ?? "Text2D");
                var text = node.AddComponent<Text2DComponent>();
                text.Text = "Text";
                return node;
            }
            default:
                return new SceneNode2D(entityName ?? "Entity");
        }
    }
}
