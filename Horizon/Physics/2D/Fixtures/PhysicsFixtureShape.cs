namespace Horizon.Physics.Fixtures;

public enum PhysicsFixtureShape
{
    Rectangle,
    Circle,

    // Any shape at all, as the lines around it. Only particles collide with these, see OutlinePhysicsFixture
    Outline,

    /// <summary>Convex 2D polygon (supports slopes, ramps, and rotated OBBs via SAT).</summary>
    Polygon,

    /// <summary>2D capsule (line segment inflated by a radius — ideal for character controllers).</summary>
    Capsule,

    /// <summary>Open or closed polyline edge chain.</summary>
    Edge
}
