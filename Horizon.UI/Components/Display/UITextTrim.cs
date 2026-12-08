using Horizon.UI.Drawing;

namespace Horizon.UI.Components;

/// <summary>How single-line text is truncated when it exceeds its available width.</summary>
public enum UITextTrimming
{
    /// <summary>No truncation.</summary>
    None,

    /// <summary>Truncate at the end with an ellipsis (<c>…</c>).</summary>
    End,

    /// <summary>Truncate in the middle with an ellipsis (<c>…</c>), preserving start and end (ideal for paths).</summary>
    Middle
}

/// <summary>Shared binary-search single-line text truncation helper for <see cref="Label"/> and other controls.</summary>
public static class UITextTrim
{
    private const string ELLIPSIS = "\u2026";

    /// <summary>
    /// Truncates <paramref name="text"/> to fit within <paramref name="maxWidth"/> using <paramref name="mode"/>.
    /// Returns the original <paramref name="text"/> reference unchanged when it already fits.
    /// </summary>
    public static string Fit(UIFont font, string text, float scale, float maxWidth, UITextTrimming mode, bool bold = false, bool markup = true)
    {
        if (mode == UITextTrimming.None || maxWidth <= 0.0f || text.Length == 0)
            return text;

        if (MeasureWidth(font, text, scale, bold, markup) <= maxWidth + 0.5f)
            return text;

        float ellipsisWidth = MeasureWidth(font, ELLIPSIS, scale, bold, markup: false);
        if (ellipsisWidth >= maxWidth)
            return ELLIPSIS;

        return mode == UITextTrimming.Middle
            ? FitMiddle(font, text, scale, maxWidth, bold, markup)
            : FitEnd(font, text, scale, maxWidth, bold, markup);
    }

    private static string FitEnd(UIFont font, string text, float scale, float maxWidth, bool bold, bool markup)
    {
        int low = 0, high = text.Length;
        string best = ELLIPSIS;
        while (low < high)
        {
            int mid = (low + high + 1) / 2;
            int cut = markup ? SafeMarkupCut(text, mid) : mid;
            string candidate = string.Concat(text.AsSpan(0, cut).TrimEnd(), ELLIPSIS);
            if (MeasureWidth(font, candidate, scale, bold, markup) <= maxWidth)
            {
                best = candidate;
                low = mid;
            }
            else
            {
                high = mid - 1;
            }
        }

        return best;
    }

    private static string FitMiddle(UIFont font, string text, float scale, float maxWidth, bool bold, bool markup)
    {
        int low = 0, high = text.Length - 1;
        string best = ELLIPSIS;
        while (low < high)
        {
            int mid = (low + high + 1) / 2;
            int left = (mid + 1) / 2;
            int right = mid - left;
            string candidate = string.Concat(text.AsSpan(0, left), ELLIPSIS, text.AsSpan(text.Length - right));
            if (MeasureWidth(font, candidate, scale, bold, markup) <= maxWidth)
            {
                best = candidate;
                low = mid;
            }
            else
            {
                high = mid - 1;
            }
        }

        return best;
    }

    private static int SafeMarkupCut(string text, int cut)
    {
        int open = text.LastIndexOf("$(", Math.Max(0, cut - 1), StringComparison.Ordinal);
        if (open >= 0)
        {
            int close = text.IndexOf(')', open + 2);
            if (close < 0 || close >= cut)
                return open;
        }
        return cut;
    }

    private static float MeasureWidth(UIFont font, string text, float scale, bool bold, bool markup) =>
        bold
            ? font.MeasureLine(text, scale, UITextStyle.Bold, default)
            : font.Measure(text, scale, markup).X;
}
