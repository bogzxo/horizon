using System.Numerics;

using Horizon.HIDL.Runtime;
using Horizon.Rendering.Spriting;
using Horizon.UI.Scripting;

namespace Horizon.UI.Skinning;

/// <summary>The available paint states of a skinned surface. The component decides which state applies.</summary>
public enum UISurfaceState
{
    Normal,
    Hover,
    Pressed,
    Default,
    Disabled,
    Selected,
    SelectedUnfocused,
    Inactive
}

internal readonly record struct UISurfacePaint(string Ramp, Vector4 Fallback, Vector4 Border, Vector4 Inner, float Radius);

/// <summary>A theme's optional vertical fills. Each configured state has one fixed column in the skin's atlas.</summary>
internal sealed class UISurfaceStyles
{
    // The UI shaders read the column at its texel centres. A split has 64 samples on each side of its midpoint.
    internal const int Rows = 128;
    private const int MaxRoles = 128;
    private const int States = (int)UISurfaceState.Inactive + 1;
    private readonly Dictionary<string, UISurfacePaint?[]> roles = new(StringComparer.Ordinal);

    public bool TryGet(string role, UISurfaceState state, out UISurfacePaint style)
    {
        if ((uint)state < States && roles.TryGetValue(role, out var paints)
            && (paints[(int)state] ?? paints[(int)UISurfaceState.Normal]) is { } paint)
        {
            style = paint;
            return true;
        }

        style = default;
        return false;
    }

    public static UISurfaceStyles Read(IRuntimeValue value, TextureAtlas atlas)
    {
        if (value is not ObjectValue root || root.Properties.Count > MaxRoles)
            throw new Exception($"surface_styles has to be an object with up to {MaxRoles} roles.");

        var styles = new UISurfaceStyles();
        foreach (var (role, entries) in root.Properties)
        {
            if (entries is not ObjectValue states)
                throw new Exception($"surface_styles.{role} has to be an object of states.");

            var paints = new UISurfacePaint?[States];
            foreach (var (key, entry) in states.Properties)
            {
                string where = $"surface_styles.{role}.{key}";
                var state = UIScript.ToEnum<UISurfaceState>(new StringValue(key), where);
                if (entry is not ObjectValue properties || paints[(int)state].HasValue)
                    throw new Exception($"{where} has to give one object for this state.");

                UISurfacePaint paint = ReadPaint(where, properties, atlas);
                paints[(int)state] = paint;
            }

            styles.roles.Add(role, paints);
        }

        return styles;
    }

    private static UISurfacePaint ReadPaint(string where, ObjectValue properties, TextureAtlas atlas)
    {
        Vector4 top = Color("top") ?? throw new Exception($"{where} needs a top colour.");
        Vector4 bottom = Color("bottom") ?? top;
        Vector4? upper = Color("upper"), lower = Color("lower");
        if (upper.HasValue != lower.HasValue)
            throw new Exception($"{where} needs both upper and lower colours for a split ramp.");

        float radius = properties.Properties.TryGetValue("radius", out var value)
            ? MathF.Max(0.0f, UIScript.ToNumber(value, $"{where}.radius")) : 0.0f;
        Vector4 border = Color("border") ?? Vector4.Zero;
        Vector4 inner = Color("inner") ?? Vector4.Zero;
        var rgba = new byte[Rows * 4];
        for (int row = 0; row < Rows; row++)
        {
            uint packed = SpriteItem.PackColor(Sample(top, bottom, upper, lower, row));
            int at = row * 4;
            rgba[at] = (byte)packed;
            rgba[at + 1] = (byte)(packed >> 8);
            rgba[at + 2] = (byte)(packed >> 16);
            rgba[at + 3] = (byte)(packed >> 24);
        }

        atlas.Request(where, new SpritePixels(rgba, 1, Rows), most: 0);
        return new(where, Vector4.Lerp(top, bottom, 0.5f), border, inner, radius);

        Vector4? Color(string key) => properties.Properties.TryGetValue(key, out var color)
            ? Vector4.Clamp(UIScript.ToColor(color, $"{where}.{key}"), Vector4.Zero, Vector4.One) : null;
    }

    internal static Vector4 Sample(Vector4 top, Vector4 bottom, Vector4? upper, Vector4? lower, int row)
    {
        const int Half = Rows / 2;
        if (upper is { } above && lower is { } below)
            return row < Half ? Vector4.Lerp(top, above, row / (Half - 1.0f))
                : Vector4.Lerp(below, bottom, (row - Half) / (Half - 1.0f));

        return Vector4.Lerp(top, bottom, row / (Rows - 1.0f));
    }
}
