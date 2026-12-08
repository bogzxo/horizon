using System.Numerics;

using Horizon.Physics.Simulation;

namespace Horizon.Physics.Fixtures;

/// <summary>
/// Open or closed chain of 2D line segments for terrain surfaces, slopes, walls, and thin barriers.
/// </summary>
public sealed class EdgePhysicsFixture : IPhysicsFixture
{
    public string Tag { get; init; }
    public bool IsTouching { get; set; }
    public HashSet<IPhysicsFixture> ActiveContacts { get; } = new(4);
    public Vector3? DebugColour { get; set; }
    public bool OneWay { get; init; }
    public PhysicsFixtureShape Shape { get; init; } = PhysicsFixtureShape.Edge;

    private readonly Vector2[] _vertices;
    private readonly PhysicsShape _localShape;

    public ReadOnlySpan<Vector2> Vertices => _vertices;
    public bool Closed { get; }
    public float HalfThickness { get; }

    internal ref readonly PhysicsShape LocalShape => ref _localShape;

    public EdgePhysicsFixture(ReadOnlySpan<Vector2> vertices, bool closed = false, float thickness = 0.5f, string tag = "")
    {
        if (vertices.Length < 2)
            throw new ArgumentException("An edge chain requires at least 2 vertices.", nameof(vertices));

        Tag = tag;
        Closed = closed;
        HalfThickness = MathF.Max(0.0f, thickness * 0.5f);
        _vertices = vertices.ToArray();

        Vector2 min = new(float.MaxValue), max = new(float.MinValue);
        for (int i = 0; i < _vertices.Length; i++)
        {
            min = Vector2.Min(min, _vertices[i]);
            max = Vector2.Max(max, _vertices[i]);
        }
        Vector2 pad = new(HalfThickness);
        _localShape = new PhysicsShape { Min = min - pad, Max = max + pad };
    }

    public int SegmentCount => Closed ? _vertices.Length : _vertices.Length - 1;

    public (Vector2 A, Vector2 B) GetSegment(int index, Vector2 offset) =>
        (_vertices[index] + offset, _vertices[(index + 1) % _vertices.Length] + offset);

    public bool TestIntersection(in IPhysicsFixture other, Vector2 positionOffset, Vector2 otherPositionOffset)
    {
        return other switch
        {
            CirclePhysicsFixture c => IntersectsEdgeCircle(this, positionOffset, c, otherPositionOffset),
            RectanglePhysicsFixture r => IntersectsEdgeRectangle(this, positionOffset, r, otherPositionOffset),
            CapsulePhysicsFixture cap => IntersectsEdgeCapsule(this, positionOffset, cap, otherPositionOffset),
            PolygonPhysicsFixture poly => IntersectsEdgePolygon(this, positionOffset, poly, otherPositionOffset),
            EdgePhysicsFixture e => IntersectsEdgeEdge(this, positionOffset, e, otherPositionOffset),
            _ => false
        };
    }

    public static bool IntersectsEdgeCircle(EdgePhysicsFixture edge, Vector2 edgeOffset, CirclePhysicsFixture circle, Vector2 circleOffset)
    {
        float r = circle.Radius + edge.HalfThickness;
        float rSq = r * r;
        Vector2 center = circleOffset + circle.Position;
        int segs = edge.SegmentCount;
        for (int i = 0; i < segs; i++)
        {
            var (a, b) = edge.GetSegment(i, edgeOffset);
            if (PolygonPhysicsFixture.SegmentDistanceSquared(center, a, b) <= rSq)
                return true;
        }
        return false;
    }

    public static bool IntersectsEdgeCapsule(EdgePhysicsFixture edge, Vector2 edgeOffset, CapsulePhysicsFixture cap, Vector2 capOffset)
    {
        float r = cap.Radius + edge.HalfThickness;
        float rSq = r * r;
        Vector2 ca = cap.PointA + capOffset, cb = cap.PointB + capOffset;
        int segs = edge.SegmentCount;
        for (int i = 0; i < segs; i++)
        {
            var (a, b) = edge.GetSegment(i, edgeOffset);
            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(ca, cb, a, b) <= rSq)
                return true;
        }
        return false;
    }

    public static bool IntersectsEdgeRectangle(EdgePhysicsFixture edge, Vector2 edgeOffset, RectanglePhysicsFixture rect, Vector2 rectOffset)
    {
        float minX = rectOffset.X + rect.Bounds.Left;
        float maxX = rectOffset.X + rect.Bounds.Right;
        float minY = rectOffset.Y + rect.Bounds.Top;
        float maxY = rectOffset.Y + rect.Bounds.Bottom;
        Vector2 c0 = new(minX, minY), c1 = new(maxX, minY), c2 = new(maxX, maxY), c3 = new(minX, maxY);
        float tSq = edge.HalfThickness * edge.HalfThickness;

        int segs = edge.SegmentCount;
        for (int i = 0; i < segs; i++)
        {
            var (a, b) = edge.GetSegment(i, edgeOffset);
            if ((a.X >= minX && a.X <= maxX && a.Y >= minY && a.Y <= maxY) ||
                (b.X >= minX && b.X <= maxX && b.Y >= minY && b.Y <= maxY))
                return true;

            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c0, c1) <= tSq) return true;
            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c1, c2) <= tSq) return true;
            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c2, c3) <= tSq) return true;
            if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, c3, c0) <= tSq) return true;
        }
        return false;
    }

    public static bool IntersectsEdgePolygon(EdgePhysicsFixture edge, Vector2 edgeOffset, PolygonPhysicsFixture poly, Vector2 polyOffset)
    {
        float tSq = edge.HalfThickness * edge.HalfThickness;
        ReadOnlySpan<Vector2> pVerts = poly.Vertices;
        int segs = edge.SegmentCount;
        for (int i = 0; i < segs; i++)
        {
            var (a, b) = edge.GetSegment(i, edgeOffset);
            if (poly.ContainsPoint(a, polyOffset) || poly.ContainsPoint(b, polyOffset))
                return true;

            for (int j = 0; j < pVerts.Length; j++)
            {
                Vector2 v0 = pVerts[j] + polyOffset;
                Vector2 v1 = pVerts[(j + 1) % pVerts.Length] + polyOffset;
                if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a, b, v0, v1) <= tSq)
                    return true;
            }
        }
        return false;
    }

    public static bool IntersectsEdgeEdge(EdgePhysicsFixture a, Vector2 offsetA, EdgePhysicsFixture b, Vector2 offsetB)
    {
        float r = a.HalfThickness + b.HalfThickness;
        float rSq = r * r;
        int sa = a.SegmentCount, sb = b.SegmentCount;
        for (int i = 0; i < sa; i++)
        {
            var (a0, a1) = a.GetSegment(i, offsetA);
            for (int j = 0; j < sb; j++)
            {
                var (b0, b1) = b.GetSegment(j, offsetB);
                if (PolygonPhysicsFixture.SegmentToSegmentDistanceSquared(a0, a1, b0, b1) <= rSq)
                    return true;
            }
        }
        return false;
    }
}
