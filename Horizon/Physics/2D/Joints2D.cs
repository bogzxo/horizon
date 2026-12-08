using System.Numerics;

namespace Horizon.Physics;

/// <summary>Base contract for 2D physics joints/constraints solved by <see cref="PhysicsWorld"/>.</summary>
public interface IPhysicsJoint2D
{
    bool Enabled { get; set; }
    PhysicsBodyComponent2D BodyA { get; }
    PhysicsBodyComponent2D? BodyB { get; }
    Vector2 WorldAnchorA { get; }
    Vector2 WorldAnchorB { get; }
    void Solve(float dt);
}

/// <summary>Maintains a fixed or bounded distance between two bodies (or a body and a world anchor).</summary>
public sealed class DistanceJoint2D : IPhysicsJoint2D
{
    public bool Enabled { get; set; } = true;
    public PhysicsBodyComponent2D BodyA { get; }
    public PhysicsBodyComponent2D? BodyB { get; }
    public Vector2 AnchorA { get; set; }
    public Vector2 AnchorB { get; set; }
    public float Distance { get; set; }
    public float Compliance { get; set; } = 0.0f;

    public Vector2 WorldAnchorA => BodyA.Position + AnchorA;
    public Vector2 WorldAnchorB => BodyB is not null ? BodyB.Position + AnchorB : AnchorB;

    public DistanceJoint2D(PhysicsBodyComponent2D bodyA, PhysicsBodyComponent2D? bodyB, float distance, Vector2 anchorA = default, Vector2 anchorB = default)
    {
        BodyA = bodyA ?? throw new ArgumentNullException(nameof(bodyA));
        BodyB = bodyB;
        Distance = MathF.Max(0.0f, distance);
        AnchorA = anchorA;
        AnchorB = anchorB;
    }

    public void Solve(float dt)
    {
        if (!Enabled || dt <= 0.0f) return;

        float invA = BodyA.SimulationType == PhysicsBodySimulationType.Dynamic ? BodyA.InverseMass : 0.0f;
        float invB = BodyB is { SimulationType: PhysicsBodySimulationType.Dynamic } ? BodyB.InverseMass : 0.0f;
        float invSum = invA + invB;
        if (invSum <= 0.0f) return;

        Vector2 delta = WorldAnchorB - WorldAnchorA;
        float len = delta.Length();
        if (len <= 1e-6f) return;

        float error = len - Distance;
        if (MathF.Abs(error) <= 1e-5f) return;

        Vector2 dir = delta / len;
        float stiffness = Compliance > 0.0f ? 1.0f / (1.0f + Compliance / (dt * dt)) : 1.0f;
        float corr = error * stiffness / invSum;

        if (invA > 0.0f)
        {
            Vector2 moveA = dir * (corr * invA);
            BodyA.Position += moveA;
            BodyA.Velocity += moveA / dt;
        }
        if (BodyB is not null && invB > 0.0f)
        {
            Vector2 moveB = -dir * (corr * invB);
            BodyB.Position += moveB;
            BodyB.Velocity += moveB / dt;
        }
    }
}

/// <summary>Hooke's-law spring + damper force connecting two bodies or a body and a world anchor.</summary>
public sealed class SpringJoint2D : IPhysicsJoint2D
{
    public bool Enabled { get; set; } = true;
    public PhysicsBodyComponent2D BodyA { get; }
    public PhysicsBodyComponent2D? BodyB { get; }
    public Vector2 AnchorA { get; set; }
    public Vector2 AnchorB { get; set; }
    public float RestLength { get; set; }
    public float Stiffness { get; set; } = 80.0f;
    public float Damping { get; set; } = 6.0f;

    public Vector2 WorldAnchorA => BodyA.Position + AnchorA;
    public Vector2 WorldAnchorB => BodyB is not null ? BodyB.Position + AnchorB : AnchorB;

    public SpringJoint2D(PhysicsBodyComponent2D bodyA, PhysicsBodyComponent2D? bodyB, float restLength, float stiffness = 80.0f, float damping = 6.0f, Vector2 anchorA = default, Vector2 anchorB = default)
    {
        BodyA = bodyA ?? throw new ArgumentNullException(nameof(bodyA));
        BodyB = bodyB;
        RestLength = MathF.Max(0.0f, restLength);
        Stiffness = stiffness;
        Damping = damping;
        AnchorA = anchorA;
        AnchorB = anchorB;
    }

    public void Solve(float dt)
    {
        if (!Enabled || dt <= 0.0f) return;

        Vector2 delta = WorldAnchorB - WorldAnchorA;
        float len = delta.Length();
        if (len <= 1e-6f) return;

        Vector2 dir = delta / len;
        float stretch = len - RestLength;
        Vector2 relVel = (BodyB?.Velocity ?? Vector2.Zero) - BodyA.Velocity;
        float dampingForce = Vector2.Dot(relVel, dir) * Damping;
        Vector2 force = dir * (stretch * Stiffness + dampingForce);

        if (BodyA.SimulationType == PhysicsBodySimulationType.Dynamic)
            BodyA.ApplyImpulse(force * dt);
        if (BodyB is { SimulationType: PhysicsBodySimulationType.Dynamic })
            BodyB.ApplyImpulse(-force * dt);
    }
}

/// <summary>Locks the relative world offset between two bodies.</summary>
public sealed class WeldJoint2D : IPhysicsJoint2D
{
    public bool Enabled { get; set; } = true;
    public PhysicsBodyComponent2D BodyA { get; }
    public PhysicsBodyComponent2D? BodyB { get; }
    public Vector2 RelativeOffset { get; set; }

    public Vector2 WorldAnchorA => BodyA.Position;
    public Vector2 WorldAnchorB => BodyB?.Position ?? (BodyA.Position + RelativeOffset);

    public WeldJoint2D(PhysicsBodyComponent2D bodyA, PhysicsBodyComponent2D bodyB, Vector2? relativeOffset = null)
    {
        BodyA = bodyA ?? throw new ArgumentNullException(nameof(bodyA));
        BodyB = bodyB ?? throw new ArgumentNullException(nameof(bodyB));
        RelativeOffset = relativeOffset ?? (bodyB.Position - bodyA.Position);
    }

    public void Solve(float dt)
    {
        if (!Enabled || BodyB is null || dt <= 0.0f) return;

        float invA = BodyA.SimulationType == PhysicsBodySimulationType.Dynamic ? BodyA.InverseMass : 0.0f;
        float invB = BodyB.SimulationType == PhysicsBodySimulationType.Dynamic ? BodyB.InverseMass : 0.0f;
        float invSum = invA + invB;
        if (invSum <= 0.0f) return;

        Vector2 error = (BodyB.Position - BodyA.Position) - RelativeOffset;
        if (error.LengthSquared() <= 1e-8f) return;

        if (invA > 0.0f)
        {
            Vector2 moveA = error * (invA / invSum);
            BodyA.Position += moveA;
            BodyA.Velocity += moveA / dt;
        }
        if (invB > 0.0f)
        {
            Vector2 moveB = -error * (invB / invSum);
            BodyB.Position += moveB;
            BodyB.Velocity += moveB / dt;
        }
    }
}

/// <summary>Pins a body at a hinge radius around an anchor (with optional tangential motor speed).</summary>
public sealed class RevoluteJoint2D : IPhysicsJoint2D
{
    public bool Enabled { get; set; } = true;
    public PhysicsBodyComponent2D BodyA { get; }
    public PhysicsBodyComponent2D? BodyB { get; }
    public Vector2 WorldPivot { get; set; }
    public float Radius { get; set; }
    public float MotorAngularSpeed { get; set; }

    public Vector2 WorldAnchorA => BodyA.Position;
    public Vector2 WorldAnchorB => BodyB?.Position ?? WorldPivot;

    public RevoluteJoint2D(PhysicsBodyComponent2D bodyA, Vector2 worldPivot, float? radius = null)
    {
        BodyA = bodyA ?? throw new ArgumentNullException(nameof(bodyA));
        WorldPivot = worldPivot;
        Radius = radius ?? Vector2.Distance(bodyA.Position, worldPivot);
    }

    public void Solve(float dt)
    {
        if (!Enabled || BodyA.SimulationType != PhysicsBodySimulationType.Dynamic || dt <= 0.0f)
            return;

        Vector2 pivot = WorldAnchorB;
        Vector2 radial = BodyA.Position - pivot;
        float len = radial.Length();
        if (len <= 1e-6f) return;

        Vector2 n = radial / len;
        if (Radius > 0.0f)
        {
            Vector2 targetPos = pivot + n * Radius;
            BodyA.Position = targetPos;
            // Remove radial velocity component
            float vRad = Vector2.Dot(BodyA.Velocity, n);
            BodyA.Velocity -= n * vRad;

            if (MotorAngularSpeed != 0.0f)
            {
                Vector2 tangent = new(-n.Y, n.X);
                BodyA.Velocity = tangent * (MotorAngularSpeed * Radius);
            }
        }
        else
        {
            BodyA.Position = pivot;
            BodyA.Velocity = Vector2.Zero;
        }
    }
}
