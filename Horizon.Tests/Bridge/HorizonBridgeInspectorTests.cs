using System.Numerics;
using System.Runtime.CompilerServices;
using System.Text.Json.Nodes;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Engine.Bridge;
#if DEBUG
using Horizon.Engine.Debugging;
#endif

namespace Horizon.Tests.Bridge;

#if DEBUG
public class HorizonBridgeInspectorTests
{
    private enum SampleMode { Idle, Run, Jump }

    private struct NestedStats
    {
        public int Level;
        [Inspect(0.0f, 10.0f)] public float Multiplier;
    }

    private sealed class NestedSettings
    {
        public string Label { get; set; } = "default";
        public NestedStats Stats;
    }

    private sealed class SampleComponent : GameComponent
    {
        public bool ActiveFlag = true;
        public int Counter { get; set; } = 7;

        [Inspect(0.0f, 250.0f)]
        private float speed = 42.5f;

        [Inspect(Color = true)]
        public Vector4 Accent = new(0.2f, 0.4f, 0.8f, 1.0f);

        public Vector2 Position = new(10.0f, 20.0f);
        public SampleMode Mode { get; set; } = SampleMode.Run;
        public string InitOnly { get; init; } = "fixed";

        [HideInInspector]
        public int HiddenSecret = 999;

        private int unexposedPrivate = 123;

        public NestedSettings Settings { get; } = new()
        {
            Label = "inner",
            Stats = new NestedStats { Level = 3, Multiplier = 1.5f }
        };

        public List<int> Scores { get; } = [10, 20, 30];

        public float ReadSpeed() => speed;
        public int ReadUnexposed() => unexposedPrivate;
    }

    private sealed class SampleEntity : Entity
    {
        public SampleEntity(string name) => Name = name;
    }

    [Fact]
    public void Weak_registry_assigns_stable_ids_and_allows_garbage_collection()
    {
        var session = new SampleEntity("Session");
        var inspector = new SkylineBridgeService(session);
        var comp = new SampleComponent { Name = "HeroComp" };

        long id1 = inspector.GetOrAssignId(comp);
        long id2 = inspector.GetOrAssignId(comp);
        Assert.True(id1 > 0);
        Assert.Equal(id1, id2);
        Assert.True(inspector.TryResolve(id1, out object? resolved));
        Assert.Same(comp, resolved);

        long transientId = AllocateTransientAndForget(inspector);
        GC.Collect();
        GC.WaitForPendingFinalizers();
        GC.Collect();

        Assert.False(inspector.TryResolve(transientId, out _));
    }

    [MethodImpl(MethodImplOptions.NoInlining)]
    private static long AllocateTransientAndForget(SkylineBridgeService inspector)
    {
        var temp = new SampleEntity("Transient");
        return inspector.GetOrAssignId(temp);
    }

    [Fact]
    public void Disposed_entity_is_not_resolved()
    {
        var session = new SampleEntity("Session");
        var inspector = new SkylineBridgeService(session);
        var entity = new SampleEntity("DisposedOne");
        long id = inspector.GetOrAssignId(entity);
        Assert.True(inspector.TryResolve(id, out _));

        entity.Dispose();
        Assert.False(inspector.TryResolve(id, out _));
    }

    [Fact]
    public void BuildEntityTree_serializes_hierarchy_and_components()
    {
        var root = new SampleEntity("Root");
        var inspector = new SkylineBridgeService(root);
        var comp = root.AddComponent(new SampleComponent { Name = "Mover" });
        var child = root.AddEntity(new SampleEntity("Child"));
        child.Enabled = false;

        JsonObject tree = inspector.BuildEntityTree(root, "TestScene");
        Assert.Equal("scene_tree", HorizonBridgeProtocol.TryGetString(tree, "type"));
        Assert.Equal("TestScene", HorizonBridgeProtocol.TryGetString(tree, "sceneName"));

        var rootNode = tree["root"] as JsonObject;
        Assert.NotNull(rootNode);
        Assert.Equal("Root", HorizonBridgeProtocol.TryGetString(rootNode!, "name"));

        var comps = rootNode!["components"] as JsonArray;
        Assert.NotNull(comps);
        Assert.Single(comps!);
        Assert.Equal(inspector.GetOrAssignId(comp), HorizonBridgeProtocol.TryGetInt64((JsonObject)comps![0]!, "id"));
        Assert.Equal("Mover", HorizonBridgeProtocol.TryGetString((JsonObject)comps[0]!, "name"));

        var children = rootNode["children"] as JsonArray;
        Assert.NotNull(children);
        Assert.Single(children!);
        Assert.Equal("Child", HorizonBridgeProtocol.TryGetString((JsonObject)children![0]!, "name"));
        Assert.False(HorizonBridgeProtocol.TryGetBool((JsonObject)children[0]!, "enabled", true));
    }

    [Fact]
    public void InspectObject_and_ApplySetMember_support_attributes_drilldown_and_struct_writeback()
    {
        var session = new SampleEntity("Session");
        var inspector = new SkylineBridgeService(session);
        var comp = new SampleComponent { Name = "Hero" };
        long id = inspector.GetOrAssignId(comp);

        JsonObject inspected = inspector.InspectObject(id);
        Assert.Equal("object_inspected", HorizonBridgeProtocol.TryGetString(inspected, "type"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(inspected, "found", false));

        var members = inspected["members"] as JsonArray;
        Assert.NotNull(members);

        JsonObject? FindMember(JsonArray arr, string name) =>
            arr.OfType<JsonObject>().FirstOrDefault(m => HorizonBridgeProtocol.TryGetString(m, "name") == name);

        Assert.Null(FindMember(members!, "HiddenSecret"));
        Assert.Null(FindMember(members!, "unexposedPrivate"));

        JsonObject? speedMember = FindMember(members!, "speed");
        Assert.NotNull(speedMember);
        Assert.Equal("float", HorizonBridgeProtocol.TryGetString(speedMember!, "kind"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(speedMember!, "writable", false));
        Assert.True(HorizonBridgeProtocol.TryGetBool(speedMember!, "hasRange", false));
        Assert.Equal(0.0f, HorizonBridgeProtocol.TryGetSingle(speedMember!, "min"));
        Assert.Equal(250.0f, HorizonBridgeProtocol.TryGetSingle(speedMember!, "max"));

        JsonObject? accentMember = FindMember(members!, "Accent");
        Assert.NotNull(accentMember);
        Assert.Equal("color", HorizonBridgeProtocol.TryGetString(accentMember!, "kind"));

        JsonObject? modeMember = FindMember(members!, "Mode");
        Assert.NotNull(modeMember);
        Assert.Equal("enum", HorizonBridgeProtocol.TryGetString(modeMember!, "kind"));
        Assert.Equal(["Idle", "Run", "Jump"], (modeMember!["enumNames"] as JsonArray)!.Select(n => n!.GetValue<string>()));

        JsonObject? initOnlyMember = FindMember(members!, "InitOnly");
        Assert.NotNull(initOnlyMember);
        Assert.False(HorizonBridgeProtocol.TryGetBool(initOnlyMember!, "writable", true));

        // Mutate via queue on simulated sim thread
        JsonObject? setRes = null;
        inspector.EnqueueMutation(() => setRes = inspector.ApplySetMember(id, null, "speed", JsonValue.Create(137.5f)));
        Assert.Equal(1, inspector.PendingMutationCount);
        Assert.Equal(1, inspector.DrainPendingMutations());
        Assert.True(HorizonBridgeProtocol.TryGetBool(setRes!, "ok", false));
        Assert.Equal(137.5f, comp.ReadSpeed());

        // Enum & Vector2 mutation
        JsonObject vecRes = inspector.ApplySetMember(id, null, "Position", new JsonObject { ["x"] = 55.0f, ["y"] = 66.0f });
        Assert.True(HorizonBridgeProtocol.TryGetBool(vecRes, "ok", false));
        Assert.Equal(new Vector2(55.0f, 66.0f), comp.Position);

        JsonObject enumRes = inspector.ApplySetMember(id, null, "Mode", JsonValue.Create("Jump"));
        Assert.True(HorizonBridgeProtocol.TryGetBool(enumRes, "ok", false));
        Assert.Equal(SampleMode.Jump, comp.Mode);

        // Nested struct write-back through path ["Settings", "Stats"]
        JsonObject nestedInspect = inspector.InspectObject(id, ["Settings", "Stats"]);
        Assert.True(HorizonBridgeProtocol.TryGetBool(nestedInspect, "found", false));
        JsonObject structSet = inspector.ApplySetMember(id, ["Settings", "Stats"], "Level", JsonValue.Create(9));
        Assert.True(HorizonBridgeProtocol.TryGetBool(structSet, "ok", false));
        Assert.Equal(9, comp.Settings.Stats.Level);

        // Collection drill-down & write
        JsonObject listInspect = inspector.InspectObject(id, ["Scores"]);
        var listMembers = listInspect["members"] as JsonArray;
        Assert.Equal(3, listMembers!.Count);
        JsonObject listSet = inspector.ApplySetMember(id, ["Scores"], "[1]", JsonValue.Create(222));
        Assert.True(HorizonBridgeProtocol.TryGetBool(listSet, "ok", false));
        Assert.Equal(222, comp.Scores[1]);

        // ClearCache refreshes safely
        Inspectable.ClearCache();
        Assert.NotEmpty(Inspectable.MembersOf(typeof(SampleComponent)));
    }
}
#endif
