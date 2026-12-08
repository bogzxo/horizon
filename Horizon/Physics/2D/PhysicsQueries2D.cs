using System.Numerics;

using Horizon.Physics.Fixtures;
using Horizon.Physics.Simulation;

namespace Horizon.Physics;

/// <summary>Result of a 2D physics raycast query.</summary>
public readonly record struct RaycastHit2D(
    PhysicsBodyComponent2D Body,
    IPhysicsFixture Fixture,
    Vector2 Point,
    Vector2 Normal,
    float Distance,
    float Fraction);

public sealed partial class PhysicsWorld
{
    private readonly record struct ContactPairKey(PhysicsBodyComponent2D A, PhysicsBodyComponent2D B, bool IsTrigger);

    private readonly Dictionary<ContactPairKey, Contact2D> _prevContacts = new();
    private readonly Dictionary<ContactPairKey, Contact2D> _currContacts = new();

    private void RecordContact(
        PhysicsBodyComponent2D bodyA,
        PhysicsBodyComponent2D bodyB,
        IPhysicsFixture fixtureA,
        IPhysicsFixture fixtureB,
        Vector2 point,
        Vector2 normal,
        bool isTrigger)
    {
        if (ReferenceEquals(bodyA, bodyB)) return;
        var keyAB = new ContactPairKey(bodyA, bodyB, isTrigger);
        _currContacts.TryAdd(keyAB, new Contact2D(bodyB, fixtureA, fixtureB, point, normal, isTrigger));

        var keyBA = new ContactPairKey(bodyB, bodyA, isTrigger);
        _currContacts.TryAdd(keyBA, new Contact2D(bodyA, fixtureB, fixtureA, point, -normal, isTrigger));
    }

    private void DispatchContactLifecycleEvents()
    {
        foreach (KeyValuePair<ContactPairKey, Contact2D> kvp in _currContacts)
        {
            bool existed = _prevContacts.ContainsKey(kvp.Key);
            Contact2D contact = kvp.Value;
            if (kvp.Key.IsTrigger)
            {
                if (existed) kvp.Key.A.RaiseTriggerStay(contact);
                else kvp.Key.A.RaiseTriggerEnter(contact);
            }
            else
            {
                if (existed) kvp.Key.A.RaiseCollisionStay(contact);
                else kvp.Key.A.RaiseCollisionEnter(contact);
            }
        }

        foreach (KeyValuePair<ContactPairKey, Contact2D> kvp in _prevContacts)
        {
            if (_currContacts.ContainsKey(kvp.Key)) continue;
            Contact2D contact = kvp.Value;
            if (kvp.Key.IsTrigger) kvp.Key.A.RaiseTriggerExit(contact);
            else kvp.Key.A.RaiseCollisionExit(contact);
        }

        _prevContacts.Clear();
        foreach (KeyValuePair<ContactPairKey, Contact2D> kvp in _currContacts)
            _prevContacts[kvp.Key] = kvp.Value;
        _currContacts.Clear();
    }

    /// <summary>Casts a ray from <paramref name="origin"/> along <paramref name="direction"/> up to <paramref name="maxDistance"/>, returning the closest hit.</summary>
    public bool Raycast(
        Vector2 origin,
        Vector2 direction,
        float maxDistance,
        out RaycastHit2D hit,
        uint layerMask = uint.MaxValue,
        bool includeTriggers = false,
        PhysicsBodyComponent2D? ignore = null)
    {
        hit = default;
        if (maxDistance <= 0.0f || direction.LengthSquared() <= 1e-10f)
            return false;

        Vector2 dir = Vector2.Normalize(direction);
        float bestDist = maxDistance;
        bool found = false;

        TestRaycastList(StaticBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, ref bestDist, ref hit, ref found);
        TestRaycastList(KinematicBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, ref bestDist, ref hit, ref found);
        TestRaycastList(DynamicBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, ref bestDist, ref hit, ref found);

        return found;
    }

    /// <summary>Casts a ray and returns all hits sorted nearest-to-farthest.</summary>
    public List<RaycastHit2D> RaycastAll(
        Vector2 origin,
        Vector2 direction,
        float maxDistance,
        uint layerMask = uint.MaxValue,
        bool includeTriggers = false,
        PhysicsBodyComponent2D? ignore = null)
    {
        var results = new List<RaycastHit2D>();
        if (maxDistance <= 0.0f || direction.LengthSquared() <= 1e-10f)
            return results;

        Vector2 dir = Vector2.Normalize(direction);
        CollectRaycastList(StaticBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, results);
        CollectRaycastList(KinematicBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, results);
        CollectRaycastList(DynamicBodies, origin, dir, maxDistance, layerMask, includeTriggers, ignore, results);
        results.Sort(static (a, b) => a.Distance.CompareTo(b.Distance));
        return results;
    }

    /// <summary>Returns all bodies whose fixtures contain <paramref name="point"/>.</summary>
    public List<PhysicsBodyComponent2D> OverlapPoint(Vector2 point, uint layerMask = uint.MaxValue, bool includeTriggers = false)
    {
        var probe = new CirclePhysicsFixture(0.001f, Vector2.Zero);
        return OverlapFixture(probe, point, layerMask, includeTriggers);
    }

    /// <summary>Returns all bodies overlapping a circle at <paramref name="center"/> with <paramref name="radius"/>.</summary>
    public List<PhysicsBodyComponent2D> OverlapCircle(Vector2 center, float radius, uint layerMask = uint.MaxValue, bool includeTriggers = false)
    {
        var probe = new CirclePhysicsFixture(MathF.Max(0.001f, radius), Vector2.Zero);
        return OverlapFixture(probe, center, layerMask, includeTriggers);
    }

    /// <summary>Returns all bodies overlapping an axis-aligned box centered at <paramref name="center"/> with <paramref name="size"/>.</summary>
    public List<PhysicsBodyComponent2D> OverlapBox(Vector2 center, Vector2 size, uint layerMask = uint.MaxValue, bool includeTriggers = false)
    {
        var probe = new RectanglePhysicsFixture(-size * 0.5f, size);
        return OverlapFixture(probe, center, layerMask, includeTriggers);
    }

    private List<PhysicsBodyComponent2D> OverlapFixture(IPhysicsFixture probe, Vector2 probePos, uint layerMask, bool includeTriggers)
    {
        var hits = new List<PhysicsBodyComponent2D>();
        CollectOverlaps(StaticBodies, probe, probePos, layerMask, includeTriggers, hits);
        CollectOverlaps(KinematicBodies, probe, probePos, layerMask, includeTriggers, hits);
        CollectOverlaps(DynamicBodies, probe, probePos, layerMask, includeTriggers, hits);
        return hits;
    }

    private static void CollectOverlaps(
        List<PhysicsBodyComponent2D> bodies,
        IPhysicsFixture probe,
        Vector2 probePos,
        uint layerMask,
        bool includeTriggers,
        List<PhysicsBodyComponent2D> hits)
    {
        for (int i = 0; i < bodies.Count; i++)
        {
            PhysicsBodyComponent2D body = bodies[i];
            if ((body.CollisionLayer & layerMask) == 0) continue;

            bool matched = false;
            for (int f = 0; f < body.DynamicFixtures.Count; f++)
            {
                if (probe.TestIntersection(body.DynamicFixtures[f], probePos, body.Position))
                {
                    matched = true;
                    break;
                }
            }

            if (!matched && includeTriggers)
            {
                for (int f = 0; f < body.KinematicFixtures.Count; f++)
                {
                    if (probe.TestIntersection(body.KinematicFixtures[f], probePos, body.Position))
                    {
                        matched = true;
                        break;
                    }
                }
            }

            if (matched) hits.Add(body);
        }
    }

    private static void TestRaycastList(
        List<PhysicsBodyComponent2D> bodies,
        Vector2 origin,
        Vector2 dir,
        float maxDistance,
        uint layerMask,
        bool includeTriggers,
        PhysicsBodyComponent2D? ignore,
        ref float bestDist,
        ref RaycastHit2D bestHit,
        ref bool found)
    {
        for (int i = 0; i < bodies.Count; i++)
        {
            PhysicsBodyComponent2D body = bodies[i];
            if (ReferenceEquals(body, ignore) || (body.CollisionLayer & layerMask) == 0) continue;

            for (int f = 0; f < body.DynamicFixtures.Count; f++)
            {
                IPhysicsFixture fixture = body.DynamicFixtures[f];
                if (TryRaycastFixture(fixture, body.Position, origin, dir, bestDist, out float dist, out Vector2 normal))
                {
                    bestDist = dist;
                    bestHit = new RaycastHit2D(body, fixture, origin + dir * dist, normal, dist, dist / maxDistance);
                    found = true;
                }
            }

            if (includeTriggers)
            {
                for (int f = 0; f < body.KinematicFixtures.Count; f++)
                {
                    IPhysicsFixture fixture = body.KinematicFixtures[f];
                    if (TryRaycastFixture(fixture, body.Position, origin, dir, bestDist, out float dist, out Vector2 normal))
                    {
                        bestDist = dist;
                        bestHit = new RaycastHit2D(body, fixture, origin + dir * dist, normal, dist, dist / maxDistance);
                        found = true;
                    }
                }
            }
        }
    }

    private static void CollectRaycastList(
        List<PhysicsBodyComponent2D> bodies,
        Vector2 origin,
        Vector2 dir,
        float maxDistance,
        uint layerMask,
        bool includeTriggers,
        PhysicsBodyComponent2D? ignore,
        List<RaycastHit2D> results)
    {
        for (int i = 0; i < bodies.Count; i++)
        {
            PhysicsBodyComponent2D body = bodies[i];
            if (ReferenceEquals(body, ignore) || (body.CollisionLayer & layerMask) == 0) continue;

            for (int f = 0; f < body.DynamicFixtures.Count; f++)
            {
                IPhysicsFixture fixture = body.DynamicFixtures[f];
                if (TryRaycastFixture(fixture, body.Position, origin, dir, maxDistance, out float dist, out Vector2 normal))
                    results.Add(new RaycastHit2D(body, fixture, origin + dir * dist, normal, dist, dist / maxDistance));
            }

            if (includeTriggers)
            {
                for (int f = 0; f < body.KinematicFixtures.Count; f++)
                {
                    IPhysicsFixture fixture = body.KinematicFixtures[f];
                    if (TryRaycastFixture(fixture, body.Position, origin, dir, maxDistance, out float dist, out Vector2 normal))
                        results.Add(new RaycastHit2D(body, fixture, origin + dir * dist, normal, dist, dist / maxDistance));
                }
            }
        }
    }

    private static bool TryRaycastFixture(
        IPhysicsFixture fixture,
        Vector2 bodyPos,
        Vector2 origin,
        Vector2 dir,
        float maxDist,
        out float distance,
        out Vector2 normal)
    {
        switch (fixture)
        {
            case RectanglePhysicsFixture rect:
                return RaycastAabb(
                    origin, dir, maxDist,
                    new Vector2(bodyPos.X + rect.Bounds.Left, bodyPos.Y + rect.Bounds.Top),
                    new Vector2(bodyPos.X + rect.Bounds.Right, bodyPos.Y + rect.Bounds.Bottom),
                    out distance, out normal);

            case CirclePhysicsFixture circle:
                return RaycastCircle(origin, dir, maxDist, bodyPos + circle.Position, circle.Radius, out distance, out normal);

            case PolygonPhysicsFixture poly:
                return RaycastPolygon(origin, dir, maxDist, poly, bodyPos, out distance, out normal);

            case CapsulePhysicsFixture cap:
                return RaycastCapsule(origin, dir, maxDist, cap, bodyPos, out distance, out normal);

            case EdgePhysicsFixture edge:
                return RaycastEdge(origin, dir, maxDist, edge, bodyPos, out distance, out normal);

            default:
                distance = 0.0f;
                normal = Vector2.Zero;
                return false;
        }
    }

    private static bool RaycastAabb(Vector2 origin, Vector2 dir, float maxDist, Vector2 min, Vector2 max, out float dist, out Vector2 normal)
    {
        float tmin = 0.0f, tmax = maxDist;
        normal = Vector2.Zero;

        // X slab
        if (MathF.Abs(dir.X) < 1e-8f)
        {
            if (origin.X < min.X || origin.X > max.X) { dist = 0; return false; }
        }
        else
        {
            float invD = 1.0f / dir.X;
            float t1 = (min.X - origin.X) * invD;
            float t2 = (max.X - origin.X) * invD;
            Vector2 n = new(-MathF.Sign(dir.X), 0.0f);
            if (t1 > t2) (t1, t2) = (t2, t1);
            if (t1 > tmin) { tmin = t1; normal = n; }
            tmax = MathF.Min(tmax, t2);
            if (tmin > tmax) { dist = 0; return false; }
        }

        // Y slab
        if (MathF.Abs(dir.Y) < 1e-8f)
        {
            if (origin.Y < min.Y || origin.Y > max.Y) { dist = 0; return false; }
        }
        else
        {
            float invD = 1.0f / dir.Y;
            float t1 = (min.Y - origin.Y) * invD;
            float t2 = (max.Y - origin.Y) * invD;
            Vector2 n = new(0.0f, -MathF.Sign(dir.Y));
            if (t1 > t2) (t1, t2) = (t2, t1);
            if (t1 > tmin) { tmin = t1; normal = n; }
            tmax = MathF.Min(tmax, t2);
            if (tmin > tmax) { dist = 0; return false; }
        }

        if (normal == Vector2.Zero) normal = -dir;
        dist = tmin;
        return true;
    }

    private static bool RaycastCircle(Vector2 origin, Vector2 dir, float maxDist, Vector2 center, float radius, out float dist, out Vector2 normal)
    {
        Vector2 m = origin - center;
        float b = Vector2.Dot(m, dir);
        float c = Vector2.Dot(m, m) - radius * radius;
        if (c > 0.0f && b > 0.0f) { dist = 0; normal = Vector2.Zero; return false; }

        float discr = b * b - c;
        if (discr < 0.0f) { dist = 0; normal = Vector2.Zero; return false; }

        float t = MathF.Max(0.0f, -b - MathF.Sqrt(discr));
        if (t > maxDist) { dist = 0; normal = Vector2.Zero; return false; }

        dist = t;
        Vector2 hitPt = origin + dir * t;
        Vector2 delta = hitPt - center;
        normal = delta.LengthSquared() > 1e-8f ? Vector2.Normalize(delta) : -dir;
        return true;
    }

    private static bool RaycastPolygon(Vector2 origin, Vector2 dir, float maxDist, PolygonPhysicsFixture poly, Vector2 offset, out float dist, out Vector2 normal)
    {
        float tEnter = 0.0f, tExit = maxDist;
        normal = -dir;
        ReadOnlySpan<Vector2> verts = poly.Vertices;
        ReadOnlySpan<Vector2> norms = poly.Normals;

        for (int i = 0; i < verts.Length; i++)
        {
            Vector2 n = norms[i];
            float denom = Vector2.Dot(n, dir);
            float numer = Vector2.Dot(n, (verts[i] + offset) - origin);

            if (MathF.Abs(denom) < 1e-8f)
            {
                if (numer < 0.0f) { dist = 0; return false; }
            }
            else
            {
                float t = numer / denom;
                if (denom < 0.0f)
                {
                    if (t > tEnter) { tEnter = t; normal = n; }
                }
                else
                {
                    if (t < tExit) tExit = t;
                }
                if (tEnter > tExit) { dist = 0; return false; }
            }
        }

        dist = tEnter;
        return tEnter >= 0.0f && tEnter <= maxDist;
    }

    private static bool RaycastCapsule(Vector2 origin, Vector2 dir, float maxDist, CapsulePhysicsFixture cap, Vector2 offset, out float dist, out Vector2 normal)
    {
        // Test end-cap circles and oriented cylinder slab
        bool hit = false;
        dist = maxDist;
        normal = -dir;

        Vector2 a = cap.PointA + offset;
        Vector2 b = cap.PointB + offset;

        if (RaycastCircle(origin, dir, dist, a, cap.Radius, out float dA, out Vector2 nA))
        {
            hit = true; dist = dA; normal = nA;
        }
        if (RaycastCircle(origin, dir, dist, b, cap.Radius, out float dB, out Vector2 nB))
        {
            hit = true; dist = dB; normal = nB;
        }

        Vector2 ab = b - a;
        float len = ab.Length();
        if (len > 1e-6f)
        {
            Vector2 axis = ab / len;
            Vector2 perp = new(-axis.Y, axis.X);
            Span<Vector2> box =
            [
                a + perp * cap.Radius,
                b + perp * cap.Radius,
                b - perp * cap.Radius,
                a - perp * cap.Radius
            ];
            var poly = new PolygonPhysicsFixture(box);
            if (RaycastPolygon(origin, dir, dist, poly, Vector2.Zero, out float dBox, out Vector2 nBox))
            {
                hit = true; dist = dBox; normal = nBox;
            }
        }

        return hit;
    }

    private static bool RaycastEdge(Vector2 origin, Vector2 dir, float maxDist, EdgePhysicsFixture edge, Vector2 offset, out float dist, out Vector2 normal)
    {
        bool hit = false;
        dist = maxDist;
        normal = -dir;
        int segs = edge.SegmentCount;

        for (int i = 0; i < segs; i++)
        {
            var (a, b) = edge.GetSegment(i, offset);
            Vector2 seg = b - a;
            float denom = dir.X * seg.Y - dir.Y * seg.X;
            if (MathF.Abs(denom) < 1e-8f) continue;

            Vector2 diff = a - origin;
            float t = (diff.X * seg.Y - diff.Y * seg.X) / denom;
            float u = (diff.X * dir.Y - diff.Y * dir.X) / denom;

            if (t >= 0.0f && t <= dist && u >= 0.0f && u <= 1.0f)
            {
                dist = t;
                Vector2 n = new(-seg.Y, seg.X);
                float nLen = n.Length();
                n = nLen > 1e-6f ? n / nLen : -dir;
                if (Vector2.Dot(n, dir) > 0.0f) n = -n;
                normal = n;
                hit = true;
            }
        }

        return hit;
    }
}
