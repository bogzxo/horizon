using System.Numerics;

using Horizon.Rendering;
using Horizon.UI.Skinning;

namespace Horizon.UI.Drawing;

/// <summary>
/// Keys drawn as keycaps, each part of a chord a cap of its own ("Ctrl+K Ctrl+S" is four), the one look a list of
/// commands and the table of the keys have them in. Menus write theirs as plain dim words the way VS Code's do. The
/// palette had caps, the keys table plain words and the menus plain grey, three looks of one thing.
/// </summary>
internal static class UIKeycaps
{
    // How far apart the caps are and how padded, and how much smaller their letters are than the row's
    public const float GAP = 3.0f, PAD = 6.0f, SCALE = 0.82f;

    /// <summary>Draws keys from the right of an area, giving back where the rest of the row has to stop.</summary>
    public static float PaintRight(UIDrawList list, string keys, UIRect area, float scale, Vector4 ink, bool chosen)
    {
        float right = area.Max.X;
        if (keys.Length == 0)
            return right;

        string[] caps = Caps(keys);
        float height = Height(list.Skin, area, scale);
        for (int c = caps.Length - 1; c >= 0; c--)
        {
            float width = Width(list.Skin, caps[c], scale, height);
            Paint(list, caps[c], new UIRect(new Vector2(right - width, area.Center.Y - height * 0.5f), new Vector2(right, area.Center.Y + height * 0.5f)), scale, ink, chosen);
            right -= width + GAP;
        }

        return right - PAD * 2.0f;
    }

    /// <summary>Draws keys from the left of an area, cut off where the area ends, a column of a table.</summary>
    public static void PaintLeft(UIDrawList list, string keys, UIRect area, float scale, Vector4 ink, bool chosen)
    {
        if (keys.Length == 0)
            return;

        float left = area.Min.X;
        float height = Height(list.Skin, area, scale);
        list.PushClip(area);
        foreach (string cap in Caps(keys))
        {
            float width = Width(list.Skin, cap, scale, height);
            Paint(list, cap, new UIRect(new Vector2(left, area.Center.Y - height * 0.5f), new Vector2(left + width, area.Center.Y + height * 0.5f)), scale, ink, chosen);
            left += width + GAP;
        }
        list.PopClip();
    }

    private static float Height(UISkin skin, UIRect area, float scale) => MathF.Min(area.Height - 6.0f, skin.Font.LineHeight * scale * SCALE + 6.0f);

    private static float Width(UISkin skin, string cap, float scale, float height) =>
        MathF.Max(height, skin.Font.Measure(cap, scale * SCALE, markup: false).X + PAD * 2.0f);

    private static void Paint(UIDrawList list, string cap, UIRect box, float scale, Vector4 ink, bool chosen)
    {
        UISkin skin = list.Skin;
        float alpha = MathF.Min(1.0f, ink.W);
        float radius = MathF.Min(skin.CornerRadius, 5.0f);

        // Lift the keycap fill away from both the popup background (Solstice Control == Raised) and the
        // selected-row pill (Fluid Glass), then stroke a 1pt rounded edge so every cap stays sharply defined.
        Vector4 baseFill = skin.Palette.Control with { W = 1.0f };
        Vector4 target = skin.TextColor with { W = 1.0f };
        Vector4 fill = UIPalette.Towards(baseFill, target, chosen ? 0.16f : 0.10f) with { W = (chosen ? 0.92f : 0.88f) * alpha };
        Vector4 border = skin.TextColor with { W = (chosen ? 0.30f : 0.22f) * alpha };
        Vector4 text = skin.TextColor with { W = skin.TextColor.W * alpha };
        if (UIPalette.Contrast(text, fill with { W = 1.0f }) < UIPalette.READS)
            text = skin.ControlTextColor with { W = alpha };

        list.RoundRect(box, radius, fill);
        list.RoundOutline(box, radius, 1.0f, border);
        list.Text(cap, box, Origin.Center, scale * SCALE, text, markup: false);
    }

    // The caps of some keys, a chord split at its spaces and each part at its pluses, a plus that is the key itself kept
    // ("Ctrl++" is Ctrl and +). It was split at every plus and Ctrl++ came out as Ctrl alone
    private static string[] Caps(string keys)
    {
        // Split once a keys string, a list of commands painted them anew every frame. The strings are the commands' own
        // and few, the cache is let go of if it ever gets big
        if (split.TryGetValue(keys, out string[]? known))
            return known;
        if (split.Count > MOST_SPLIT)
            split.Clear();
        return split[keys] = Split(keys);
    }

    private const int MOST_SPLIT = 1024;

    // Painted on the UI's thread only
    private static readonly Dictionary<string, string[]> split = new(StringComparer.Ordinal);

    internal static string[] Split(string keys) => Split(keys, Horizon.Input.Keyboard.PrimaryIsCommand);

    private static bool IsMacModifier(char c) => c is '⌃' or '⌥' or '⇧' or '⌘';

    private static string NormalizeCap(string cap) => cap switch
    {
        "⇞" => "PgUp",
        "⇟" => "PgDn",
        "↖" => "Home",
        "↘" => "End",
        _ when cap.Equals("PageUp", StringComparison.OrdinalIgnoreCase) => "PgUp",
        _ when cap.Equals("PageDown", StringComparison.OrdinalIgnoreCase) => "PgDn",
        _ => cap
    };

    private static void AddStrokeCaps(List<string> caps, string stroke)
    {
        int i = 0;
        while (i < stroke.Length && IsMacModifier(stroke[i]))
        {
            caps.Add(stroke[i].ToString());
            i++;
        }

        if (i < stroke.Length)
            caps.Add(NormalizeCap(stroke[i..]));
    }

    // Every modifier and key gets its own keycap, on macOS as well as Windows/Linux (e.g. "⌥Space" -> ["⌥", "Space"], "⌘K D" -> ["⌘", "K", "D"])
    internal static string[] Split(string keys, bool mac)
    {
        var caps = new List<string>();
        if (mac)
        {
            foreach (string stroke in UIShortcutText.Shown(keys, true).Split(' ', StringSplitOptions.RemoveEmptyEntries))
                AddStrokeCaps(caps, stroke);
            return [.. caps];
        }

        foreach (string chord in keys.Split(' ', StringSplitOptions.RemoveEmptyEntries))
        {
            bool plusKey = chord.Length > 1 && chord.EndsWith("++", StringComparison.Ordinal);
            string rest = plusKey ? chord[..^2] : chord;
            foreach (string part in rest.Split('+', StringSplitOptions.RemoveEmptyEntries))
                AddStrokeCaps(caps, part);
            if (plusKey || chord == "+")
                caps.Add("+");
        }

        return [.. caps];
    }
}
