using System.Numerics;
using System.Runtime.InteropServices;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Core.Threading;
using Horizon.Physics.Fixtures;
using Horizon.Physics.Simulation;
using Horizon.Rendering;
using Horizon.Rendering.Primitives;

namespace Horizon.Physics;

/// <summary>
/// What a force applied to an area of the world acts on.
/// </summary>
[Flags]
public enum PhysicsRadialTargets
{
    Bodies = 1 << 0,        // the dynamic bodies
    Particles = 1 << 1,     // the particles of every particle group
    All = Bodies | Particles
}

public sealed partial class PhysicsWorld : GameComponent
{
    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdatePhysics | ComponentCapabilities.Capture;
    /// <summary>
    /// Whether the outline of every fixture is drawn over the world, see <see cref="DebugRenderer"/>. Static bodies
    /// in red, dynamic ones in blue, kinematic fixtures in yellow and cyan, the fixtures of particles in green.
    /// </summary>
    public bool RenderDebug { get; set; } = false;

    /// <summary>
    /// What the outlines are drawn with when <see cref="RenderDebug"/> is on, the engine's own primitive renderer, so
    /// they are drawn alongside the simulation like everything else and go through whatever renderer the world is in.
    /// Its camera, nearness and transform are there to be set like any other's.
    /// </summary>
    public PrimitiveRenderer DebugRenderer { get; } = new();

    /// <summary>How wide the outlines are, in units of the world.</summary>
    public float DebugLineWidth { get; set; } = 1.0f;
    public List<PhysicsBodyComponent2D> StaticBodies { get; init; } = [];
    public List<PhysicsBodyComponent2D> KinematicBodies { get; init; } = [];
    public List<PhysicsBodyComponent2D> DynamicBodies { get; init; } = new();
    public List<IPhysicsJoint2D> Joints { get; } = [];

    public Vector2 Gravity { get; set; }

    /// <summary>
    /// Whether two bodies that run into each other share out their speed by what they weigh, along the way they
    /// met. Somebody walking into a crate gets it moving and is slowed by it, more by a heavy one, and what was
    /// going sideways for either of them keeps going. Off, which is what it is unless a game asks, the one that
    /// was run into is sent off at the other's speed turned round, both ways at once, which is what two fighters
    /// bumping chests want and no use for pushing anything anywhere. A body with no mass is not moved by either.
    /// </summary>
    public bool BodiesPush { get; set; }

    // Particles are simulated by the world too, but as something a lot lighter than a body
    private readonly List<PhysicsParticleGroup> particleGroups = [];

    // The particles simulated on the GPU can't be stepped from here, they are told what there is to run into instead
    private readonly List<PhysicsParticleFeed> particleFeeds = [];
    private readonly PhysicsStaticGrid staticGrid = new();
    private readonly List<IPhysicsFixture> touchedStaticFixtures = [];
    private PhysicsShape[] dynamicShapes = new PhysicsShape[16];
    private Vector2[] dynamicMin = [];
    private Vector2[] dynamicMax = [];
    private bool[] dynamicHasBounds = [];

    // Forces act over time, so they wait here to be applied during the next step
    private readonly List<(Vector2 Centre, float Radius, float Force, PhysicsRadialTargets Targets, PhysicsBodyComponent2D? Except)> radialForces = [];

    public PhysicsBodyComponent2D CreateBody(PhysicsBodySimulationType simulationType, Vector2 initialPosition)
    {
        return AddBody(new PhysicsBodyComponent2D() { 
            SimulationType = simulationType,
            Position = initialPosition,
        });
    }
    public PhysicsBodyComponent2D CreateBody(PhysicsBodySimulationType simulationType)
        => CreateBody(simulationType, Vector2.Zero);

    public PhysicsBodyComponent2D AddBody(in PhysicsBodyComponent2D body)
    {
        switch (body.SimulationType)
        {
            case PhysicsBodySimulationType.Static:
                this.StaticBodies.Add(body);
                break;
            case PhysicsBodySimulationType.Kinematic:
                this.KinematicBodies.Add(body);
                break;
            case PhysicsBodySimulationType.Dynamic:
                this.DynamicBodies.Add(body);
                break;
        }

        return body;
    }

    public bool RemoveBody(PhysicsBodyComponent2D body) =>
        StaticBodies.Remove(body) || KinematicBodies.Remove(body) || DynamicBodies.Remove(body);

    public T AddJoint<T>(T joint) where T : IPhysicsJoint2D
    {
        Joints.Add(joint);
        return joint;
    }

    public bool RemoveJoint(IPhysicsJoint2D joint) => Joints.Remove(joint);

    /// <summary>
    /// Creates a set of particles which are simulated as small dynamic bodies, see <see cref="PhysicsParticleGroup"/>.
    /// </summary>
    /// <param name="capacity">How many particles there can be at once.</param>
    public PhysicsParticleGroup CreateParticleGroup(int capacity)
    {
        var group = new PhysicsParticleGroup(capacity);
        particleGroups.Add(group);
        return group;
    }

    /// <summary>
    /// Creates a set of particles which also collide with one another, so they pile up and run off to fill
    /// whatever they are poured into, see <see cref="PhysicsFluidParticleGroup"/>.
    /// </summary>
    /// <param name="capacity">How many particles there can be at once.</param>
    public PhysicsFluidParticleGroup CreateFluidParticleGroup(int capacity)
    {
        var group = new PhysicsFluidParticleGroup(capacity);
        particleGroups.Add(group);
        return group;
    }

    public bool RemoveParticleGroup(PhysicsParticleGroup group) => particleGroups.Remove(group);

    /// <summary>
    /// Creates a feed, which is kept up to date with what particles simulated outside of the world can run into.
    /// </summary>
    internal PhysicsParticleFeed CreateParticleFeed()
    {
        var feed = new PhysicsParticleFeed();
        particleFeeds.Add(feed);
        return feed;
    }

    internal bool RemoveParticleFeed(PhysicsParticleFeed feed) => particleFeeds.Remove(feed);

    /// <summary>
    /// Launches everything within a radius away from a point all at once (an explosion, a shockwave, a foot coming down).
    /// The push is at its hardest in the centre and fades to nothing at the edge, how fast something ends up going
    /// depends on its mass.
    /// </summary>
    /// <param name="except">A body to leave alone, usually the one causing all this.</param>
    public void ApplyRadialImpulse(Vector2 centre, float radius, float impulse,
        PhysicsRadialTargets targets = PhysicsRadialTargets.All, PhysicsBodyComponent2D? except = null)
    {
        if (radius <= 0.0f) return;

        if ((targets & PhysicsRadialTargets.Bodies) != 0)
        {
            foreach (var body in DynamicBodies)
            {
                if (body != except && TryGetRadialPush(body.Position, centre, radius, out Vector2 push))
                {
                    body.ApplyImpulse(push * impulse);
                }
            }
        }

        if ((targets & PhysicsRadialTargets.Particles) != 0)
        {
            foreach (var group in particleGroups)
            {
                group.ApplyRadial(centre, radius, impulse);
            }

            foreach (var feed in particleFeeds)
            {
                feed.AddImpulse(centre, radius, impulse);
            }
        }
    }

    /// <summary>
    /// Pushes everything within a radius away from a point for the length of the next step (wind, a fan, a magnet when negative).
    /// Has to be called again for every step the force should last.
    /// </summary>
    /// <param name="except">A body to leave alone, usually the one causing all this.</param>
    public void ApplyRadialForce(Vector2 centre, float radius, float force,
        PhysicsRadialTargets targets = PhysicsRadialTargets.All, PhysicsBodyComponent2D? except = null)
    {
        if (radius <= 0.0f) return;

        radialForces.Add((centre, radius, force, targets, except));
    }

    /// <summary>
    /// Helper method to work out the direction and falloff of a radial push at a position, false if it is out of reach.
    /// </summary>
    private static bool TryGetRadialPush(Vector2 position, Vector2 centre, float radius, out Vector2 push)
    {
        Vector2 away = position - centre;
        float distance = away.Length();

        if (distance >= radius)
        {
            push = Vector2.Zero;
            return false;
        }

        // Anything sat exactly on the centre goes straight up
        Vector2 direction = distance > 0.0001f ? away / distance : Vector2.UnitY;
        push = direction * (1.0f - distance / radius);
        return true;
    }

    public override void Initialize()
    {
        // Not in the scene's tree, it only ever draws what the world writes down for it
        DebugRenderer.Describe = OutlineBodies;
        DebugRenderer.Initialize();
        DebugRenderer.InitializeAll();
    }
    public override void UpdatePhysics(float dt)
    {
        if (!Enabled) return;

        var dynamicBodies = CollectionsMarshal.AsSpan<PhysicsBodyComponent2D>(this.DynamicBodies);

        // The map is sorted into a grid, so nothing has to be tested against every tile of it
        staticGrid.Refresh(StaticBodies);

        // 0. Turn the forces that were asked for since the last step into pushes
        foreach (var (centre, radius, force, targets, except) in radialForces)
        {
            if ((targets & PhysicsRadialTargets.Bodies) != 0)
            {
                foreach (var body in KinematicBodies)
        {
            foreach (var fixture in body.DynamicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
            foreach (var fixture in body.KinematicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
        }

        // Advance kinematic bodies and carry any resting dynamic bodies riding on top of them
        if (KinematicBodies.Count > 0)
        {
            for (int k = 0; k < KinematicBodies.Count; k++)
            {
                PhysicsBodyComponent2D kin = KinematicBodies[k];
                Vector2 delta = kin.Velocity * dt;
                if (delta == Vector2.Zero) continue;

                // Detect dynamic bodies standing directly on top of this kinematic platform before moving it
                for (int d = 0; d < dynamicBodies.Length; d++)
                {
                    PhysicsBodyComponent2D dyn = dynamicBodies[d];
                    if (!CanCollide(dyn, kin)) continue;
                    if (IsStandingOnBody(dyn, kin))
                        dyn.Position += delta;
                }

                kin.Position += delta;
            }
        }

        foreach (var body in dynamicBodies)
                {
                    if (body != except && TryGetRadialPush(body.Position, centre, radius, out Vector2 push))
                    {
                        body.ApplyForce(push * force);
                    }
                }
            }

            // Particles have no force of their own to add to, for them a force over one step is an impulse
            if ((targets & PhysicsRadialTargets.Particles) != 0)
            {
                foreach (var group in particleGroups)
                {
                    group.ApplyRadial(centre, radius, force * dt);
                }

                foreach (var feed in particleFeeds)
                {
                    feed.AddImpulse(centre, radius, force * dt);
                }
            }
        }
        radialForces.Clear();

        // 1. Reset contact state across static (only those touched last step), dynamic and kinematic fixtures
        foreach (var fixture in touchedStaticFixtures)
        {
            fixture.IsTouching = false;
            fixture.ActiveContacts.Clear();
        }
        touchedStaticFixtures.Clear();

        foreach (var body in KinematicBodies)
        {
            foreach (var fixture in body.DynamicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
            foreach (var fixture in body.KinematicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
        }

        // Advance kinematic bodies and carry any resting dynamic bodies riding on top of them
        if (KinematicBodies.Count > 0)
        {
            for (int k = 0; k < KinematicBodies.Count; k++)
            {
                PhysicsBodyComponent2D kin = KinematicBodies[k];
                Vector2 delta = kin.Velocity * dt;
                if (delta == Vector2.Zero) continue;

                // Detect dynamic bodies standing directly on top of this kinematic platform before moving it
                for (int d = 0; d < dynamicBodies.Length; d++)
                {
                    PhysicsBodyComponent2D dyn = dynamicBodies[d];
                    if (!CanCollide(dyn, kin)) continue;
                    if (IsStandingOnBody(dyn, kin))
                        dyn.Position += delta;
                }

                kin.Position += delta;
            }
        }

        foreach (var body in dynamicBodies)
        {
            foreach (var fixture in body.DynamicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
            foreach (var fixture in body.KinematicFixtures)
            {
                fixture.IsTouching = false;
                fixture.ActiveContacts.Clear();
            }
        }

        // Precompute aggregate world AABBs for dynamic bodies so dynamic-vs-dynamic broadphase skips distant bodies
        int dynamicCount = dynamicBodies.Length;
        if (dynamicCount > dynamicMin.Length)
        {
            int size = Math.Max(dynamicCount, Math.Max(dynamicMin.Length * 2, 16));
            dynamicMin = new Vector2[size];
            dynamicMax = new Vector2[size];
            dynamicHasBounds = new bool[size];
        }

        for (int i = 0; i < dynamicCount; i++)
        {
            var body = dynamicBodies[i];
            Vector2 bodyPos = body.Position;
            Vector2 min = new(float.MaxValue), max = new(float.MinValue);
            bool hasBounds = false;
            foreach (var fixture in body.DynamicFixtures)
            {
                if (!PhysicsShape.TryGetLocal(fixture, out var local)) continue;
                min = Vector2.Min(min, bodyPos + local.Min);
                max = Vector2.Max(max, bodyPos + local.Max);
                hasBounds = true;
            }
            dynamicMin[i] = min;
            dynamicMax[i] = max;
            dynamicHasBounds[i] = hasBounds;
        }

        for (int bodyIndex = 0; bodyIndex < dynamicCount; bodyIndex++)
        {
            var body = dynamicBodies[bodyIndex];

            // 2. Gravity is an acceleration and goes on as one, whatever the body weighs. A feather and a piano fall
            // alike, Galileo said so and he was nearly burned for less
            body.Velocity += (Gravity * body.GravityScale + (body.Force * body.InverseMass)) * dt;

            if (body.LinearDrag > 0.0f)
            {
                float dragFactor = 1.0f - body.LinearDrag * dt;
                body.Velocity *= MathF.Max(0.0f, dragFactor);
            }

            // Whatever it is falling faster than its limit is taken off, along the way gravity points and no other
            if (body.MaxFallSpeed > 0.0f && Gravity != Vector2.Zero)
            {
                Vector2 down = Vector2.Normalize(Gravity);
                float falling = Vector2.Dot(body.Velocity, down);
                if (falling > body.MaxFallSpeed) body.Velocity -= down * (falling - body.MaxFallSpeed);
            }

            body.Force = Vector2.Zero;

            // 3. Resolve X Axis (with optional swept CCD substepping)
            var currentPosition = body.Position;
            int substeps = ComputeCcdSubsteps(body, dt);
            float subDt = dt / substeps;
            Vector2 nextPositionY = currentPosition;

            for (int step = 0; step < substeps; step++)
            {
            currentPosition = nextPositionY;
            var nextPositionX = new Vector2(currentPosition.X + body.Velocity.X * subDt, currentPosition.Y);
            bool bouncedX = false;

            foreach (var fixture in body.DynamicFixtures)
            {
                bool hasLocal = PhysicsShape.TryGetLocal(fixture, out var local);

                // Test against static bodies, the grid hands us only the ones nearby...
                if (hasLocal)
                {
                    foreach (int candidate in staticGrid.Query(Vector2.Min(currentPosition, nextPositionX) + local.Min, Vector2.Max(currentPosition, nextPositionX) + local.Max))
                    {
                        var staticBody = staticGrid.GetBody(candidate);
                        if (!CanCollide(body, staticBody)) continue;

                        var otherFixture = staticGrid.GetFixture(candidate);

                        // A platform is nothing to walk into, only something to land on
                        if (otherFixture.OneWay) continue;

                        if (fixture.TestIntersection(otherFixture, nextPositionX, staticGrid.GetBodyPosition(candidate)))
                        {
                            float dirX = MathF.Sign(nextPositionX.X - currentPosition.X);
                            nextPositionX.X = body.StopsFlush || body.ContinuousCollision
                                ? currentPosition.X + (nextPositionX.X - currentPosition.X) * Reach(fixture, otherFixture, currentPosition, nextPositionX, staticGrid.GetBodyPosition(candidate))
                                : currentPosition.X;

                            if (!bouncedX)
                            {
                                body.Velocity = new Vector2(Bounce(body.Velocity.X, body.Restitution, subDt), body.Velocity.Y);
                                bouncedX = true;
                            }

                            ApplyContactFriction(body, staticBody, verticalContact: false, subDt);

                            fixture.IsTouching = true;
                            if (!otherFixture.IsTouching)
                            {
                                otherFixture.IsTouching = true;
                                touchedStaticFixtures.Add(otherFixture);
                            }
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, staticBody, fixture, otherFixture, nextPositionX, new Vector2(-dirX, 0.0f), isTrigger: false);
                        }
                    }
                }

                // Test against kinematic bodies...
                for (int k = 0; k < KinematicBodies.Count; k++)
                {
                    var kin = KinematicBodies[k];
                    if (!CanCollide(body, kin)) continue;
                    foreach (var otherFixture in kin.DynamicFixtures)
                    {
                        if (otherFixture.OneWay) continue;
                        if (fixture.TestIntersection(otherFixture, nextPositionX, kin.Position))
                        {
                            float dirX = MathF.Sign(nextPositionX.X - currentPosition.X);
                            nextPositionX.X = body.StopsFlush || body.ContinuousCollision
                                ? currentPosition.X + (nextPositionX.X - currentPosition.X) * Reach(fixture, otherFixture, currentPosition, nextPositionX, kin.Position)
                                : currentPosition.X;
                            if (!bouncedX)
                            {
                                body.Velocity = new Vector2(kin.Velocity.X + Bounce(body.Velocity.X - kin.Velocity.X, body.Restitution, subDt), body.Velocity.Y);
                                bouncedX = true;
                            }
                            fixture.IsTouching = true;
                            otherFixture.IsTouching = true;
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, kin, fixture, otherFixture, nextPositionX, new Vector2(-dirX, 0.0f), isTrigger: false);
                        }
                    }
                }

                // Test against dynamic bodies...
                if (dynamicCount > 1)
                {
                    Vector2 boxMinX = hasLocal ? nextPositionX + local.Min : default;
                    Vector2 boxMaxX = hasLocal ? nextPositionX + local.Max : default;

                    for (int otherIndex = 0; otherIndex < dynamicCount; otherIndex++)
                    {
                        // Yeah lets not collide with ourselves, or with distant bodies
                        if (otherIndex == bodyIndex) continue;
                        if (hasLocal && (!dynamicHasBounds[otherIndex] ||
                            boxMaxX.X < dynamicMin[otherIndex].X || boxMinX.X > dynamicMax[otherIndex].X ||
                            boxMaxX.Y < dynamicMin[otherIndex].Y || boxMinX.Y > dynamicMax[otherIndex].Y)) continue;

                        var other = dynamicBodies[otherIndex];
                        if (!CanCollide(body, other)) continue;

                        bool resolvedOther = false;
                        foreach (var otherFixture in other.DynamicFixtures)
                        {
                            if (fixture.TestIntersection(otherFixture, nextPositionX, other.Position))
                            {
                                float dirX = MathF.Sign(nextPositionX.X - currentPosition.X);
                                if (BodiesPush)
                                {
                                    // Right up against it if it stops flush, or pushing something along is a stutter
                                    nextPositionX.X = body.StopsFlush || body.ContinuousCollision
                                        ? currentPosition.X + (nextPositionX.X - currentPosition.X) * Reach(fixture, otherFixture, currentPosition, nextPositionX, other.Position)
                                        : currentPosition.X;
                                    if (!resolvedOther)
                                    {
                                        Shove(body, other, sideways: true);
                                        resolvedOther = true;
                                    }
                                }
                                else
                                {
                                    nextPositionX.X = currentPosition.X;
                                    if (!bouncedX)
                                    {
                                        body.Velocity = new Vector2(-body.Velocity.X * body.Restitution, body.Velocity.Y);
                                        bouncedX = true;
                                    }
                                    if (!resolvedOther)
                                    {
                                        other.Velocity = new Vector2(-body.Velocity.X, other.Velocity.Y);
                                        resolvedOther = true;
                                    }
                                }

                                if (hasLocal)
                                {
                                    boxMinX = nextPositionX + local.Min;
                                    boxMaxX = nextPositionX + local.Max;
                                }

                                fixture.IsTouching = true;
                                otherFixture.IsTouching = true;
                                fixture.ActiveContacts.Add(otherFixture);
                                otherFixture.ActiveContacts.Add(fixture);
                                RecordContact(body, other, fixture, otherFixture, nextPositionX, new Vector2(-dirX, 0.0f), isTrigger: false);
                            }
                        }
                    }
                }
            }

            // 4. Resolve Y Axis using updated X position
            var startPositionY = new Vector2(nextPositionX.X, currentPosition.Y);
            nextPositionY = new Vector2(nextPositionX.X, currentPosition.Y + body.Velocity.Y * subDt);
            bool bouncedY = false;

            foreach (var fixture in body.DynamicFixtures)
            {
                bool hasLocal = PhysicsShape.TryGetLocal(fixture, out var local);

                // Test against static bodies, the grid hands us only the ones nearby...
                if (hasLocal)
                {
                    foreach (int candidate in staticGrid.Query(Vector2.Min(startPositionY, nextPositionY) + local.Min, Vector2.Max(startPositionY, nextPositionY) + local.Max))
                    {
                        var staticBody = staticGrid.GetBody(candidate);
                        if (!CanCollide(body, staticBody)) continue;

                        var otherFixture = staticGrid.GetFixture(candidate);
                        if (otherFixture.OneWay && !LandsOn(body, fixture, candidate, startPositionY)) continue;

                        if (fixture.TestIntersection(otherFixture, nextPositionY, staticGrid.GetBodyPosition(candidate)))
                        {
                            float dirY = MathF.Sign(nextPositionY.Y - currentPosition.Y);
                            nextPositionY.Y = body.StopsFlush || body.ContinuousCollision
                                ? currentPosition.Y + (nextPositionY.Y - currentPosition.Y) * Reach(fixture, otherFixture, startPositionY, nextPositionY, staticGrid.GetBodyPosition(candidate))
                                : currentPosition.Y;

                            if (!bouncedY)
                            {
                                body.Velocity = new Vector2(body.Velocity.X, Bounce(body.Velocity.Y, body.Restitution, subDt));
                                bouncedY = true;
                            }

                            ApplyContactFriction(body, staticBody, verticalContact: true, subDt);

                            fixture.IsTouching = true;
                            if (!otherFixture.IsTouching)
                            {
                                otherFixture.IsTouching = true;
                                touchedStaticFixtures.Add(otherFixture);
                            }
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, staticBody, fixture, otherFixture, nextPositionY, new Vector2(0.0f, -dirY), isTrigger: false);
                        }
                    }
                }

                // Test against kinematic bodies...
                for (int k = 0; k < KinematicBodies.Count; k++)
                {
                    var kin = KinematicBodies[k];
                    if (!CanCollide(body, kin)) continue;
                    foreach (var otherFixture in kin.DynamicFixtures)
                    {
                        if (fixture.TestIntersection(otherFixture, nextPositionY, kin.Position))
                        {
                            float dirY = MathF.Sign(nextPositionY.Y - currentPosition.Y);
                            nextPositionY.Y = body.StopsFlush || body.ContinuousCollision
                                ? currentPosition.Y + (nextPositionY.Y - currentPosition.Y) * Reach(fixture, otherFixture, startPositionY, nextPositionY, kin.Position)
                                : currentPosition.Y;
                            if (!bouncedY)
                            {
                                body.Velocity = new Vector2(body.Velocity.X, kin.Velocity.Y + Bounce(body.Velocity.Y - kin.Velocity.Y, body.Restitution, subDt));
                                bouncedY = true;
                            }
                            ApplyContactFriction(body, kin, verticalContact: true, subDt);
                            fixture.IsTouching = true;
                            otherFixture.IsTouching = true;
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, kin, fixture, otherFixture, nextPositionY, new Vector2(0.0f, -dirY), isTrigger: false);
                        }
                    }
                }

                // Test against dynamic bodies...
                if (dynamicCount > 1)
                {
                    Vector2 boxMinY = hasLocal ? nextPositionY + local.Min : default;
                    Vector2 boxMaxY = hasLocal ? nextPositionY + local.Max : default;

                    for (int otherIndex = 0; otherIndex < dynamicCount; otherIndex++)
                    {
                        // Yeah lets not collide with ourselves, or with distant bodies
                        if (otherIndex == bodyIndex) continue;
                        if (hasLocal && (!dynamicHasBounds[otherIndex] ||
                            boxMaxY.X < dynamicMin[otherIndex].X || boxMinY.X > dynamicMax[otherIndex].X ||
                            boxMaxY.Y < dynamicMin[otherIndex].Y || boxMinY.Y > dynamicMax[otherIndex].Y)) continue;

                        var other = dynamicBodies[otherIndex];
                        if (!CanCollide(body, other)) continue;

                        bool resolvedOther = false;
                        foreach (var otherFixture in other.DynamicFixtures)
                        {
                            if (fixture.TestIntersection(otherFixture, nextPositionY, other.Position))
                            {
                                float dirY = MathF.Sign(nextPositionY.Y - currentPosition.Y);
                                if (BodiesPush)
                                {
                                    nextPositionY.Y = body.StopsFlush || body.ContinuousCollision
                                        ? currentPosition.Y + (nextPositionY.Y - currentPosition.Y) * Reach(fixture, otherFixture, startPositionY, nextPositionY, other.Position)
                                        : currentPosition.Y;
                                    if (!resolvedOther)
                                    {
                                        Shove(body, other, sideways: false);
                                        resolvedOther = true;
                                    }
                                }
                                else
                                {
                                    nextPositionY.Y = currentPosition.Y;
                                    if (!bouncedY)
                                    {
                                        body.Velocity = new Vector2(body.Velocity.X, -body.Velocity.Y * body.Restitution);
                                        bouncedY = true;
                                    }
                                    if (!resolvedOther)
                                    {
                                        other.Velocity = new Vector2(other.Velocity.X, -body.Velocity.Y);
                                        resolvedOther = true;
                                    }
                                }

                                if (hasLocal)
                                {
                                    boxMinY = nextPositionY + local.Min;
                                    boxMaxY = nextPositionY + local.Max;
                                }

                                fixture.IsTouching = true;
                                otherFixture.IsTouching = true;
                                fixture.ActiveContacts.Add(otherFixture);
                                otherFixture.ActiveContacts.Add(fixture);
                                RecordContact(body, other, fixture, otherFixture, nextPositionY, new Vector2(0.0f, -dirY), isTrigger: false);
                            }
                        }
                    }
                }
            }
            } // end CCD substeps

            // 5. Update Kinematic Triggers against final position
            var triggerStart = body.Position;
            foreach (var fixture in body.KinematicFixtures)
            {
                bool hasLocal = PhysicsShape.TryGetLocal(fixture, out var local);

                if (hasLocal)
                {
                    foreach (int candidate in staticGrid.Query(Vector2.Min(triggerStart, nextPositionY) + local.Min, Vector2.Max(triggerStart, nextPositionY) + local.Max))
                    {
                        var staticBody = staticGrid.GetBody(candidate);
                        if (!CanCollide(body, staticBody)) continue;

                        var otherFixture = staticGrid.GetFixture(candidate);

                        // The feet of somebody going up through a platform aren't on it, where they ended up is where they're tested
                        if (otherFixture.OneWay && !LandsOn(body, fixture, candidate, nextPositionY, trigger: true)) continue;

                        if (fixture.TestIntersection(otherFixture, nextPositionY, staticGrid.GetBodyPosition(candidate)))
                        {
                            fixture.IsTouching = true;
                            if (!otherFixture.IsTouching)
                            {
                                otherFixture.IsTouching = true;
                                touchedStaticFixtures.Add(otherFixture);
                            }
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, staticBody, fixture, otherFixture, nextPositionY, Vector2.Zero, isTrigger: true);
                        }
                    }
                }

                for (int k = 0; k < KinematicBodies.Count; k++)
                {
                    var kin = KinematicBodies[k];
                    if (!CanCollide(body, kin)) continue;
                    foreach (var otherFixture in kin.DynamicFixtures)
                    {
                        if (fixture.TestIntersection(otherFixture, nextPositionY, kin.Position))
                        {
                            fixture.IsTouching = true;
                            otherFixture.IsTouching = true;
                            fixture.ActiveContacts.Add(otherFixture);
                            otherFixture.ActiveContacts.Add(fixture);
                            RecordContact(body, kin, fixture, otherFixture, nextPositionY, Vector2.Zero, isTrigger: true);
                        }
                    }
                }

                if (dynamicCount > 1)
                {
                    Vector2 boxMinK = hasLocal ? nextPositionY + local.Min : default;
                    Vector2 boxMaxK = hasLocal ? nextPositionY + local.Max : default;

                    for (int otherIndex = 0; otherIndex < dynamicCount; otherIndex++)
                    {
                        if (otherIndex == bodyIndex) continue;
                        if (hasLocal && (!dynamicHasBounds[otherIndex] ||
                            boxMaxK.X < dynamicMin[otherIndex].X || boxMinK.X > dynamicMax[otherIndex].X ||
                            boxMaxK.Y < dynamicMin[otherIndex].Y || boxMinK.Y > dynamicMax[otherIndex].Y)) continue;

                        var other = dynamicBodies[otherIndex];
                        if (!CanCollide(body, other)) continue;

                        foreach (var otherFixture in other.DynamicFixtures)
                        {
                            if (fixture.TestIntersection(otherFixture, nextPositionY, other.Position))
                            {
                                fixture.IsTouching = true;
                                otherFixture.IsTouching = true;
                                fixture.ActiveContacts.Add(otherFixture);
                                otherFixture.ActiveContacts.Add(fixture);
                                RecordContact(body, other, fixture, otherFixture, nextPositionY, Vector2.Zero, isTrigger: true);
                            }
                        }
                    }
                }
            }

            Vector2 prevBodyPos = body.Position;
            body.Position = nextPositionY;
            if (dynamicHasBounds[bodyIndex])
            {
                Vector2 delta = nextPositionY - prevBodyPos;
                dynamicMin[bodyIndex] += delta;
                dynamicMax[bodyIndex] += delta;
            }
        }

        // 5b. Solve 2D joints / constraints
        for (int j = 0; j < Joints.Count; j++)
            Joints[j].Solve(dt);

        // 5c. Dispatch Enter / Stay / Exit collision & trigger callbacks
        DispatchContactLifecycleEvents();

        // 6. Step the particles against where everything ended up
        UpdateParticles(dt);
    }

    /// <summary>
    /// Helper method for how much of a move (0 to 1) a fixture can make before it is inside of another, for a body
    /// that stops flush (see <see cref="PhysicsBodyComponent2D.StopsFlush"/>). Found by halving, six times, which
    /// is to a sixty fourth of the step and works for any two shapes that can be tested against each other. A body
    /// that is inside of the thing before it moves gets none of the move, the same as it always did.
    /// </summary>
    // What a body meets the map at, after. It bounces back by its restitution, except that a bounce too slow to get
    // anywhere is stopped dead. Left to itself a resting body bounced for ever, gravity gave it a step's worth of
    // speed and the bounce handed a share of that back, and it settled on a hum of a few units a second that never
    // went away (and kept it a hair off the floor). Under what two steps of gravity come to it's at rest
    private float Bounce(float speed, float restitution, float dt)
    {
        float bounced = -speed * restitution;
        return MathF.Abs(bounced) <= Gravity.Length() * dt * 2.0f ? 0.0f : bounced;
    }

    // How far (in units) the bottom of a fixture may already be below the top of a platform and still count as coming
    // down onto it. A body resting on one sits a hair inside of it after a flush stop, and the feet of a character
    // hang under its box on purpose
    private const float ONE_WAY_TOLERANCE = 1.0f;

    /// <summary>
    /// Helper method to decide whether a body meets a platform (<see cref="IPhysicsFixture.OneWay"/>) at all. It does
    /// when it isn't going up, doesn't say it passes them, and the bottom of the fixture is at the top of the
    /// platform or above it where the body is right now, which is before the move that would take it into the platform.
    /// </summary>
    /// <param name="at">Where the body is tested from, its position before the step along Y.</param>
    /// <param name="trigger">Whether the fixture is a trigger hanging under the body (feet), which goes by its top rather than its bottom.</param>
    private bool LandsOn(PhysicsBodyComponent2D body, IPhysicsFixture fixture, int platform, Vector2 at, bool trigger = false)
    {
        if (body.PassesOneWay || body.Velocity.Y > 0.0f) return false;
        if (!PhysicsShape.TryGetLocal(fixture, out var local)) return false;

        float edge = at.Y + (trigger ? local.Max.Y : local.Min.Y);
        return edge >= staticGrid[platform].Max.Y - ONE_WAY_TOLERANCE;
    }

    private static float Reach(IPhysicsFixture fixture, IPhysicsFixture other, Vector2 from, Vector2 to, Vector2 otherPosition)
    {
        float free = 0.0f, blocked = 1.0f;
        for (int i = 0; i < 6; i++)
        {
            float middle = (free + blocked) * 0.5f;
            if (fixture.TestIntersection(other, Vector2.Lerp(from, to, middle), otherPosition)) blocked = middle;
            else free = middle;
        }

        return free;
    }

    /// <summary>
    /// Helper method to share the speed of two bodies that met out between them, along the way they met (see
    /// <see cref="BodiesPush"/>). What the two have between them (mass times speed) is the same after as before, the
    /// bouncier of the two decides how much of the speed they met at they part with, none of it and they go on
    /// together. The other way, across the one they met along, is nobody's business here.
    /// </summary>
    private static void Shove(PhysicsBodyComponent2D body, PhysicsBodyComponent2D other, bool sideways)
    {
        float mine = sideways ? body.Velocity.X : body.Velocity.Y;
        float theirs = sideways ? other.Velocity.X : other.Velocity.Y;
        float bounce = MathF.Min(body.Restitution, other.Restitution);

        float after, theirsAfter;
        if (other.Mass <= 0.0f)
        {
            // Not to be moved, it is a wall as far as this goes
            (after, theirsAfter) = (theirs - (mine - theirs) * bounce, theirs);
        }
        else if (body.Mass <= 0.0f)
        {
            (after, theirsAfter) = (mine, mine + (mine - theirs) * bounce);
        }
        else
        {
            float both = body.Mass + other.Mass;
            float together = (body.Mass * mine + other.Mass * theirs) / both;
            after = together - other.Mass * bounce * (mine - theirs) / both;
            theirsAfter = together + body.Mass * bounce * (mine - theirs) / both;
        }

        body.Velocity = sideways ? new Vector2(after, body.Velocity.Y) : new Vector2(body.Velocity.X, after);
        other.Velocity = sideways ? new Vector2(theirsAfter, other.Velocity.Y) : new Vector2(other.Velocity.X, theirsAfter);
    }

    // Whether two bodies are allowed to collide (group exclusion + 32-bit layer/mask filtering)
    private static bool SameGroup(PhysicsBodyComponent2D a, PhysicsBodyComponent2D b) =>
        a.CollisionGroup != 0 && a.CollisionGroup == b.CollisionGroup;

    private static bool CanCollide(PhysicsBodyComponent2D a, PhysicsBodyComponent2D b) =>
        !SameGroup(a, b)
        && (a.CollisionLayer & b.CollisionMask) != 0
        && (b.CollisionLayer & a.CollisionMask) != 0;

    private static int ComputeCcdSubsteps(PhysicsBodyComponent2D body, float dt)
    {
        if (!body.ContinuousCollision || body.DynamicFixtures.Count == 0)
            return 1;

        float minExtent = float.MaxValue;
        for (int i = 0; i < body.DynamicFixtures.Count; i++)
        {
            if (PhysicsShape.TryGetLocal(body.DynamicFixtures[i], out var local))
            {
                Vector2 sz = local.Max - local.Min;
                minExtent = MathF.Min(minExtent, MathF.Min(sz.X, sz.Y));
            }
        }

        if (minExtent <= 0.01f || minExtent == float.MaxValue)
            return 1;

        float travel = body.Velocity.Length() * dt;
        int steps = (int)MathF.Ceiling(travel / (minExtent * 0.5f));
        return Math.Clamp(steps, 1, 8);
    }

    private static void ApplyContactFriction(PhysicsBodyComponent2D body, PhysicsBodyComponent2D other, bool verticalContact, float dt)
    {
        float mu = body.Friction > 0.0f && other.Friction > 0.0f
            ? MathF.Sqrt(body.Friction * other.Friction)
            : MathF.Max(body.Friction, other.Friction);
        if (mu <= 0.0f) return;

        float damp = MathF.Max(0.0f, 1.0f - mu * 10.0f * dt);
        if (verticalContact)
            body.Velocity = new Vector2(body.Velocity.X * damp, body.Velocity.Y);
        else
            body.Velocity = new Vector2(body.Velocity.X, body.Velocity.Y * damp);
    }

    private static bool IsStandingOnBody(PhysicsBodyComponent2D dynamicBody, PhysicsBodyComponent2D platform)
    {
        Vector2 probePos = dynamicBody.Position - new Vector2(0.0f, 1.5f);
        for (int i = 0; i < dynamicBody.DynamicFixtures.Count; i++)
        {
            IPhysicsFixture dynFix = dynamicBody.DynamicFixtures[i];
            for (int j = 0; j < platform.DynamicFixtures.Count; j++)
            {
                IPhysicsFixture platFix = platform.DynamicFixtures[j];
                if (!dynFix.TestIntersection(platFix, dynamicBody.Position, platform.Position) &&
                    dynFix.TestIntersection(platFix, probePos, platform.Position))
                {
                    return true;
                }
            }
        }
        return false;
    }

    /// <summary>
    /// Helper method to find the static fixtures a fixture could run into while its body moves from one position to another.
    /// </summary>
    private ReadOnlySpan<int> FindStaticCandidates(IPhysicsFixture fixture, Vector2 from, Vector2 to)
    {
        if (!PhysicsShape.TryGetLocal(fixture, out var local)) return default;

        return staticGrid.Query(Vector2.Min(from, to) + local.Min, Vector2.Max(from, to) + local.Max);
    }

    /// <summary>
    /// Whether a fixture, with its body at a position, is inside anything static. For fitting a body that changes
    /// shape (a fighter whose box follows the frame they're drawn on) somewhere it doesn't stick into the map.
    /// Simulation thread, like the rest of the physics.
    /// </summary>
    public bool OverlapsStatic(IPhysicsFixture fixture, Vector2 bodyPosition)
    {
        foreach (int candidate in FindStaticCandidates(fixture, bodyPosition, bodyPosition))
        {
            // A platform is passed through, so a body sticking into one isn't stuck in anything
            IPhysicsFixture other = staticGrid.GetFixture(candidate);
            if (other.OneWay) continue;

            if (fixture.TestIntersection(other, bodyPosition, staticGrid.GetBodyPosition(candidate)))
                return true;
        }

        return false;
    }

    private void UpdateParticles(float dt)
    {
        if (particleGroups.Count == 0 && particleFeeds.Count == 0) return;

        // The bodies are few, so their fixtures are simply placed in the world once and tested by every particle
        int shapeCount = 0;
        Vector2 bodiesMin = new(float.MaxValue), bodiesMax = new(float.MinValue);
        foreach (var body in DynamicBodies)
        {
            // What the body has for particles in particular, or else what it stands on the map with
            foreach (var fixture in body.ParticleFixtures.Count > 0 ? body.ParticleFixtures : body.DynamicFixtures)
            {
                if (!PhysicsShape.TryCreate(fixture, body.Position, body.Velocity, out var shape)) continue;

                if (shapeCount == dynamicShapes.Length)
                {
                    Array.Resize(ref dynamicShapes, dynamicShapes.Length * 2);
                }
                dynamicShapes[shapeCount++] = shape;

                // Most particles are nowhere near a body, one box around all of them rules those out in a single test
                bodiesMin = Vector2.Min(bodiesMin, shape.Min);
                bodiesMax = Vector2.Max(bodiesMax, shape.Max);
            }
        }

        foreach (var group in particleGroups)
        {
            group.Step(staticGrid, dynamicShapes.AsSpan(0, shapeCount), bodiesMin, bodiesMax, dt);
        }

        foreach (var feed in particleFeeds)
        {
            feed.Publish(staticGrid, dynamicShapes.AsSpan(0, shapeCount));
        }
    }
    /// <summary>
    /// Publishes the outlines of the debug view, if it is on, for frames that are drawn alongside the simulation.
    /// Simulation thread, at the end of every tick.
    /// </summary>
    public override void Capture()
    {
        if (RenderDebug)
            DebugRenderer.Capture();
    }

    public override void Render(float dt)
    {
        // Drawn alongside the simulation, the outlines are the ones it published, the bodies are moving meanwhile
        if (RenderDebug)
            DebugRenderer.Render(dt);
    }

    /// <summary>
    /// Helper method to write the outline of every fixture of every body down for the debug renderer, as the bodies
    /// are now. Simulation thread, at the end of every tick (see <see cref="PrimitiveRenderer.Describe"/>).
    /// </summary>
    private void OutlineBodies(ShapeList shapes)
    {
        float width = DebugLineWidth;

        foreach (var body in StaticBodies)
        {
            DrawBody(shapes, width, body, body.DynamicFixtures, new Vector3(1, 0, 0));
            DrawBody(shapes, width, body, body.KinematicFixtures, new Vector3(1, 1, 0));
        }
        foreach (var body in KinematicBodies)
        {
            DrawBody(shapes, width, body, body.DynamicFixtures, new Vector3(0.8f, 0.3f, 1.0f));
            DrawBody(shapes, width, body, body.KinematicFixtures, new Vector3(1, 1, 0));
        }
        foreach (var body in DynamicBodies)
        {
            DrawBody(shapes, width, body, body.DynamicFixtures, new Vector3(0, 0, 1));
            DrawBody(shapes, width, body, body.KinematicFixtures, new Vector3(0, 1, 1));
            DrawBody(shapes, width, body, body.ParticleFixtures, new Vector3(0, 1, 0));
        }
        for (int j = 0; j < Joints.Count; j++)
        {
            if (Joints[j].Enabled)
                shapes.Line(Joints[j].WorldAnchorA, Joints[j].WorldAnchorB, width, new Vector3(1.0f, 0.6f, 0.2f));
        }
    }

    private static void DrawBody(ShapeList shapes, float width, PhysicsBodyComponent2D body, List<IPhysicsFixture> fixtures, Vector3 colour)
    {
        foreach (var fixture in fixtures)
        {
            if (fixture is CirclePhysicsFixture c)
            {
                shapes.Circle(body.Position + c.Position, c.Radius, width, c.DebugColour ?? colour);
            }
            else if (fixture is OutlinePhysicsFixture outline)
            {
                var pieces = outline.Segments;
                for (int i = 0; i + 1 < pieces.Length; i += 2)
                    shapes.Line(body.Position + pieces[i], body.Position + pieces[i + 1], width, outline.DebugColour ?? colour);
            }
            else if (fixture is RectanglePhysicsFixture r)
            {
                shapes.Rectangle(
                    new Vector2(body.Position.X + r.Bounds.Left, body.Position.Y + r.Bounds.Top),
                    new Vector2(body.Position.X + r.Bounds.Right, body.Position.Y + r.Bounds.Bottom),
                    width,
                    r.DebugColour ?? colour);
            }
            else if (fixture is PolygonPhysicsFixture poly)
            {
                Vector3 col = poly.DebugColour ?? colour;
                ReadOnlySpan<Vector2> verts = poly.Vertices;
                for (int i = 0; i < verts.Length; i++)
                    shapes.Line(body.Position + verts[i], body.Position + verts[(i + 1) % verts.Length], width, col);
            }
            else if (fixture is CapsulePhysicsFixture cap)
            {
                Vector3 col = cap.DebugColour ?? colour;
                Vector2 a = body.Position + cap.PointA, b = body.Position + cap.PointB;
                shapes.Circle(a, cap.Radius, width, col);
                shapes.Circle(b, cap.Radius, width, col);
                Vector2 ab = b - a;
                float len = ab.Length();
                if (len > 1e-4f)
                {
                    Vector2 perp = new(-ab.Y / len * cap.Radius, ab.X / len * cap.Radius);
                    shapes.Line(a + perp, b + perp, width, col);
                    shapes.Line(a - perp, b - perp, width, col);
                }
            }
            else if (fixture is EdgePhysicsFixture edge)
            {
                Vector3 col = edge.DebugColour ?? colour;
                int segs = edge.SegmentCount;
                for (int i = 0; i < segs; i++)
                {
                    var (a, b) = edge.GetSegment(i, body.Position);
                    shapes.Line(a, b, width, col);
                }
            }
        }
    }
}
