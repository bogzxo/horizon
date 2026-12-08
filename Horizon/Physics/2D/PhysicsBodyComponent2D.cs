using System.Numerics;

using Horizon.Core;
using Horizon.Core.Components;
using Horizon.Physics.Fixtures;

namespace Horizon.Physics;

/// <summary>Contact information reported by <see cref="PhysicsBodyComponent2D"/> collision and trigger lifecycle events.</summary>
public readonly record struct Contact2D(
    PhysicsBodyComponent2D OtherBody,
    IPhysicsFixture LocalFixture,
    IPhysicsFixture OtherFixture,
    Vector2 Point,
    Vector2 Normal,
    bool IsTrigger);

public sealed class PhysicsBodyComponent2D : GameComponent
{
    public override ComponentCapabilities Capabilities => ComponentCapabilities.UpdateState;
    public PhysicsBodySimulationType SimulationType { get; init; }
    public List<IPhysicsFixture> KinematicFixtures { get; init; } = [];
    public List<IPhysicsFixture> DynamicFixtures { get; init; } = [];

    /// <summary>
    /// What particles run into of this body. Left empty that is its dynamic fixtures, the same things it stands on
    /// the map with. A body that has something better to offer them (the outline of its sprite, see
    /// <see cref="OutlinePhysicsFixture"/>) puts it here, and they collide with that instead.
    /// </summary>
    public List<IPhysicsFixture> ParticleFixtures { get; init; } = [];

    // TODO this should not be publicly mutable, the simulation loop of the world should be the only one moving it.
    // Everybody and their dog teleports bodies through here meanwhile
    public Vector2 Position { get; set; }

    public Vector2 Velocity { get; internal set; }
    public Vector2 Force { get; internal set; }
    public float Mass { get; set; } = 1.0f;
    public float Restitution { get; set; } = 0.3f;
    public float LinearDrag { get; set; } = 0.0f;

    /// <summary>
    /// How many times the world's gravity this body falls with, 1 like everything else. Somebody knocked into the
    /// air in a fighting game floats on half of it so they can be hit again on the way down, a balloon has less
    /// than none. Gravity stays an acceleration either way, the mass still has no say.
    /// </summary>
    public float GravityScale { get; set; } = 1.0f;

    /// <summary>
    /// The fastest the body falls along the world's gravity, in units a second, 0 for no limit. Anything it is
    /// going over that is taken off at the end of the step, so a body thrown downwards slows to it as well. A
    /// body with drag has a top speed of its own and doesn't need one, a body without it falls quicker and
    /// quicker forever unless it's told.
    /// </summary>
    public float MaxFallSpeed { get; set; } = 0.0f;

    /// <summary>
    /// Whether a move that would end inside of the map is taken as far as it goes, up against whatever is in the
    /// way, rather than not taken at all. Off, which is what it is unless somebody says so, a body that would have
    /// hit the floor this step stays where it was, as much as a step of falling short of it, stops dead and then
    /// falls the rest of the way from standing. Nobody sees that of a crate. Of somebody landing from a jump it
    /// is a hitch three pixels off the ground, every single landing, so a <see cref="CharacterController2D"/>
    /// has it on.
    /// </summary>
    public bool StopsFlush { get; set; }

    /// <summary>
    /// Bodies with the same group pass straight through each other, and don't count as touching either.
    /// Everything else (the map, bodies of another group or of none) they run into as usual.
    /// Zero, which is what a body has until it is told otherwise, is no group at all.
    /// </summary>
    public int CollisionGroup { get; set; }

    /// <summary>32-bit collision category bitfield this body belongs to (default bit 0).</summary>
    [Inspect]
    public uint CollisionLayer { get; set; } = 1u;

    /// <summary>32-bit collision mask defining which <see cref="CollisionLayer"/> bits this body interacts with (default all).</summary>
    [Inspect]
    public uint CollisionMask { get; set; } = uint.MaxValue;

    /// <summary>Tangential surface friction coefficient in [0, 1] applied when sliding along contacts (default 0 for legacy arcade feel).</summary>
    [Inspect(0.0f, 1.0f)]
    public float Friction { get; set; } = 0.0f;

    /// <summary>When true, uses swept substepping so high-speed bodies (projectiles, dashes) do not tunnel through thin colliders.</summary>
    [Inspect]
    public bool ContinuousCollision { get; set; }

    /// <summary>Raised on the physics step when a solid contact with another body begins.</summary>
    public event Action<Contact2D>? CollisionEnter;
    /// <summary>Raised on every subsequent physics step while a solid contact persists.</summary>
    public event Action<Contact2D>? CollisionStay;
    /// <summary>Raised on the physics step when a solid contact with another body ends.</summary>
    public event Action<Contact2D>? CollisionExit;

    /// <summary>Raised on the physics step when a trigger (kinematic fixture) overlap begins.</summary>
    public event Action<Contact2D>? TriggerEnter;
    /// <summary>Raised on every subsequent physics step while a trigger overlap persists.</summary>
    public event Action<Contact2D>? TriggerStay;
    /// <summary>Raised on the physics step when a trigger overlap ends.</summary>
    public event Action<Contact2D>? TriggerExit;

    internal void RaiseCollisionEnter(in Contact2D contact) => CollisionEnter?.Invoke(contact);
    internal void RaiseCollisionStay(in Contact2D contact) => CollisionStay?.Invoke(contact);
    internal void RaiseCollisionExit(in Contact2D contact) => CollisionExit?.Invoke(contact);
    internal void RaiseTriggerEnter(in Contact2D contact) => TriggerEnter?.Invoke(contact);
    internal void RaiseTriggerStay(in Contact2D contact) => TriggerStay?.Invoke(contact);
    internal void RaiseTriggerExit(in Contact2D contact) => TriggerExit?.Invoke(contact);

    /// <summary>
    /// Whether the body falls through the platforms that are <see cref="Fixtures.IPhysicsFixture.OneWay"/> instead
    /// of landing on them, which is how a character drops off one. Switch it on for a few steps and off again, left
    /// on they never stand on one.
    /// </summary>
    public bool PassesOneWay { get; set; }

    private TransformComponent2D? parentTransform;

    public PhysicsBodyComponent2D(Vector2 initialPosition)
    {
        this.Position = initialPosition;
    }
    public PhysicsBodyComponent2D() : this(Vector2.Zero) { }

    public override void Initialize()
    {
        parentTransform = Parent.GetComponent<TransformComponent2D>();
    }

    /// <param name="oneWay">A platform to be landed on from above and passed through every other way, see <see cref="IPhysicsFixture.OneWay"/>.</param>
    public RectanglePhysicsFixture CreateRectangularFixture(Vector2 position, Vector2 size, bool kinematic=false,string tag="", bool oneWay = false)
    {
        var rf = new RectanglePhysicsFixture( position, size, tag) { OneWay = oneWay };
        if (kinematic) this.KinematicFixtures.Add(rf);
        else this.DynamicFixtures.Add(rf);
        return rf;
    }

    /// <summary>
    /// Gives the body an outline for particles to collide with, empty until it is given one (<see cref="OutlinePhysicsFixture.Set"/>).
    /// </summary>
    public OutlinePhysicsFixture CreateOutlineFixture(string tag = "")
    {
        var outline = new OutlinePhysicsFixture(tag);
        this.ParticleFixtures.Add(outline);
        return outline;
    }

    public CirclePhysicsFixture CreateCircleFixture(Vector2 position, float radius, bool kinematic = false, string tag="")
    {
        var cf = new CirclePhysicsFixture( radius, position, tag);
        if (kinematic) this.KinematicFixtures.Add(cf);
        else this.DynamicFixtures.Add(cf);
        return cf;
    }

    public PolygonPhysicsFixture CreatePolygonFixture(ReadOnlySpan<Vector2> vertices, bool kinematic = false, string tag = "")
    {
        var pf = new PolygonPhysicsFixture(vertices, tag);
        if (kinematic) KinematicFixtures.Add(pf);
        else DynamicFixtures.Add(pf);
        return pf;
    }

    public CapsulePhysicsFixture CreateCapsuleFixture(Vector2 center, float width, float height, bool kinematic = false, string tag = "")
    {
        var cap = CapsulePhysicsFixture.CreateVertical(center, width, height, tag);
        if (kinematic) KinematicFixtures.Add(cap);
        else DynamicFixtures.Add(cap);
        return cap;
    }

    public EdgePhysicsFixture CreateEdgeFixture(ReadOnlySpan<Vector2> vertices, bool closed = false, float thickness = 0.5f, bool kinematic = false, string tag = "")
    {
        var ef = new EdgePhysicsFixture(vertices, closed, thickness, tag);
        if (kinematic) KinematicFixtures.Add(ef);
        else DynamicFixtures.Add(ef);
        return ef;
    }

    public float InverseMass => Mass <= 0.0f ? 0.0f : 1.0f / Mass;
    public Vector2 Acceleration => InverseMass <= 0.0f ? Vector2.Zero : Force * InverseMass;

    public void ApplyForce(Vector2 force)
    {
        if (SimulationType != PhysicsBodySimulationType.Dynamic)
            return;

        Force += force;
    }

    public void ApplyImpulse(Vector2 impulse)
    {
        if (SimulationType != PhysicsBodySimulationType.Dynamic || InverseMass <= 0.0f)
            return;

        Velocity += impulse * InverseMass;
    }

    public void SetVelocity(Vector2 velocity)
    {
        Velocity = velocity;
    }

    public void ResetForces()
    {
        Force = Vector2.Zero;
    }

    public override void Render(float dt)
    {
        // physics bodies have nothing to draw, the transform is brought along in UpdateState
    }

    public override void UpdateState(float dt)
    {
        if (!Enabled || parentTransform is null)
            return;

        parentTransform.Position = Position;
    }
}