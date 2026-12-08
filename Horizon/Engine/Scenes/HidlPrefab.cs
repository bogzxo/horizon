using System.Numerics;
using System.Text;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.HIDL;
using Horizon.HIDL.Runtime;

namespace Horizon.Engine;

/// <summary>Parsed declarative <c>.prefab.hor</c> asset containing a reusable entity subtree.</summary>
public sealed class HidlPrefabSpec
{
    public string Name { get; init; } = string.Empty;
    public HidlEntitySpec Root { get; init; } = new();
}

/// <summary>
/// Declarative <c>.prefab.hor</c> prefab serializer, parser, and instantiator supporting
/// nested entity trees, components, and per-instance transform/property overrides.
/// </summary>
public static class HidlPrefab
{
    /// <summary>Serializes <paramref name="root"/> into human-readable <c>.prefab.hor</c> HIDL source.</summary>
    public static string Serialize(Entity root, string? prefabName = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        int count = 0;
        HIDLObject entityObj = HidlScene.SerializeEntity(root, ref count);
        string name = !string.IsNullOrWhiteSpace(prefabName)
            ? prefabName
            : (!string.IsNullOrWhiteSpace(root.Name) ? root.Name : root.GetType().Name);

        var prefabObj = new HIDLObject()
            .Add("name", name)
            .Add("root", entityObj);

        return new HIDLDocument()
            .Comment("Horizon declarative prefab (.prefab.hor)")
            .Define("prefab")
            .Let("prefab", prefabObj)
            .Write();
    }

    /// <summary>Writes <paramref name="root"/> to a UTF-8 <c>.prefab.hor</c> file on disk.</summary>
    public static void Save(Entity root, string path, string? prefabName = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        ArgumentException.ThrowIfNullOrWhiteSpace(path);

        string full = Path.GetFullPath(path);
        if (Path.GetDirectoryName(full) is { Length: > 0 } dir)
            Directory.CreateDirectory(dir);

        string code = Serialize(root, prefabName ?? Path.GetFileNameWithoutExtension(full));
        File.WriteAllText(full, code, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
    }

    /// <summary>Parses a <c>.prefab.hor</c> HIDL source string into a <see cref="HidlPrefabSpec"/>.</summary>
    public static HidlPrefabSpec Parse(string hidlCode)
    {
        ArgumentNullException.ThrowIfNull(hidlCode);

        var runtime = new HIDLRuntime { Output = null };
        (bool ok, IRuntimeValue _) = runtime.GenerateValue(hidlCode, out Dictionary<string, IRuntimeValue> declared);
        if (!ok)
            throw new FormatException("Failed to evaluate .prefab.hor HIDL prefab.");

        if (!declared.TryGetValue("prefab", out IRuntimeValue? val) || val is not ObjectValue prefabObj)
            throw new FormatException(".prefab.hor must declare `let prefab = { ... };`.");

        string name = prefabObj.Properties is not null && prefabObj.Properties.TryGetValue("name", out IRuntimeValue? nVal) && nVal is StringValue ns
            ? ns.Value
            : string.Empty;

        if (prefabObj.Properties is null || !prefabObj.Properties.TryGetValue("root", out IRuntimeValue? rootVal) || rootVal is not ObjectValue rootObj)
            throw new FormatException(".prefab.hor prefab object must contain a `root` entity block.");

        return new HidlPrefabSpec
        {
            Name = name,
            Root = HidlScene.ParseEntitySpec(rootObj)
        };
    }

    /// <summary>Loads and parses a <c>.prefab.hor</c> file from disk.</summary>
    public static HidlPrefabSpec Load(string path)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        return Parse(File.ReadAllText(path, Encoding.UTF8));
    }

    /// <summary>
    /// Instantiates a fresh copy of <paramref name="prefab"/> under <paramref name="parent"/>,
    /// applying optional name, position, and property overrides cleanly.
    /// </summary>
    public static Entity Instantiate(
        HidlPrefabSpec prefab,
        Entity parent,
        string? nameOverride = null,
        Vector2? positionOverride = null,
        IReadOnlyDictionary<string, object?>? propertyOverrides = null,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories = null,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories = null)
    {
        ArgumentNullException.ThrowIfNull(prefab);
        ArgumentNullException.ThrowIfNull(parent);

        Entity instance = HidlScene.InstantiateEntitySpec(parent, prefab.Root, entityFactories, componentFactories);
        if (!string.IsNullOrWhiteSpace(nameOverride))
            instance.Name = nameOverride;

        if (positionOverride is { } pos)
        {
            if (!instance.TryGetComponent(out TransformComponent2D t2))
                t2 = instance.AddComponent<TransformComponent2D>();
            t2.Position = pos;
            t2.Snap();
        }

        if (propertyOverrides is { Count: > 0 })
            HidlScene.ApplyPropertyOverrides(instance, propertyOverrides);

        return instance;
    }
}
