using System.Diagnostics.CodeAnalysis;
using System.Numerics;
using System.Reflection;
using System.Text;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.HIDL;
using Horizon.HIDL.Runtime;

namespace Horizon.Engine;

/// <summary>Parsed 2D transform block from a <c>.scene.hor</c> HIDL file.</summary>
public sealed record HidlTransform2DSpec(
    Vector2 Position,
    float Rotation,
    Vector2 Size,
    float ZOffset,
    Vector2? LocalScale = null,
    Rendering.Origin? Origin = null);

/// <summary>Parsed 3D transform block from a <c>.scene.hor</c> HIDL file.</summary>
public sealed record HidlTransform3DSpec(Vector3 Position, Quaternion Rotation, Vector3 Scale);

/// <summary>Parsed component block from a <c>.scene.hor</c> HIDL file.</summary>
public sealed class HidlComponentSpec
{
    public string TypeName { get; init; } = string.Empty;
    public Dictionary<string, object?> Properties { get; } = new(StringComparer.Ordinal);
}

/// <summary>Parsed entity node from a <c>.scene.hor</c> HIDL file.</summary>
public sealed class HidlEntitySpec
{
    public string Name { get; init; } = string.Empty;
    public string TypeName { get; init; } = string.Empty;
    public string Tag { get; init; } = string.Empty;
    public int Layer { get; init; }
    public bool Enabled { get; init; } = true;
    public HidlTransform2DSpec? Transform2D { get; set; }
    public HidlTransform3DSpec? Transform3D { get; set; }
    public Dictionary<string, object?> Properties { get; } = new(StringComparer.Ordinal);
    public List<HidlComponentSpec> Components { get; } = [];
    public List<HidlEntitySpec> Children { get; } = [];
}

/// <summary>Parsed declarative <c>.scene.hor</c> scene description.</summary>
public sealed class HidlSceneSpec
{
    public string Name { get; init; } = string.Empty;
    public string SceneType { get; init; } = string.Empty;
    public Dictionary<string, object?> Properties { get; } = new(StringComparer.Ordinal);
    public List<HidlEntitySpec> Entities { get; } = [];
}

/// <summary>
/// Declarative <c>.scene.hor</c> HIDL scene loader and serializer built cleanly on <see cref="Horizon.HIDL"/>.
/// Supports hierarchical entities, <see cref="TransformComponent2D"/>, <see cref="TransformComponent3D"/>,
/// <c>[Inspect]</c> properties, and AOT-safe entity/component factory registries.
/// </summary>
#pragma warning disable IL2070, IL2075, IL2026
public static class HidlScene
{
    private sealed class HidlEntityNode : Entity
    {
        public string SpawnedType { get; }

        public HidlEntityNode(string typeName, string name)
        {
            SpawnedType = typeName;
            Name = name;
        }
    }

    /// <summary>Serializes <paramref name="scene"/> and writes it as a UTF-8 <c>.scene.hor</c> file, returning the saved entity count.</summary>
    public static int Save(Scene scene, string path)
    {
        ArgumentNullException.ThrowIfNull(scene);
        ArgumentException.ThrowIfNullOrWhiteSpace(path);

        string fullPath = Path.GetFullPath(path);
        string? dir = Path.GetDirectoryName(fullPath);
        if (!string.IsNullOrEmpty(dir))
            Directory.CreateDirectory(dir);

        string text = Serialize(scene, out int entityCount);
        File.WriteAllText(fullPath, text, new UTF8Encoding(encoderShouldEmitUTF8Identifier: false));
        return entityCount;
    }

    /// <summary>Serializes <paramref name="scene"/> into human-readable <c>.scene.hor</c> HIDL source.</summary>
    public static string Serialize(Scene scene) => Serialize(scene, out _);

    /// <summary>Serializes <paramref name="scene"/> into <c>.scene.hor</c> HIDL source and reports how many entities were written.</summary>
    public static string Serialize(Scene scene, out int entityCount)
    {
        ArgumentNullException.ThrowIfNull(scene);
        string sceneName = !string.IsNullOrWhiteSpace(scene.Name) ? scene.Name : scene.GetType().Name;
        string sceneType = scene.GetType().FullName ?? scene.GetType().Name;
        return SerializeTree(scene, sceneName, sceneType, out entityCount);
    }

    internal static string SerializeTree(Entity root, string sceneName, string sceneType, out int entityCount)
    {
        ArgumentNullException.ThrowIfNull(root);
        int count = 0;
        var entityObjects = new List<HIDLObject>();

        IReadOnlyList<Entity> children = root.Children;
        for (int i = 0; i < children.Count; i++)
        {
            Entity child = children[i];
            if (child.IsDisposed)
                continue;

            entityObjects.Add(SerializeEntity(child, ref count));
        }

        var sceneObj = new HIDLObject()
            .Add("name", sceneName)
            .Add("scene_type", sceneType);

        HIDLObject? rootProps = SerializeInspectProperties(root);
        if (rootProps is { Count: > 0 })
            sceneObj.Add("properties", rootProps);

        sceneObj.Add("entities", entityObjects);

        entityCount = count;

        return new HIDLDocument()
            .Comment("Horizon declarative scene (.scene.hor)")
            .Define("scene")
            .Let("scene", sceneObj)
            .Write();
    }

    /// <summary>Parses a <c>.scene.hor</c> HIDL source string into a structured <see cref="HidlSceneSpec"/>.</summary>
    public static HidlSceneSpec Parse(string hidlCode)
    {
        ArgumentNullException.ThrowIfNull(hidlCode);

        var runtime = new HIDLRuntime { Output = null };
        (bool ok, IRuntimeValue _) = runtime.GenerateValue(hidlCode, out Dictionary<string, IRuntimeValue> declared);
        if (!ok)
            throw new FormatException("Failed to evaluate .scene.hor HIDL scene.");

        if (!declared.TryGetValue("scene", out IRuntimeValue? sceneVal) || sceneVal is not ObjectValue sceneObj)
            throw new FormatException(".scene.hor must declare `let scene = { ... };`.");

        string sceneName = ReadString(sceneObj, "name") ?? string.Empty;
        string sceneType = ReadString(sceneObj, "scene_type") ?? string.Empty;

        var spec = new HidlSceneSpec
        {
            Name = sceneName,
            SceneType = sceneType
        };

        if (TryGetProperty(sceneObj, "properties", out IRuntimeValue scenePropsVal) && scenePropsVal is ObjectValue scenePropsObj)
            ReadPropertyBag(scenePropsObj, spec.Properties);

        if (TryGetProperty(sceneObj, "entities", out IRuntimeValue entitiesVal) && entitiesVal is ListValue list)
        {
            foreach (IRuntimeValue item in list.Items)
            {
                if (item is ObjectValue entObj)
                    spec.Entities.Add(ParseEntitySpec(entObj));
            }
        }

        return spec;
    }

    /// <summary>Loads a <c>.scene.hor</c> file from disk and applies or instantiates entities into <paramref name="scene"/>.</summary>
    public static HidlSceneSpec LoadInto(
        Scene scene,
        string path,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories = null,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories = null)
    {
        ArgumentNullException.ThrowIfNull(scene);
        ArgumentException.ThrowIfNullOrWhiteSpace(path);

        string text = File.ReadAllText(path, Encoding.UTF8);
        HidlSceneSpec spec = Parse(text);
        ApplyToEntityTree(scene, spec, entityFactories, componentFactories);
        return spec;
    }

    /// <summary>Applies a parsed <see cref="HidlSceneSpec"/> onto <paramref name="root"/> cleanly on the simulation thread.</summary>
    public static void ApplyToEntityTree(
        Entity root,
        HidlSceneSpec spec,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories = null,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories = null)
    {
        ArgumentNullException.ThrowIfNull(root);
        ArgumentNullException.ThrowIfNull(spec);

        ApplyPropertyBag(root, spec.Properties);

        for (int i = 0; i < spec.Entities.Count; i++)
            ApplyEntitySpec(root, spec.Entities[i], entityFactories, componentFactories);
    }

    internal static HIDLObject SerializeEntity(Entity entity, ref int count)
    {
        count++;
        var obj = new HIDLObject()
            .Add("name", entity.Name is { Length: > 0 } n ? n : entity.GetType().Name)
            .Add("type", entity.GetType().FullName ?? entity.GetType().Name)
            .Add("enabled", entity.Enabled);

        if (!string.IsNullOrEmpty(entity.Tag))
            obj.Add("tag", entity.Tag);
        if (entity.Layer != 0)
            obj.Add("layer", entity.Layer);

        if (entity.TryGetComponent(out TransformComponent2D t2))
        {
            var t2Obj = new HIDLObject()
                .Add("pos", new Vector2Value(t2.Position))
                .Add("rotation", t2.Rotation)
                .Add("size", new Vector2Value(t2.Size))
                .Add("z_offset", t2.ZOffset);
            if (t2.LocalScale != Vector2.One)
                t2Obj.Add("scale", new Vector2Value(t2.LocalScale));
            if (t2.Origin != Rendering.Origin.Center)
                t2Obj.Add("origin", t2.Origin.ToString());
            obj.Add("transform_2d", t2Obj);
        }

        if (entity.TryGetComponent(out TransformComponent3D t3))
        {
            var t3Obj = new HIDLObject()
                .Add("pos", new Vector3Value(t3.Position))
                .Add("rotation", new Vector4Value(new Vector4(t3.Rotation.X, t3.Rotation.Y, t3.Rotation.Z, t3.Rotation.W)))
                .Add("scale", new Vector3Value(t3.Scale));
            obj.Add("transform_3d", t3Obj);
        }

        HIDLObject? entityProps = SerializeInspectProperties(entity);
        if (entityProps is { Count: > 0 })
            obj.Add("properties", entityProps);

        var compList = new List<HIDLObject>();
        IReadOnlyList<IGameComponent> components = entity.Components;
        for (int i = 0; i < components.Count; i++)
        {
            IGameComponent comp = components[i];
            if (comp is TransformComponent2D or TransformComponent3D)
                continue;

            var compObj = new HIDLObject()
                .Add("type", comp.GetType().FullName ?? comp.GetType().Name);
            HIDLObject? compProps = SerializeInspectProperties(comp);
            if (compProps is { Count: > 0 })
                compObj.Add("properties", compProps);
            compList.Add(compObj);
        }

        if (compList.Count > 0)
            obj.Add("components", compList);

        var childList = new List<HIDLObject>();
        IReadOnlyList<Entity> children = entity.Children;
        for (int i = 0; i < children.Count; i++)
        {
            Entity child = children[i];
            if (!child.IsDisposed)
                childList.Add(SerializeEntity(child, ref count));
        }

        if (childList.Count > 0)
            obj.Add("children", childList);

        return obj;
    }

    private static HIDLObject? SerializeInspectProperties(object target)
    {
        Type type = target.GetType();
        var propsObj = new HIDLObject();
        const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        foreach (FieldInfo f in type.GetFields(flags))
        {
            if (f.IsInitOnly || f.IsLiteral || f.GetCustomAttribute<HideInInspectorAttribute>() is not null)
                continue;

            bool explicitlyIncluded = f.GetCustomAttribute<InspectAttribute>() is not null;
            if (!explicitlyIncluded && !f.IsPublic)
                continue;

            if (TryToHidlValue(f.GetValue(target), out IRuntimeValue? val) && val is not null)
                propsObj.Add(f.Name, val);
        }

        foreach (PropertyInfo p in type.GetProperties(flags))
        {
            if (!p.CanRead || !p.CanWrite || p.GetIndexParameters().Length > 0)
                continue;
            if (p.GetCustomAttribute<HideInInspectorAttribute>() is not null)
                continue;

            bool explicitlyIncluded = p.GetCustomAttribute<InspectAttribute>() is not null;
            bool isPublic = (p.GetMethod?.IsPublic ?? false) && (p.SetMethod?.IsPublic ?? false);
            if (!explicitlyIncluded && !isPublic)
                continue;

            if (p.DeclaringType == typeof(Entity) || p.DeclaringType == typeof(GameComponent))
                continue;

            object? raw;
            try { raw = p.GetValue(target); }
            catch { continue; }

            if (TryToHidlValue(raw, out IRuntimeValue? val) && val is not null)
                propsObj.Add(p.Name, val);
        }

        return propsObj.Count > 0 ? propsObj : null;
    }

    private static bool TryToHidlValue(object? raw, out IRuntimeValue? val)
    {
        switch (raw)
        {
            case null:
                val = null;
                return false;
            case bool b:
                val = Values.Bool(b);
                return true;
            case int i:
                val = new NumberValue(i);
                return true;
            case uint u:
                val = new NumberValue(u);
                return true;
            case long l:
                val = new NumberValue(l);
                return true;
            case float f when float.IsFinite(f):
                val = new NumberValue(f);
                return true;
            case double d when double.IsFinite(d):
                val = new NumberValue((float)d);
                return true;
            case string s:
                val = new StringValue(s);
                return true;
            case Vector2 v2:
                val = new Vector2Value(v2);
                return true;
            case Vector3 v3:
                val = new Vector3Value(v3);
                return true;
            case Vector4 v4:
                val = new Vector4Value(v4);
                return true;
            case System.Drawing.Color col:
                val = new Vector4Value(new Vector4(col.R / 255.0f, col.G / 255.0f, col.B / 255.0f, col.A / 255.0f));
                return true;
            case Enum e:
                val = new StringValue(e.ToString());
                return true;
            default:
                val = null;
                return false;
        }
    }

    internal static HidlEntitySpec ParseEntitySpec(in ObjectValue obj)
    {
        var spec = new HidlEntitySpec
        {
            Name = ReadString(obj, "name") ?? string.Empty,
            TypeName = ReadString(obj, "type") ?? string.Empty,
            Tag = ReadString(obj, "tag") ?? string.Empty,
            Layer = (int)MathF.Round(ReadFloat(obj, "layer", 0.0f)),
            Enabled = ReadBool(obj, "enabled", defaultValue: true)
        };

        if (TryGetProperty(obj, "transform_2d", out IRuntimeValue t2Val) && t2Val is ObjectValue t2Obj)
        {
            Vector2 pos = ReadVector2(t2Obj, "pos", Vector2.Zero);
            float rot = ReadFloat(t2Obj, "rotation", 0.0f);
            Vector2 size = ReadVector2(t2Obj, "size", Vector2.One);
            float zOffset = ReadFloat(t2Obj, "z_offset", 0.0f);
            Vector2? localScale = TryGetProperty(t2Obj, "scale", out IRuntimeValue scVal) && scVal is Vector2Value sv ? sv.Value : null;
            Rendering.Origin? origin = ReadString(t2Obj, "origin") is { Length: > 0 } os && Enum.TryParse(os, ignoreCase: true, out Rendering.Origin parsedOrigin)
                ? parsedOrigin
                : null;
            spec.Transform2D = new HidlTransform2DSpec(pos, rot, size, zOffset, localScale, origin);
        }

        if (TryGetProperty(obj, "transform_3d", out IRuntimeValue t3Val) && t3Val is ObjectValue t3Obj)
        {
            Vector3 pos = ReadVector3(t3Obj, "pos", Vector3.Zero);
            Vector4 qVec = ReadVector4(t3Obj, "rotation", new Vector4(0, 0, 0, 1));
            var rot = new Quaternion(qVec.X, qVec.Y, qVec.Z, qVec.W);
            if (rot.LengthSquared() < 1e-6f) rot = Quaternion.Identity;
            else rot = Quaternion.Normalize(rot);
            Vector3 scale = ReadVector3(t3Obj, "scale", Vector3.One);
            spec.Transform3D = new HidlTransform3DSpec(pos, rot, scale);
        }

        if (TryGetProperty(obj, "properties", out IRuntimeValue propsVal) && propsVal is ObjectValue propsObj)
            ReadPropertyBag(propsObj, spec.Properties);

        if (TryGetProperty(obj, "components", out IRuntimeValue compsVal) && compsVal is ListValue compsList)
        {
            foreach (IRuntimeValue item in compsList.Items)
            {
                if (item is not ObjectValue compObj)
                    continue;

                var compSpec = new HidlComponentSpec
                {
                    TypeName = ReadString(compObj, "type") ?? string.Empty
                };
                if (TryGetProperty(compObj, "properties", out IRuntimeValue cpVal) && cpVal is ObjectValue cpObj)
                    ReadPropertyBag(cpObj, compSpec.Properties);

                spec.Components.Add(compSpec);
            }
        }

        if (TryGetProperty(obj, "children", out IRuntimeValue childrenVal) && childrenVal is ListValue childList)
        {
            foreach (IRuntimeValue item in childList.Items)
            {
                if (item is ObjectValue childObj)
                    spec.Children.Add(ParseEntitySpec(childObj));
            }
        }

        return spec;
    }

    internal static Entity InstantiateEntitySpec(
        Entity parent,
        HidlEntitySpec spec,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories) =>
        ApplyEntitySpecCore(parent, spec, entityFactories, componentFactories, reuseExistingByName: false);

    internal static void ApplyPropertyOverrides(object target, IReadOnlyDictionary<string, object?> overrides)
    {
        var bag = new Dictionary<string, object?>(StringComparer.Ordinal);
        foreach (KeyValuePair<string, object?> kvp in overrides)
            bag[kvp.Key] = kvp.Value;
        ApplyPropertyBag(target, bag);
    }

    private static void ApplyEntitySpec(
        Entity parent,
        HidlEntitySpec spec,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories) =>
        ApplyEntitySpecCore(parent, spec, entityFactories, componentFactories, reuseExistingByName: true);

    private static Entity ApplyEntitySpecCore(
        Entity parent,
        HidlEntitySpec spec,
        IReadOnlyDictionary<string, Func<Entity>>? entityFactories,
        IReadOnlyDictionary<string, Func<IGameComponent>>? componentFactories,
        bool reuseExistingByName)
    {
        Entity? target = null;
        if (reuseExistingByName && !string.IsNullOrEmpty(spec.Name))
        {
            IReadOnlyList<Entity> existing = parent.Children;
            for (int i = 0; i < existing.Count; i++)
            {
                if (!existing[i].IsDisposed && string.Equals(existing[i].Name, spec.Name, StringComparison.Ordinal))
                {
                    target = existing[i];
                    break;
                }
            }
        }

        if (target is null)
        {
            if (entityFactories is not null && !string.IsNullOrEmpty(spec.TypeName) && entityFactories.TryGetValue(spec.TypeName, out Func<Entity>? factory))
            {
                target = factory();
                if (!string.IsNullOrEmpty(spec.Name))
                    target.Name = spec.Name;
            }
            else if (HidlTypeRegistry.TryCreateEntity(spec.TypeName, out Entity? registered) && registered is not null)
            {
                target = registered;
                if (!string.IsNullOrEmpty(spec.Name))
                    target.Name = spec.Name;
            }
            else
            {
                target = new HidlEntityNode(spec.TypeName, spec.Name);
            }

            parent.AddEntity(target);
        }

        target.Enabled = spec.Enabled;
        if (!string.IsNullOrEmpty(spec.Tag))
            target.Tag = spec.Tag;
        if (spec.Layer != 0)
            target.Layer = spec.Layer;

        if (spec.Transform2D is { } t2Spec)
        {
            if (!target.TryGetComponent(out TransformComponent2D t2))
            {
                t2 = new TransformComponent2D();
                target.AddComponent(t2);
            }

            t2.Position = t2Spec.Position;
            t2.Rotation = t2Spec.Rotation;
            t2.Size = t2Spec.Size;
            t2.ZOffset = t2Spec.ZOffset;
            if (t2Spec.LocalScale is { } ls)
                t2.LocalScale = ls;
            if (t2Spec.Origin is { } orig)
                t2.Origin = orig;
            t2.Snap();
        }

        if (spec.Transform3D is { } t3Spec)
        {
            if (!target.TryGetComponent(out TransformComponent3D t3))
            {
                t3 = new TransformComponent3D();
                target.AddComponent(t3);
            }

            t3.Position = t3Spec.Position;
            t3.Rotation = t3Spec.Rotation;
            t3.Scale = t3Spec.Scale;
        }

        ApplyPropertyBag(target, spec.Properties);

        for (int i = 0; i < spec.Components.Count; i++)
        {
            HidlComponentSpec compSpec = spec.Components[i];
            IGameComponent? comp = FindComponentByType(target, compSpec.TypeName);
            if (comp is null)
            {
                if (componentFactories is not null && componentFactories.TryGetValue(compSpec.TypeName, out Func<IGameComponent>? factory))
                {
                    comp = factory();
                    target.AddComponent(comp);
                }
                else if (HidlTypeRegistry.TryCreateComponent(compSpec.TypeName, out IGameComponent? registeredComp) && registeredComp is not null)
                {
                    comp = registeredComp;
                    target.AddComponent(comp);
                }
            }

            if (comp is not null)
                ApplyPropertyBag(comp, compSpec.Properties);
        }

        for (int i = 0; i < spec.Children.Count; i++)
            ApplyEntitySpecCore(target, spec.Children[i], entityFactories, componentFactories, reuseExistingByName);

        return target;
    }

    private static void TrySetEntityName(Entity entity, string name)
    {
        PropertyInfo? prop = typeof(Entity).GetProperty(nameof(Entity.Name), BindingFlags.Instance | BindingFlags.Public);
        if (prop is not null && prop.CanWrite)
            prop.SetValue(entity, name);
    }

    private static IGameComponent? FindComponentByType(Entity entity, string typeName)
    {
        if (string.IsNullOrWhiteSpace(typeName))
            return null;

        IReadOnlyList<IGameComponent> list = entity.Components;
        for (int i = 0; i < list.Count; i++)
        {
            Type t = list[i].GetType();
            if (string.Equals(t.FullName, typeName, StringComparison.Ordinal) ||
                string.Equals(t.Name, typeName, StringComparison.Ordinal))
            {
                return list[i];
            }
        }
        return null;
    }

    private static void ReadPropertyBag(in ObjectValue obj, Dictionary<string, object?> target)
    {
        if (obj.Properties is null)
            return;

        foreach (KeyValuePair<string, IRuntimeValue> kvp in obj.Properties)
        {
            target[kvp.Key] = kvp.Value switch
            {
                BooleanValue b => b.Value,
                NumberValue n => n.Value,
                StringValue s => s.Value,
                Vector2Value v2 => v2.Value,
                Vector3Value v3 => v3.Value,
                Vector4Value v4 => v4.Value,
                _ => null
            };
        }
    }

    private static void ApplyPropertyBag(object target, Dictionary<string, object?> props)
    {
        if (props.Count == 0)
            return;

        Type type = target.GetType();
        const BindingFlags flags = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;

        foreach (KeyValuePair<string, object?> kvp in props)
        {
            if (kvp.Value is null)
                continue;

            FieldInfo? f = type.GetField(kvp.Key, flags);
            if (f is not null && !f.IsInitOnly && !f.IsLiteral && TryConvertValue(kvp.Value, f.FieldType, out object? convertedField))
            {
                try { f.SetValue(target, convertedField); } catch { }
                continue;
            }

            PropertyInfo? p = type.GetProperty(kvp.Key, flags);
            if (p is not null && p.CanWrite && TryConvertValue(kvp.Value, p.PropertyType, out object? convertedProp))
            {
                try { p.SetValue(target, convertedProp); } catch { }
            }
        }
    }

    private static bool TryConvertValue(object raw, Type targetType, out object? converted)
    {
        Type t = Nullable.GetUnderlyingType(targetType) ?? targetType;

        if (t.IsInstanceOfType(raw))
        {
            converted = raw;
            return true;
        }

        if (raw is float num)
        {
            if (t == typeof(int)) { converted = (int)MathF.Round(num); return true; }
            if (t == typeof(long)) { converted = (long)MathF.Round(num); return true; }
            if (t == typeof(double)) { converted = (double)num; return true; }
            if (t == typeof(float)) { converted = num; return true; }
            if (t == typeof(byte)) { converted = (byte)Math.Clamp((int)MathF.Round(num), 0, 255); return true; }
            if (t == typeof(short)) { converted = (short)MathF.Round(num); return true; }
            if (t == typeof(uint)) { converted = (uint)Math.Max(0, MathF.Round(num)); return true; }
        }

        if (t == typeof(System.Drawing.Color) && raw is Vector4 cv)
        {
            converted = System.Drawing.Color.FromArgb(
                Math.Clamp((int)MathF.Round(cv.W * 255.0f), 0, 255),
                Math.Clamp((int)MathF.Round(cv.X * 255.0f), 0, 255),
                Math.Clamp((int)MathF.Round(cv.Y * 255.0f), 0, 255),
                Math.Clamp((int)MathF.Round(cv.Z * 255.0f), 0, 255));
            return true;
        }

        if (t.IsEnum && raw is string s && Enum.TryParse(t, s, ignoreCase: true, out object? enumVal))
        {
            converted = enumVal;
            return true;
        }

        converted = null;
        return false;
    }

    private static bool TryGetProperty(in ObjectValue obj, string key, out IRuntimeValue value)
    {
        if (obj.Properties is not null && obj.Properties.TryGetValue(key, out value!))
            return true;

        value = null!;
        return false;
    }

    private static string? ReadString(in ObjectValue obj, string key) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is StringValue s ? s.Value : null;

    private static bool ReadBool(in ObjectValue obj, string key, bool defaultValue) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is BooleanValue b ? b.Value : defaultValue;

    private static float ReadFloat(in ObjectValue obj, string key, float defaultValue) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is NumberValue n ? n.Value : defaultValue;

    private static Vector2 ReadVector2(in ObjectValue obj, string key, Vector2 defaultValue) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is Vector2Value v ? v.Value : defaultValue;

    private static Vector3 ReadVector3(in ObjectValue obj, string key, Vector3 defaultValue) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is Vector3Value v ? v.Value : defaultValue;

    private static Vector4 ReadVector4(in ObjectValue obj, string key, Vector4 defaultValue) =>
        TryGetProperty(obj, key, out IRuntimeValue val) && val is Vector4Value v ? v.Value : defaultValue;
}
#pragma warning restore IL2070, IL2075, IL2026
