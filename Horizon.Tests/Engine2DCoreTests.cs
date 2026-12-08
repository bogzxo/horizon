using System.Drawing;
using System.Numerics;

using Horizon.Audio;
using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Core.Timing;
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.Rendering.Primitives;
using Horizon.Rendering.Spriting;
using Horizon.Rendering.Spriting.Components;
using Horizon.Rendering.Text;

using Xunit;

namespace Horizon.Tests;

public sealed class Engine2DCoreTests
{
    private sealed class LifecycleEntity : Entity
    {
        public int EnableCount { get; private set; }
        public int DisableCount { get; private set; }

        public LifecycleEntity(string name) => Name = name;

        public override void OnEnable() => EnableCount++;
        public override void OnDisable() => DisableCount++;
    }

    [Fact]
    public void Transform2D_hierarchy_composes_position_rotation_scale_and_preserves_world_on_reparent()
    {
        var root = new SceneNode2D("Root");
        var child = new SceneNode2D("Child");
        var grand = new SceneNode2D("Grand");
        root.AddEntity(child);
        child.AddEntity(grand);

        TransformComponent2D rt = root.GetComponent<TransformComponent2D>()!;
        TransformComponent2D ct = child.GetComponent<TransformComponent2D>()!;
        TransformComponent2D gt = grand.GetComponent<TransformComponent2D>()!;

        rt.Position = new Vector2(100.0f, 50.0f);
        rt.Rotation = 90.0f;
        rt.LocalScale = new Vector2(2.0f, 2.0f);

        ct.Position = new Vector2(10.0f, 0.0f); // rotated 90 deg * 2 scale => (0, +20)
        ct.Rotation = 45.0f;

        Assert.Equal(100.0f, ct.WorldPosition.X, 2);
        Assert.Equal(70.0f, ct.WorldPosition.Y, 2);
        Assert.Equal(135.0f, ct.WorldRotation, 2);
        Assert.Equal(new Vector2(2.0f, 2.0f), ct.WorldScale);

        // Moving grandparent automatically invalidates grandchild
        gt.Position = new Vector2(5.0f, 0.0f);
        Vector2 beforeGrand = gt.WorldPosition;
        rt.Position = new Vector2(200.0f, 50.0f);
        Assert.Equal(beforeGrand.X + 100.0f, gt.WorldPosition.X, 2);
        Assert.Equal(beforeGrand.Y, gt.WorldPosition.Y, 2);

        // Reparenting with keepWorldTransform keeps exact world pose
        Vector2 savedWorld = ct.WorldPosition;
        float savedRot = ct.WorldRotation;
        Assert.True(child.SetParent(null, keepWorldTransform: true));
        Assert.Equal(savedWorld.X, ct.WorldPosition.X, 2);
        Assert.Equal(savedWorld.Y, ct.WorldPosition.Y, 2);
        Assert.Equal(savedRot, ct.WorldRotation, 2);
    }

    [Fact]
    public void Entity_queries_tags_reordering_and_enable_disable_hooks_work()
    {
        var root = new LifecycleEntity("Root");
        var a = new LifecycleEntity("Hero") { Tag = "Player", Layer = 3 };
        var b = new LifecycleEntity("Goblin") { Tag = "Enemy", Layer = 4 };
        var c = new LifecycleEntity("Archer") { Tag = "Enemy", Layer = 4 };
        root.AddEntity(a);
        root.AddEntity(b);
        b.AddEntity(c);
        root.InitializeAll();

        Assert.Same(a, root.FindEntityByName("Hero"));
        Assert.Same(c, root.FindEntityByName("Archer"));
        Assert.Same(c, root.FindEntityById(c.Id));
        Assert.Equal(2, root.FindEntitiesByTag("Enemy").Count);

        Assert.True(root.ReorderChild(b, 0));
        Assert.Same(b, root.Children[0]);
        Assert.Same(a, root.Children[1]);

        a.Enabled = false;
        a.Enabled = true;
        Assert.Equal(1, a.DisableCount);
        Assert.Equal(1, a.EnableCount);
    }

    [Fact]
    public void SpriteBatch_SortSprites_orders_by_layer_order_and_ysort()
    {
        var bg = new Sprite(new Vector2(32, 32)) { Name = "BG", SortingLayer = -1 };
        var fg = new Sprite(new Vector2(32, 32)) { Name = "FG", SortingLayer = 2 };
        var topChar = new Sprite(new Vector2(32, 32)) { Name = "Top", SortingLayer = 0, OrderInLayer = 1, YSort = true };
        var bottomChar = new Sprite(new Vector2(32, 32)) { Name = "Bottom", SortingLayer = 0, OrderInLayer = 1, YSort = true };
        topChar.Transform.Position = new Vector2(0, 100);     // higher Y -> behind
        bottomChar.Transform.Position = new Vector2(0, -20);  // lower Y -> in front

        var list = new List<Sprite> { fg, bottomChar, topChar, bg };
        SpriteBatch.SortSprites(list);

        Assert.Equal(["BG", "Top", "Bottom", "FG"], list.Select(s => s.Name).ToArray());
    }

    [Fact]
    public void SpriteAnimatorComponent_supports_playback_modes_frame_events_and_transitions()
    {
        var node = new SceneNode2D("Fighter");
        var anim = node.AddComponent<SpriteAnimatorComponent>();
        int hitEventCount = 0;
        int completedCount = 0;

        anim.AddClip(new SpriteAnimationClip("Idle", frameCount: 2, defaultFrameDuration: 0.1f, SpriteAnimationPlayback.Loop));
        anim.AddClip(new SpriteAnimationClip(
            "Punch",
            frameCount: 3,
            defaultFrameDuration: 0.1f,
            playbackMode: SpriteAnimationPlayback.Once,
            frameDurations: [0.05f, 0.15f, 0.05f],
            frameEvents: new Dictionary<int, Action> { [1] = () => hitEventCount++ }));
        anim.AddClip(new SpriteAnimationClip("Bounce", frameCount: 3, defaultFrameDuration: 0.1f, SpriteAnimationPlayback.PingPong));

        anim.AddTransition("Idle", "Punch", a => a.ConsumeTrigger("Attack"));
        anim.AddTransition("Punch", "Idle", _ => true, waitForFinish: true);
        anim.ClipCompleted += _ => completedCount++;

        Assert.Equal("Idle", anim.CurrentState);
        anim.SetTrigger("Attack");
        anim.UpdateState(0.01f);
        Assert.Equal("Punch", anim.CurrentState);
        Assert.Equal(0, anim.CurrentFrame);

        // Advance past frame 0 (0.05s) -> frame 1 fires hit event
        anim.UpdateState(0.05f);
        Assert.Equal(1, anim.CurrentFrame);
        Assert.Equal(1, hitEventCount);

        // Advance past frame 1 (0.15s) -> frame 2, then finish -> auto-transition back to Idle
        anim.UpdateState(0.16f);
        Assert.Equal(2, anim.CurrentFrame);
        anim.UpdateState(0.06f);
        Assert.Equal("Idle", anim.CurrentState);
        Assert.True(completedCount >= 1);

        // PingPong mode: 0 -> 1 -> 2 -> 1 -> 0
        anim.Play("Bounce", restart: true);
        anim.UpdateState(0.105f);
        Assert.Equal(1, anim.CurrentFrame);
        anim.UpdateState(0.105f);
        Assert.Equal(2, anim.CurrentFrame);
        anim.UpdateState(0.105f);
        Assert.Equal(1, anim.CurrentFrame);
        anim.UpdateState(0.105f);
        Assert.Equal(0, anim.CurrentFrame);
    }

    [Fact]
    public void Camera2D_rotation_and_Camera2DController_follow_clamp_and_shake()
    {
        var cam = new Camera2D(new Vector2(200.0f, 100.0f));
        cam.Rotation = 30.0f;
        Assert.Equal(30.0f, cam.Rotation, 2);

        var target = new SceneNode2D("Hero");
        target.GetComponent<TransformComponent2D>()!.Position = new Vector2(500.0f, 300.0f);

        var ctrl = cam.AddComponent<Camera2DController>();
        ctrl.Target = target;
        ctrl.Damping = 0.0f;
        ctrl.WorldBounds = new RectangleF(0.0f, 0.0f, 400.0f, 250.0f);

        ctrl.UpdateState(0.016f);
        // Half view is 100x50, so max clamped center inside [0..400, 0..250] is (300, 200)
        Assert.Equal(300.0f, cam.Position.X, 1);
        Assert.Equal(200.0f, cam.Position.Y, 1);

        ctrl.TriggerShake(12.0f, 0.25f);
        ctrl.UpdateState(0.05f);
        bool moved = MathF.Abs(cam.Position.X - 300.0f) > 0.01f || MathF.Abs(cam.Position.Y - 200.0f) > 0.01f;
        Assert.True(moved);

        // After shake expires, returns smoothly to clamped base
        ctrl.UpdateState(0.30f);
        Assert.Equal(300.0f, cam.Position.X, 2);
        Assert.Equal(200.0f, cam.Position.Y, 2);
    }

    [Fact]
    public void TimerScheduler_executes_timers_and_coroutines_on_simulation_clock()
    {
        var node = new SceneNode2D("Clock");
        var sched = node.AddComponent<TimerScheduler>();

        int onceCount = 0, repeatCount = 0;
        var steps = new List<int>();

        sched.After(0.25f, () => onceCount++);
        var rep = sched.Every(0.10f, () => repeatCount++, repeatCount: 3);

        IEnumerator<float> Routine()
        {
            steps.Add(1);
            yield return 0.15f;
            steps.Add(2);
            yield return 0.15f;
            steps.Add(3);
        }

        sched.StartCoroutine(Routine());
        Assert.Equal([1], steps);

        sched.UpdateState(0.10f);
        Assert.Equal(0, onceCount);
        Assert.Equal(1, repeatCount);
        Assert.Equal([1], steps);

        sched.UpdateState(0.10f);
        Assert.Equal(0, onceCount);
        Assert.Equal(2, repeatCount);
        Assert.Equal([1, 2], steps);

        sched.UpdateState(0.15f);
        Assert.Equal(1, onceCount);
        Assert.Equal(3, repeatCount);
        Assert.Equal([1, 2, 3], steps);
        Assert.Equal(0, sched.ActiveTimerCount);
        Assert.Equal(0, sched.ActiveCoroutineCount);
        Assert.False(rep.IsNone);
    }

    [Fact]
    public void AudioSource2D_computes_spatial_attenuation_and_stereo_pan()
    {
        var src = new AudioSource2D
        {
            Volume = 1.0f,
            MinDistance = 100.0f,
            MaxDistance = 500.0f,
            PanSpread = 200.0f,
            Rolloff = AudioRolloffMode.Linear
        };

        var (vNear, panCenter) = src.ComputeSpatial(new Vector2(50, 0), Vector2.Zero);
        Assert.Equal(1.0f, vNear, 3);
        Assert.Equal(0.25f, panCenter, 3);

        var (vMid, panRight) = src.ComputeSpatial(new Vector2(300, 0), Vector2.Zero);
        Assert.Equal(0.5f, vMid, 3);
        Assert.Equal(1.0f, panRight, 3);

        var (vFar, panLeft) = src.ComputeSpatial(new Vector2(-600, 0), Vector2.Zero);
        Assert.Equal(0.0f, vFar, 3);
        Assert.Equal(-1.0f, panLeft, 3);
    }

    [Fact]
    public void DebugDraw2D_flushes_shapes_and_expires_by_ttl()
    {
        var dd = new DebugDraw2D();
        dd.Line(Vector2.Zero, new Vector2(10, 0), Vector4.One, duration: 0.0f);
        dd.Circle(new Vector2(5, 5), 12.0f, Vector4.One, duration: 0.25f);
        dd.Cross(Vector2.Zero, 8.0f, Vector4.One, duration: 0.0f);

        var shapes = new ShapeList();
        dd.Flush(shapes, dt: 0.1f);
        Assert.Equal(4, shapes.Count); // 1 line + 1 circle + 2 cross lines
        Assert.Equal(1, dd.Count);     // only circle remains (0.15s left)

        shapes.Clear();
        dd.Flush(shapes, dt: 0.2f);
        Assert.Equal(1, shapes.Count);
        Assert.Equal(0, dd.Count);
    }

    [Fact]
    public void HidlPrefab_and_HidlTypeRegistry_roundtrip_entity_with_components_and_overrides()
    {
        Entity preset = HidlTypeRegistry.CreatePreset("Sprite2D", "Coin");
        preset.Tag = "Pickup";
        preset.Layer = 5;
        var t2 = preset.GetComponent<TransformComponent2D>()!;
        t2.Position = new Vector2(12, 24);
        t2.LocalScale = new Vector2(1.5f, 1.5f);
        t2.Origin = Origin.Bottom;
        var sr = preset.GetComponent<SpriteRendererComponent>()!;
        sr.AssetPath = "sprites/coin.png";
        sr.SortingLayer = 2;
        sr.OrderInLayer = 7;

        string hidl = HidlPrefab.Serialize(preset, "CoinPrefab");
        HidlPrefabSpec parsed = HidlPrefab.Parse(hidl);

        var host = new SceneNode2D("SceneRoot");
        Entity spawned = HidlPrefab.Instantiate(parsed, host, nameOverride: "Coin_01", positionOverride: new Vector2(100, 200));

        Assert.Equal("Coin_01", spawned.Name);
        Assert.Equal("Pickup", spawned.Tag);
        Assert.Equal(5, spawned.Layer);
        var spawnedT2 = spawned.GetComponent<TransformComponent2D>()!;
        Assert.Equal(new Vector2(100, 200), spawnedT2.Position);
        Assert.Equal(new Vector2(1.5f, 1.5f), spawnedT2.LocalScale);
        Assert.Equal(Origin.Bottom, spawnedT2.Origin);

        var spawnedSr = spawned.GetComponent<SpriteRendererComponent>();
        Assert.NotNull(spawnedSr);
        Assert.Equal("sprites/coin.png", spawnedSr!.AssetPath);
        Assert.Equal(2, spawnedSr.SortingLayer);
        Assert.Equal(7, spawnedSr.OrderInLayer);
        Assert.NotEmpty(HidlTypeRegistry.GetRegisteredComponents());
    }
}
