using Horizon.Rendering;
using System.Numerics;

namespace Horizon.UI;

/// <summary>
/// An axis aligned rectangle in UI space. Like the rest of the engine UI space is Y-up, so
/// <see cref="Min"/> is the bottom left corner and <see cref="Max"/> the top right one.
/// </summary>
public readonly record struct UIRect(Vector2 Min, Vector2 Max)
{
    public Vector2 Size => Max - Min;
    public Vector2 Center => (Min + Max) * 0.5f;
    public float Width => Max.X - Min.X;
    public float Height => Max.Y - Min.Y;
    public bool IsEmpty => Max.X <= Min.X || Max.Y <= Min.Y;

    // The same as the record's own, written out so it's inlined. Its own went through an equality comparer a call at a
    // time, and every quad painted asks whether a clip cut it
    public bool Equals(UIRect other) => Min.Equals(other.Min) && Max.Equals(other.Max);

    // And the record's own hash, so nothing hashed by it comes out another
    public override int GetHashCode() => Min.GetHashCode() * -1521134295 + Max.GetHashCode();

    public static UIRect FromCenter(Vector2 center, Vector2 size) =>
        new(center - size * 0.5f, center + size * 0.5f);

    public bool Contains(Vector2 point) =>
        point.X >= Min.X && point.X <= Max.X && point.Y >= Min.Y && point.Y <= Max.Y;

    public UIRect Intersect(UIRect other) =>
        new(Vector2.Max(Min, other.Min), Vector2.Min(Max, other.Max));

    /// <summary>Moves every edge inwards.</summary>
    public UIRect Shrink(UIEdges edges) =>
        new(
            new Vector2(Min.X + edges.Left, Min.Y + edges.Bottom),
            new Vector2(Max.X - edges.Right, Max.Y - edges.Top));

    /// <summary>Moves every edge outwards.</summary>
    public UIRect Grow(UIEdges edges) =>
        new(
            new Vector2(Min.X - edges.Left, Min.Y - edges.Bottom),
            new Vector2(Max.X + edges.Right, Max.Y + edges.Top));

    /// <summary>The point of this rectangle an origin names, e.g. its top left corner.</summary>
    public Vector2 PointAt(Origin origin) => Center + origin.ToVector() * Size;
}
