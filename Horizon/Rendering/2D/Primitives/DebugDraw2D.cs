using System.Numerics;

namespace Horizon.Rendering.Primitives;

/// <summary>
/// Immediate-mode 2D debug drawing buffer supporting lines, boxes, circles, rays, arrows, crosses,
/// and polygons with optional lifetime durations (TTL). Flush into any <see cref="ShapeList"/> or
/// <see cref="PrimitiveRenderer"/> every simulation tick.
/// </summary>
public sealed class DebugDraw2D
{
    private enum EntryKind : byte
    {
        Line,
        Box,
        Circle,
        Arrow,
        Cross
    }

    private struct Entry
    {
        public EntryKind Kind;
        public Vector2 A;
        public Vector2 B;
        public float Rotation;
        public float Thickness;
        public Vector4 Color;
        public bool Filled;
        public float Remaining;
    }

    private readonly List<Entry> _entries = [];
    private readonly Lock _lock = new();

    /// <summary>Shared global debug draw buffer for convenient fire-and-forget gameplay diagnostics.</summary>
    public static DebugDraw2D Shared { get; } = new();

    public int Count
    {
        get
        {
            lock (_lock) return _entries.Count;
        }
    }

    public void Line(Vector2 from, Vector2 to, Vector4 color, float thickness = 1.5f, float duration = 0.0f) =>
        Add(new Entry { Kind = EntryKind.Line, A = from, B = to, Thickness = thickness, Color = color, Remaining = duration });

    public void Ray(Vector2 origin, Vector2 direction, float length, Vector4 color, float thickness = 1.5f, float duration = 0.0f)
    {
        Vector2 dir = direction.LengthSquared() > 1e-8f ? Vector2.Normalize(direction) : Vector2.UnitX;
        Arrow(origin, origin + dir * length, color, thickness, duration);
    }

    public void Arrow(Vector2 from, Vector2 to, Vector4 color, float thickness = 1.5f, float duration = 0.0f) =>
        Add(new Entry { Kind = EntryKind.Arrow, A = from, B = to, Thickness = thickness, Color = color, Remaining = duration });

    public void Box(Vector2 center, Vector2 size, Vector4 color, float rotationRadians = 0.0f, float thickness = 1.5f, bool filled = false, float duration = 0.0f) =>
        Add(new Entry { Kind = EntryKind.Box, A = center, B = size, Rotation = rotationRadians, Thickness = thickness, Color = color, Filled = filled, Remaining = duration });

    public void Circle(Vector2 center, float radius, Vector4 color, float thickness = 1.5f, bool filled = false, float duration = 0.0f) =>
        Add(new Entry { Kind = EntryKind.Circle, A = center, B = new Vector2(radius, 0.0f), Thickness = thickness, Color = color, Filled = filled, Remaining = duration });

    public void Cross(Vector2 center, float size, Vector4 color, float thickness = 1.5f, float duration = 0.0f) =>
        Add(new Entry { Kind = EntryKind.Cross, A = center, B = new Vector2(size, 0.0f), Thickness = thickness, Color = color, Remaining = duration });

    public void Polygon(ReadOnlySpan<Vector2> vertices, Vector4 color, bool closed = true, float thickness = 1.5f, float duration = 0.0f)
    {
        if (vertices.Length < 2) return;
        for (int i = 0; i + 1 < vertices.Length; i++)
            Line(vertices[i], vertices[i + 1], color, thickness, duration);
        if (closed && vertices.Length > 2)
            Line(vertices[^1], vertices[0], color, thickness, duration);
    }

    public void Clear()
    {
        lock (_lock) _entries.Clear();
    }

    /// <summary>Writes all active debug shapes into <paramref name="shapes"/> and ages/expires entries by <paramref name="dt"/>.</summary>
    public void Flush(ShapeList shapes, float dt = 0.0f)
    {
        ArgumentNullException.ThrowIfNull(shapes);

        lock (_lock)
        {
            for (int i = 0; i < _entries.Count; i++)
            {
                Entry e = _entries[i];
                switch (e.Kind)
                {
                    case EntryKind.Line:
                        shapes.Line(e.A, e.B, e.Thickness, e.Color);
                        break;
                    case EntryKind.Arrow:
                        shapes.Arrow(e.A, e.B, e.Thickness, e.Color);
                        break;
                    case EntryKind.Box:
                        if (e.Filled) shapes.Box(e.A, e.B, e.Rotation, e.Color);
                        else shapes.BoxOutline(e.A, e.B, e.Rotation, e.Thickness, e.Color);
                        break;
                    case EntryKind.Circle:
                        if (e.Filled) shapes.FillCircle(e.A, e.B.X, e.Color);
                        else shapes.Circle(e.A, e.B.X, e.Thickness, e.Color);
                        break;
                    case EntryKind.Cross:
                        float half = e.B.X * 0.5f;
                        shapes.Line(new Vector2(e.A.X - half, e.A.Y), new Vector2(e.A.X + half, e.A.Y), e.Thickness, e.Color);
                        shapes.Line(new Vector2(e.A.X, e.A.Y - half), new Vector2(e.A.X, e.A.Y + half), e.Thickness, e.Color);
                        break;
                }
            }

            for (int i = _entries.Count - 1; i >= 0; i--)
            {
                Entry e = _entries[i];
                e.Remaining -= dt;
                if (e.Remaining <= 0.0f)
                    _entries.RemoveAt(i);
                else
                    _entries[i] = e;
            }
        }
    }

    private void Add(in Entry entry)
    {
        lock (_lock) _entries.Add(entry);
    }
}
