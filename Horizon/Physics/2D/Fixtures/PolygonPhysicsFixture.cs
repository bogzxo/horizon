using System.Numerics;

using Horizon.Physics.Simulation;

namespace Horizon.Physics.Fixtures;

/// <summary>
/// Convex 2D polygon collider supporting arbitrary slopes, ramps, and rotated OBBs using
/// Separating Axis Theorem (SAT) intersection tests. Vertices are stored in body-local space.
/// </summary>
public sealed class PolygonPhysicsFixture : IPhysicsFixture
{
    public string Tag { get; init; }
    public bool IsTouching { get; set; }
    public HashSet<IPhysicsFixture> ActiveContacts { get; } = new(4);
    public Vector3? DebugColour { get; set; }
    public bool OneWay { get; init; }
    public PhysicsFixtureShape Shape { get; init; } = PhysicsFixtureShape.Polygon;

    private readonly Vector2[] _vertices;
    private readonly Vector2[] _normals;
    private readonly PhysicsShape _localShape;

    public ReadOnlySpan<Vector2> Vertices => _vertices;
    public ReadOnlySpan<Vector2> Normals => _normals;
    internal ref readonly PhysicsShape LocalShape => ref _localShape;

    public PolygonPhysicsFixture(ReadOnlySpan<Vector2> vertices, string tag = "")
    {
        if (vertices.Length < 3)
            throw new ArgumentException("A convex polygon requires at least 3 vertices.", nameof(vertices));

        Tag = tag;
        _vertices = vertices.ToArray();
        _normals = new Vector2[_vertices.Length];

        // Determine winding so outward normals are consistent regardless of CW/CCW input
        float signedArea2 = 0.0f;
        Vector2 min = new(float.MaxValue), max = new(float.MinValue);
        for (int i = 0; i < _vertices.Length; i++)
        {
            Vector2 a = _vertices[i];
            Vector2 b = _vertices[(i + 1) % _vertices.Length];
            signedArea2 += a.X * b.Y - b.X * a.Y;
            min = Vector2.Min(min, a);
            max = Vector2.Max(max, a);
        }

        float sign = signedArea2 >= 0.0f ? 1.0f : -1.0f;
        for (int i = 0; i < _vertices.Length; i++)
        {
            Vector2 edge = _vertices[(i + 1) % _vertices.Length] - _vertices[i];
            Vector2 n = new Vector2(edge.Y * sign, -edge.X * sign);
            float len = n.Length();
            _normals[i] = len > 1e-6f ? n / len : Vector2.UnitY;
        }

        _localShape = new PhysicsShape { Min = min, Max = max };
    }

    /// <summary>Creates a rotated oriented bounding box (OBB) polygon centered at <paramref name="center"/>.</summary>
    public static PolygonPhysicsFixture CreateBox(Vector2 center, Vector2 size, float rotationRadians = 0.0f, string tag = "")
    {
        Vector2 half = size * 0.5f;
        float cos = MathF.Cos(rotationRadians), sin = MathF.Sin(rotationRadians);
        Vector2 rx = new(cos * half.X, sin * half.X);
        Vector2 ry = new(-sin * half.Y, cos * half.Y);
        Span<Vector2> pts =
        [
            center - rx - ry,
            center + rx - ry,
            center + rx + ry,
            center - rx + ry
        ];
        return new PolygonPhysicsFixture(pts, tag);
    }

    /// <summary>Creates a right-triangle ramp/slope starting at <paramref name="origin"/> with <paramref name="width"/> and <paramref name="height"/>.</summary>
    public static PolygonPhysicsFixture CreateSlope(Vector2 origin, float width, float height, bool risesRight = true, string tag = "")
    {
        Span<Vector2> pts = risesRight
            ? [origin, new Vector2(origin.X + width, origin.Y), new Vector2(origin.X + width, origin.Y + height)]
            : [origin, new Vector2(origin.X + width, origin.Y), new Vector2(origin.X, origin.Y + height)];
        return new PolygonPhysicsFixture(pts, tag);
    }

    public bool TestIntersection(in IPhysicsFixture other, Vector2 positionOffset, Vector2 otherPositionOffset)
    {
        return other switch
        {
            PolygonPhysicsFixture poly => IntersectsPolygonPolygon(this, positionOffset, poly, otherPositionOffset),
            RectanglePhysicsFixture rect => IntersectsPolygonRectangle(this, positionOffset, rect, otherPositionOffset),
            CirclePhysicsFixture circle => IntersectsPolygonCircle(this, positionOffset, circle, otherPositionOffset),
            CapsulePhysicsFixture capsule => CapsulePhysicsFixture.IntersectsCapsulePolygon(capsule, otherPositionOffset, this, positionOffset),
            EdgePhysicsFixture edge => EdgePhysicsFixture.IntersectsEdgePolygon(edge, otherPositionOffset, this, positionOffset),
            _ => false
        };
    }

    internal bool ContainsPoint(Vector2 worldPoint, Vector2 polyOffset)
    {
        Vector2 local = worldPoint - polyOffset;
        for (int i = 0; i < _vertices.Length; i++)
        {
            if (Vector2.Dot(local - _vertices[i], _normals[i]) > 1e-5f)
                return false;
        }
        return true;
    }

    private static void Project(ReadOnlySpan<Vector2> verts, Vector2 offset, Vector2 axis, out float min, out float max)
    {
        float d0 = Vector2.Dot(verts[0] + offset, axis);
        min = max = d0;
        for (int i = 1; i < verts.Length; i++)
        {
            float d = Vector2.Dot(verts[i] + offset, axis);
            if (d < min) min = d;
            if (d > max) max = d;
        }
    }

    public static bool IntersectsPolygonPolygon(PolygonPhysicsFixture a, Vector2 offsetA, PolygonPhysicsFixture b, Vector2 offsetB)
    {
        for (int i = 0; i < a._normals.Length; i++)
        {
            Vector2 axis = a._normals[i];
            Project(a._vertices, offsetA, axis, out float minA, out float maxA);
            Project(b._vertices, offsetB, axis, out float minB, out float maxB);
            if (maxA <= minB || maxB <= minA) return false;
        }

        for (int i = 0; i < b._normals.Length; i++)
        {
            Vector2 axis = b._normals[i];
            Project(a._vertices, offsetA, axis, out float minA, out float maxA);
            Project(b._vertices, offsetB, axis, out float minB, out float maxB);
            if (maxA <= minB || maxB <= minA) return false;
        }

        return true;
    }

    public static bool IntersectsPolygonRectangle(PolygonPhysicsFixture poly, Vector2 polyOffset, RectanglePhysicsFixture rect, Vector2 rectOffset)
    {
        // Fast AABB reject
        if (polyOffset.X + poly._localShape.Max.X <= rectOffset.X + rect.Bounds.Left ||
            polyOffset.X + poly._localShape.Min.X >= rectOffset.X + rect.Bounds.Right ||
            polyOffset.Y + poly._localShape.Max.Y <= rectOffset.Y + rect.Bounds.Top ||
            polyOffset.Y + poly._localShape.Min.Y >= rectOffset.Y + rect.Bounds.Bottom)
        {
            return false;
        }

        Span<Vector2> rectVerts =
        [
            new Vector2(rect.Bounds.Left, rect.Bounds.Top),
            new Vector2(rect.Bounds.Right, rect.Bounds.Top),
            new Vector2(rect.Bounds.Right, rect.Bounds.Bottom),
            new Vector2(rect.Bounds.Left, rect.Bounds.Bottom)
        ];

        for (int i = 0; i < poly._normals.Length; i++)
        {
            Vector2 axis = poly._normals[i];
            Project(poly._vertices, polyOffset, axis, out float minA, out float maxA);
            Project(rectVerts, rectOffset, axis, out float minB, out float maxB);
            if (maxA <= minB || maxB <= minA) return false;
        }

        return true;
    }

    public static bool IntersectsPolygonCircle(PolygonPhysicsFixture poly, Vector2 polyOffset, CirclePhysicsFixture circle, Vector2 circleOffset)
    {
        Vector2 center = circleOffset + circle.Position;
        if (poly.ContainsPoint(center, polyOffset))
            return true;

        float rSq = circle.Radius * circle.Radius;
        for (int i = 0; i < poly._vertices.Length; i++)
        {
            Vector2 a = poly._vertices[i] + polyOffset;
            Vector2 b = poly._vertices[(i + 1) % poly._vertices.Length] + polyOffset;
            if (SegmentDistanceSquared(center, a, b) <= rSq)
                return true;
        }

        return false;
    }

    internal static float SegmentDistanceSquared(Vector2 p, Vector2 a, Vector2 b)
    {
        Vector2 ab = b - a;
        float lenSq = ab.LengthSquared();
        if (lenSq <= 1e-8f) return Vector2.DistanceSquared(p, a);
        float t = Math.Clamp(Vector2.Dot(p - a, ab) / lenSq, 0.0f, 1.0f);
        Vector2 closest = a + ab * t;
        return Vector2.DistanceSquared(p, closest);
    }

    internal static bool SegmentsIntersect(Vector2 a1, Vector2 a2, Vector2 b1, Vector2 b2)
    {
        float d1 = Cross(b2 - b1, a1 - b1);
        float d2 = Cross(b2 - b1, a2 - b1);
        float d3 = Cross(a2 - a1, b1 - a1);
        float d4 = Cross(a2 - a1, b2 - a1);

        if (((d1 > 0 && d2 < 0) || (d1 < 0 && d2 > 0)) &&
            ((d3 > 0 && d4 < 0) || (d3 < 0 && d4 > 0)))
            return true;

        return false;
    }

    internal static float SegmentToSegmentDistanceSquared(Vector2 a1, Vector2 a2, Vector2 b1, Vector2 b2)
    {
        if (SegmentsIntersect(a1, a2, b1, b2))
            return 0.0f;

        float d = SegmentDistanceSquared(a1, b1, b2);
        d = MathF.Min(d, SegmentDistanceSquared(a2, b1, b2));
        d = MathF.Min(d, SegmentDistanceSquared(b1, a1, a2));
        d = MathF.Min(d, SegmentDistanceSquared(b2, a1, a2));
        return d;
    }

    private static float Cross(Vector2 a, Vector2 b) => a.X * b.Y - a.Y * b.X;
}
