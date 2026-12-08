using System.Numerics;

using Horizon.Physics;
using Horizon.Physics.Fixtures;

using Xunit;

namespace Horizon.Tests;

public sealed class Physics2DUpgradeTests
{
    [Fact]
    public void Kinematic_platform_moves_and_carries_resting_dynamic_body()
    {
        var world = new PhysicsWorld { Gravity = new Vector2(0.0f, -100.0f) };

        var platform = world.CreateBody(PhysicsBodySimulationType.Kinematic, new Vector2(0.0f, 0.0f));
        platform.CreateRectangularFixture(new Vector2(-50.0f, -10.0f), new Vector2(100.0f, 10.0f));
        platform.SetVelocity(new Vector2(60.0f, 0.0f));

        var player = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(0.0f, 0.5f));
        player.StopsFlush = true;
        player.Restitution = 0.0f;
        player.CreateRectangularFixture(new Vector2(-8.0f, 0.0f), new Vector2(16.0f, 32.0f));

        // Let player settle onto platform, then advance 0.5s (30 ticks)
        for (int i = 0; i < 30; i++)
            world.UpdatePhysics(1.0f / 60.0f);

        Assert.InRange(platform.Position.X, 29.0f, 31.0f);
        // Player riding on top should have been carried along X with the platform
        Assert.True(player.Position.X > 20.0f, $"Expected player to be carried by kinematic platform, got X={player.Position.X}");
        Assert.True(player.Position.Y >= -1.0f, $"Expected player to stay above platform, got Y={player.Position.Y}");
    }

    [Fact]
    public void CollisionLayer_and_CollisionMask_filter_collisions()
    {
        var world = new PhysicsWorld { Gravity = Vector2.Zero };

        const uint LAYER_PLAYER = 1u << 1;
        const uint LAYER_GHOST_WALL = 1u << 2;

        var wall = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(20.0f, 0.0f));
        wall.CollisionLayer = LAYER_GHOST_WALL;
        wall.CreateRectangularFixture(new Vector2(0.0f, -50.0f), new Vector2(10.0f, 100.0f));

        var player = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(0.0f, 0.0f));
        player.CollisionLayer = LAYER_PLAYER;
        player.CollisionMask = ~LAYER_GHOST_WALL; // ignore ghost wall
        player.CreateRectangularFixture(new Vector2(-5.0f, -5.0f), new Vector2(10.0f, 10.0f));
        player.SetVelocity(new Vector2(200.0f, 0.0f));

        for (int i = 0; i < 15; i++)
            world.UpdatePhysics(1.0f / 60.0f);

        // Should have passed cleanly through the ghost wall
        Assert.True(player.Position.X > 35.0f, $"Expected player to pass through masked layer, got X={player.Position.X}");
    }

    [Fact]
    public void Raycast_and_Overlap_queries_hit_rectangle_circle_polygon_capsule_and_edge()
    {
        var world = new PhysicsWorld();

        var box = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(50.0f, 0.0f));
        box.CreateRectangularFixture(new Vector2(-10.0f, -10.0f), new Vector2(20.0f, 20.0f), tag: "box");

        var circle = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(100.0f, 0.0f));
        circle.CreateCircleFixture(Vector2.Zero, 10.0f, tag: "circle");

        var slope = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(150.0f, -10.0f));
        slope.DynamicFixtures.Add(PolygonPhysicsFixture.CreateSlope(Vector2.Zero, 20.0f, 20.0f, risesRight: true, tag: "slope"));

        var capsule = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(200.0f, 0.0f));
        capsule.CreateCapsuleFixture(Vector2.Zero, 12.0f, 30.0f, tag: "capsule");

        var edge = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(240.0f, 0.0f));
        edge.CreateEdgeFixture([new Vector2(0.0f, -20.0f), new Vector2(0.0f, 20.0f)], closed: false, thickness: 1.0f, tag: "edge");

        Assert.True(world.Raycast(Vector2.Zero, Vector2.UnitX, 300.0f, out RaycastHit2D nearest));
        Assert.Same(box, nearest.Body);
        Assert.Equal(40.0f, nearest.Distance, 1);
        Assert.Equal(-1.0f, nearest.Normal.X, 2);

        List<RaycastHit2D> all = world.RaycastAll(Vector2.Zero, Vector2.UnitX, 300.0f);
        Assert.Equal(5, all.Count);
        Assert.Equal(["box", "circle", "slope", "capsule", "edge"], all.Select(h => h.Fixture.Tag).ToArray());

        Assert.Contains(box, world.OverlapPoint(new Vector2(50.0f, 0.0f)));
        Assert.Contains(circle, world.OverlapCircle(new Vector2(95.0f, 0.0f), 8.0f));
        Assert.Contains(capsule, world.OverlapBox(new Vector2(200.0f, 0.0f), new Vector2(10.0f, 10.0f)));
    }

    [Fact]
    public void Collision_and_Trigger_Enter_Stay_Exit_events_fire_accurately()
    {
        var world = new PhysicsWorld { Gravity = Vector2.Zero };

        var wall = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(20.0f, 0.0f));
        wall.CreateRectangularFixture(new Vector2(0.0f, -20.0f), new Vector2(10.0f, 40.0f));

        var mover = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(10.0f, 0.0f));
        mover.Restitution = 0.0f;
        mover.CreateRectangularFixture(new Vector2(-5.0f, -5.0f), new Vector2(10.0f, 10.0f));
        mover.CreateRectangularFixture(new Vector2(-8.0f, -5.0f), new Vector2(20.0f, 10.0f), kinematic: true, tag: "sensor");

        int colEnter = 0, colStay = 0, colExit = 0;
        int trigEnter = 0, trigStay = 0, trigExit = 0;
        mover.CollisionEnter += _ => colEnter++;
        mover.CollisionStay += _ => colStay++;
        mover.CollisionExit += _ => colExit++;
        mover.TriggerEnter += _ => trigEnter++;
        mover.TriggerStay += _ => trigStay++;
        mover.TriggerExit += _ => trigExit++;

        // Push into wall for 2 steps -> Enter then Stay
        mover.SetVelocity(new Vector2(600.0f, 0.0f));
        world.UpdatePhysics(1.0f / 60.0f);
        mover.SetVelocity(new Vector2(600.0f, 0.0f));
        world.UpdatePhysics(1.0f / 60.0f);

        Assert.Equal(1, colEnter);
        Assert.Equal(1, colStay);
        Assert.Equal(1, trigEnter);
        Assert.Equal(1, trigStay);

        // Move away -> Exit
        mover.SetVelocity(new Vector2(-600.0f, 0.0f));
        world.UpdatePhysics(1.0f / 60.0f);
        Assert.Equal(1, colExit);
        Assert.Equal(1, trigExit);
    }

    [Fact]
    public void ContinuousCollision_prevents_fast_projectile_tunneling_through_thin_wall()
    {
        var world = new PhysicsWorld { Gravity = Vector2.Zero };

        var thinWall = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(40.0f, 0.0f));
        thinWall.CreateRectangularFixture(new Vector2(0.0f, -50.0f), new Vector2(4.0f, 100.0f));

        var bullet = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(0.0f, 0.0f));
        bullet.ContinuousCollision = true;
        bullet.Restitution = 0.0f;
        bullet.CreateCircleFixture(Vector2.Zero, 3.0f);
        // Move 80 units in a single step — easily skips a 4-unit wall without CCD!
        bullet.SetVelocity(new Vector2(80.0f * 60.0f, 0.0f));

        world.UpdatePhysics(1.0f / 60.0f);

        Assert.True(bullet.Position.X <= 40.0f, $"CCD bullet tunneled through wall to X={bullet.Position.X}");
    }

    [Fact]
    public void Friction_and_Joints2D_behave_as_expected()
    {
        var world = new PhysicsWorld { Gravity = new Vector2(0.0f, -100.0f) };

        var floor = world.CreateBody(PhysicsBodySimulationType.Static, new Vector2(0.0f, 0.0f));
        floor.Friction = 0.8f;
        floor.CreateRectangularFixture(new Vector2(-200.0f, -10.0f), new Vector2(400.0f, 10.0f));

        var crate = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(0.0f, 1.0f));
        crate.Friction = 0.8f;
        crate.Restitution = 0.0f;
        crate.StopsFlush = true;
        crate.CreateRectangularFixture(new Vector2(-5.0f, 0.0f), new Vector2(10.0f, 10.0f));
        crate.SetVelocity(new Vector2(100.0f, 0.0f));

        for (int i = 0; i < 30; i++)
            world.UpdatePhysics(1.0f / 60.0f);

        Assert.True(crate.Velocity.X < 25.0f, $"Expected friction to slow crate, got Vx={crate.Velocity.X}");

        // Distance joint pins bob at radius 20 from anchor
        var bob = world.CreateBody(PhysicsBodySimulationType.Dynamic, new Vector2(30.0f, 50.0f));
        bob.CreateCircleFixture(Vector2.Zero, 4.0f);
        world.AddJoint(new DistanceJoint2D(bob, null, distance: 20.0f, anchorB: new Vector2(0.0f, 50.0f)));

        world.UpdatePhysics(1.0f / 60.0f);
        Assert.Equal(20.0f, Vector2.Distance(bob.Position, new Vector2(0.0f, 50.0f)), 1);
    }
}
