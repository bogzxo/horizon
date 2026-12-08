using System.Numerics;

using Horizon.Physics.Simulation;

namespace Horizon.Physics.Fixtures;

/// <summary>
/// 2D capsule collider (line segment from <see cref="PointA"/> to <see cref="PointB"/> inflated by <see cref="Radius"/>).
/// Prevents edge snagging on tile seams and slopes for 2D characters and projectiles.
/// </summary>
public sealed class CapsulePhysicsFixture : IPhysicsFixture
{
    public string Tag { get; init; }
    public bool IsTouching { get; set; }
    public HashSet<IPhysicsFixture> ActiveContacts { get; } = new(4);
    public Vector3? DebugColour { get; set; }
    public bool OneWay { get; init; }
    public PhysicsFixtureShape Shape { get; init; } = PhysicsFixtureShape.Capsule;

    public Vector2 PointA { get; }
    public Vector2 PointB { get; }
    public float Radius { get; }

    private readonly PhysicsShape _localShape;
    internal ref readonly PhysicsShape LocalShape => ref _localShape;

    public CapsulePhysicsFixture(Vector2 pointA, Vector2 pointB, float radius, string tag = "")
    {
        Tag = tag;
        PointA = pointA;
        PointB = pointB;
        Radius = MathF.Max(0.001f, radius);
        Vector2 pad = new(Radius);
        _localShape = new PhysicsShape
        {
            Min = Vector2.Min(pointA, pointB) - pad,
            Max = Vector2.Max(pointA, pointB) + pad
        };
    }

    /// <summary>Creates a vertical capsule centered at <paramref name="center"/> with total <paramref name="width"/> and <paramref name="height"/>.</summary>
    public static CapsulePhysicsFixture CreateVertical(Vector2 center, float width, float height, string tag = "")
    {
        float radius = MathF.Max(0.001f, width * 0.5f);
        float halfSeg = MathF.Max(0.0f, height * 0.5f - radius);
        return new CapsulePhysicsFixture(
            new Vector2(center.X, center.Y - halfSeg),
            new Vector2(center.X, center.Y + halfSeg),
            radius,
            tag);
    }

    public bool TestIntersection(in IPhysicsFixture other, Vector2 positionOffset, Vector2 otherPositionOffset)
    {
        return other switch
        {
            CapsulePhysicsFixture cap => IntersectsCapsuleCapsule(this, positionOffset, cap, otherPositionOffset),
            CirclePhysicsFixture circle => IntersectsCapsuleCircle(this, positionOffset, circle, otherPositionOffset),
            RectanglePhysicsFixture rect => IntersectsCapsuleRectangle(this, positionOffset, rect, otherPositionOffset),
            PolygonPhysicsFixture poly => IntersectsCapsulePolygon(this, positionOffset, poly, otherPositionOffset),
            EdgePhysicsFixture edge => EdgePhysicsFixture.IntersectsEdgeCapsule(edge, otherPositionOffset, this, positionOffset),
            _ => false
        };
    }

    internal bool ContainsPoint(Vector2 worldPoint, Vector2 offset) =>
        PolygonPhysicsFixture.SegmentDistanceSquared(worldPoint, PointA + offset, PointB + offset) <= Radius * Radius;

    public static bool IntersectsCapsuleCapsule(CapsulePhysicsFixture a, Vector2 offsetA, CapsulePhysicsFixture b, Vector2 offsetB)
    {
        float rSum = a.Radius + b.Radius;
        float distSq = PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(
            a.PointA + offsetA, a.PointB + offsetA,
            b.PointA + offsetB, b.PointB + offsetB);
        return distSq <= rSum * rSum;
    }

    public static bool IntersectsCapsuleCircle(CapsulePhysicsFixture cap, Vector2 capOffset, CirclePhysicsFixture circle, Vector2 circleOffset)
    {
        float rSum = cap.Radius + circle.Radius;
        float distSq = PolygonPhysicsFixture.SegmentDistanceSquared(
            circleOffset + circle.Position,
            cap.PointA + capOffset,
            cap.PointB + capOffset);
        return distSq <= rSum * rSum;
    }

    public static bool IntersectsCapsuleRectangle(CapsulePhysicsFixture cap, Vector2 capOffset, RectanglePhysicsFixture rect, Vector2 rectOffset)
    {
        Vector2 a = cap.PointA + capOffset;
        Vector2 b = cap.PointB + capOffset;
        float minX = rectOffset.X + rect.Bounds.Left;
        float maxX = rectOffset.X + rect.Bounds.Right;
        float minY = rectOffset.Y + rect.Bounds.Top;
        float maxY = rectOffset.Y + rect.Bounds.Bottom;

        // Endpoints inside box
        if ((a.X >= minX && a.X <= maxX && a.Y >= minY && a.Y <= maxY) ||
            (b.X >= minX && b.X <= maxX && b.Y >= minY && b.Y <= maxY))
            return true;

        float rSq = cap.Radius * cap.Radius;
        Vector2 c0 = new(minX, minY), c1 = new(maxX, minY), c2 = new(maxX, maxY), c3 = new(minX, maxY);

        if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c0, c1) <= rSq) return true;
        if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c1, c2) <= rSq) return true;
        if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c2, c3) <= rSq) return true;
        if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c3, c0) <= rSq) return true;

        return false;
    }

    public static bool IntersectsCapsulePolygon(CapsulePhysicsFixture cap, Vector2 capOffset, PolygonPhysicsFixture poly, Vector2 polyOffset)
    {
        Vector2 a = cap.PointA + capOffset;
        Vector2 b = cap.PointB + capOffset;
        if (poly.ContainsPoint(a, polyOffset) || poly.ContainsPoint(b, polyOffset))
            return true;

        float rSq = cap.Radius * cap.Radius;
        ReadOnlySpan<Vector2> verts = poly.Vertices;
        for (int i = 0; i < verts.Length; i++)
        {
            Vector2 v0 = verts[i] + polyOffset;
            Vector2 v1 = verts[(i + 1) % verts.Length] + polyOffset;
            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, v0, v1) <= rSq)
                return true;
        }
        return false;
    }
}
