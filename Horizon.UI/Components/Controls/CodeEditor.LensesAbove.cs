using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

/// <summary>
/// Something said over a line on a row of its own, Visual Studio's code lens, how many places use what the line declares.
/// Several on one line (two names declared in one go) go side by side with a bar between them.
/// </summary>
/// <param name="Line">The line it's over, counted from 0.</param>
/// <param name="Column">Where on the line the thing it's about is, which puts several on one line in order.</param>
/// <param name="Text">What it says, "3 references". Empty keeps its row with nothing written on it yet.</param>
/// <param name="Id">Whatever the program wants handed back when it's pressed.</param>
public readonly record struct UICodeLensAbove(int Line, int Column, string Text, int Id = 0);

// The lenses over the lines, each line with any getting a row of its own above it (CodeEditor.Rows makes the rows, a lens
// row being one that has no text of the line on it). The caret never lands on one, the line numbers skip it, and what's
// written on it is small and dim, starting where the line's own text does. The one under the pointer is underlined and a
// press on it goes to the program. They move along with the lines put in or taken out above them until the program says
// them again, so the code doesn't jump about while it's typed into
public partial class CodeEditor
{
    // How big a lens over a line is written against the code, and the paint parts its rows go in (counted down from here
    // by line, under every other part the editor has)
    private const float LENS_ABOVE_TEXT = 1.0f;
    private const int PART_LENS_ABOVE = -11;

    /// <summary>The lenses over the lines, in no particular order. Empty for none, and no line gets a row over it.</summary>
    public IReadOnlyList<UICodeLensAbove> LensesAbove
    {
        get => lensesAbove;
        set
        {
            lensesWanted.Clear();
            if (value is not null)
                lensesWanted.AddRange(value);
            lensesWanted.Sort(ByPlace);

            // Held only when typing brought it on, the counts a file first gets or new ones for the same text go up at once
            bool typed = lensesWantedFor >= 0 && document.Version != lensesWantedFor;
            lensesWantedFor = document.Version;
            ApplyLensesAbove(typed);
        }
    }

    private List<UICodeLensAbove> lensesAbove = [], lensesAboveNext = [];

    // What the program last said, and for which text. The caret's line keeps the row it had (or goes without the one
    // it's getting) until the caret leaves it, the line held so, -1 for none
    private readonly List<UICodeLensAbove> lensesWanted = [];
    private int lensesWantedFor = -1, lensHeldLine = -1;

    /// <summary>
    /// Helper method to take what the program said as the lenses. Said for text that was typed into, no row goes anywhere
    /// and none comes on the caret's line until the caret leaves it, the rest as said. A declaration half typed isn't one
    /// for a moment (sdflet speed), its row went and every line under it jumped up and back down again a moment later,
    /// and typing a new one had the line pushed down from under the caret.
    /// </summary>
    private void ApplyLensesAbove(bool hold)
    {
        int caret = document.Caret.Line;
        bool held = false;

        lensesAboveNext.Clear();
        foreach (UICodeLensAbove lens in lensesWanted)
        {
            // A row new on the caret's line waits
            if (hold && lens.Line == caret && FirstLensAbove(caret) < 0)
            {
                held = true;
                continue;
            }

            lensesAboveNext.Add(lens);
        }

        // A row going stays, with what it said and pressing it does nothing (what it was about is gone from the program's
        // list), everything empty is the program letting go of the lot (turned off)
        if (hold && lensesWanted.Count > 0)
        {
            foreach (UICodeLensAbove lens in lensesAbove)
            {
                if (!WantsLensOn(lens.Line))
                {
                    lensesAboveNext.Add(lens with { Id = -1 });
                    held = true;
                }
            }
        }

        lensHeldLine = held ? caret : -1;
        lensesAboveNext.Sort(ByPlace);

        // Only lenses on other lines make the rows again, new words on the same ones are only painted
        if (!SameLines(lensesAbove, lensesAboveNext))
            lensRowsChanged++;
        (lensesAbove, lensesAboveNext) = (lensesAboveNext, lensesAbove);
        lensesAboveNext.Clear();
        lensAboveBoxes.Clear();
    }

    // Whether the program said a lens over a line, by halves, what it said is in order
    private bool WantsLensOn(int line)
    {
        int low = 0, high = lensesWanted.Count - 1;
        while (low <= high)
        {
            int middle = (low + high) >> 1;
            int at = lensesWanted[middle].Line;
            if (at == line)
                return true;
            if (at < line)
                low = middle + 1;
            else
                high = middle - 1;
        }

        return false;
    }

    // Every tick, what was held for the caret's line let go of once the caret's gone off it, if the text is still what the
    // program said it of (typed into since, it says again once the typing stops)
    private void UpdateLensesHeld()
    {
        if (lensHeldLine >= 0 && document.Caret.Line != lensHeldLine && document.Version == lensesWantedFor)
            ApplyLensesAbove(hold: false);
    }

    // A count of the changes to which lines have lenses, what the rows are made again for
    private int lensRowsChanged;

    /// <summary>Called with the lens pressed and where it was painted, for a list of what it counts to come up under it.</summary>
    public Action<UICodeLensAbove, UIRect>? OnLensAbovePressed { get; set; }

    // Where each lens was painted last, by its index, for the press and the underline to go by
    private readonly List<(int Lens, UIRect Box)> lensAboveBoxes = [];

    private static int ByPlace(UICodeLensAbove a, UICodeLensAbove b) => a.Line != b.Line ? a.Line.CompareTo(b.Line) : a.Column.CompareTo(b.Column);

    // Whether two sorted lists of lenses are over the same lines
    private static bool SameLines(List<UICodeLensAbove> a, List<UICodeLensAbove> b)
    {
        if (a.Count != b.Count)
            return false;
        for (int i = 0; i < a.Count; i++)
        {
            if (a[i].Line != b[i].Line)
                return false;
        }

        return true;
    }

    /// <summary>
    /// Whether a line has a lens over it, walking a cursor along the sorted lenses as the rows are made top to bottom, so
    /// making them stays one pass however many there are.
    /// </summary>
    private bool LensAboveOn(int line, ref int cursor)
    {
        while (cursor < lensesAbove.Count && lensesAbove[cursor].Line < line)
            cursor++;
        return cursor < lensesAbove.Count && lensesAbove[cursor].Line == line;
    }

    // The first lens over a line, -1 for none, looked for by halves
    private int FirstLensAbove(int line)
    {
        int low = 0, high = lensesAbove.Count - 1, found = -1;
        while (low <= high)
        {
            int middle = (low + high) >> 1;
            int at = lensesAbove[middle].Line;
            if (at < line)
            {
                low = middle + 1;
            }
            else
            {
                if (at == line)
                    found = middle;
                high = middle - 1;
            }
        }

        return found;
    }

    /// <summary>
    /// Lines put in or taken out, the lenses after them moved along with their lines. One whose line was taken out goes,
    /// and a line pushed down by an enter before its text takes its lens down with it.
    /// </summary>
    private void MoveLensesAbove(UITextPosition at, int by)
    {
        if (lensesAbove.Count == 0 || by == 0)
            return;

        bool blankBefore = by > 0 && at.Line < document.LineCount && string.IsNullOrWhiteSpace(document.LineAt(at.Line));
        lensesAboveNext.Clear();
        for (int i = 0; i < lensesAbove.Count; i++)
        {
            UICodeLensAbove lens = lensesAbove[i];
            int line = lens.Line;
            if (by > 0 && (line > at.Line || (line == at.Line && blankBefore)))
            {
                line += by;
            }
            else if (by < 0 && line > at.Line)
            {
                line += by;
            }
            else if (by < 0 && line == at.Line)
            {
                // The end of what was taken out joins the line it starts on, its lens with it unless that one has its own
                line = at.Line + by;
                if (FirstLensAbove(line) >= 0)
                    continue;
            }
            else if (by < 0 && line > at.Line + by)
            {
                continue;
            }

            lensesAboveNext.Add(lens with { Line = line });
        }

        lensesAboveNext.Sort(ByPlace);
        (lensesAbove, lensesAboveNext) = (lensesAboveNext, lensesAbove);
        lensesAboveNext.Clear();
        lensAboveBoxes.Clear();
        lensRowsChanged++;
    }

    /// <summary>The first and last lines in sight as the code was last painted, for what's only worked out for those. Last is -1 before the first paint.</summary>
    public (int First, int Last) LinesInSight
    {
        get
        {
            if (paintedSkin is not { } skin || rows.Count == 0)
                return (0, -1);

            float lineHeight = FontOf(skin).LineHeight * paintedScale;
            UIRect area = TextArea(skin, paintedScale);
            int first = Math.Clamp((int)(scrollY / lineHeight), 0, rows.Count - 1);
            int last = Math.Min(rows.Count - 1, first + (int)(area.Height / lineHeight) + 1);
            int lines = Math.Max(1, document.LineCount);
            return (Math.Min(rows[first].Line, lines - 1), Math.Min(rows[last].Line, lines - 1));
        }
    }

    /// <summary>How much room the caret's line has over it for its lens and the gap kept over it (CodeEditor.SetBlockSpace), so a line scrolled to from below shows them too.</summary>
    private float LensRoomAbove(int line, int column, float lineHeight)
    {
        int row = RowOf(line, column);
        if (row <= 0 || row >= rows.Count || rows[row].Start != 0)
            return 0.0f;

        int up = row - 1, room = 0;
        if (rows[up].Lens && rows[up].Line == line)
        {
            room++;
            up--;
        }

        while (up >= 0 && rows[up].Block && rows[up].Line == line)
        {
            room++;
            up--;
        }

        return room * lineHeight;
    }

    /// <summary>Whether a point is on a lens row, where the tooltip and the hover say nothing.</summary>
    private bool OverLensRow(Vector2 point)
    {
        if (lensesAbove.Count == 0 || paintedSkin is not { } skin || rows.Count == 0)
            return false;

        float lineHeight = FontOf(skin).LineHeight * paintedScale;
        UIRect area = TextArea(skin, paintedScale);
        int index = (int)MathF.Floor((area.Max.Y + scrollY - point.Y) / lineHeight);
        return index >= 0 && index < rows.Count && rows[index].Lens;
    }

    /// <summary>The lens under a point and where it was painted, from the last paint.</summary>
    public bool LensAboveAt(Vector2 point, out UICodeLensAbove lens, out UIRect box)
    {
        for (int i = 0; i < lensAboveBoxes.Count; i++)
        {
            var (index, painted) = lensAboveBoxes[i];
            if (index < lensesAbove.Count && painted.Shrink(new UIEdges(-1.0f)).Contains(point))
            {
                lens = lensesAbove[index];
                box = painted;
                return true;
            }
        }

        lens = default;
        box = default;
        return false;
    }

    /// <summary>Where the lens of an index among those over a line was painted last, for a test to press. Empty when it wasn't.</summary>
    public UIRect LensAboveBounds(int line, int index)
    {
        int seen = 0;
        for (int i = 0; i < lensAboveBoxes.Count; i++)
        {
            var (at, box) = lensAboveBoxes[i];
            if (at < lensesAbove.Count && lensesAbove[at].Line == line && seen++ == index)
                return box;
        }

        return default;
    }

    /// <summary>Helper method for a press on a lens over a line, handed to the program, true when it took the press.</summary>
    private bool PressLensAbove(Vector2 point)
    {
        if (OnLensAbovePressed is not { } pressed || !LensAboveAt(point, out UICodeLensAbove lens, out UIRect box))
            return false;

        pressed(lens, box);
        return true;
    }

    /// <summary>
    /// Computes the code lens ink against the editor surface, starting from the theme's contrast-checked dim text
    /// colour and lifting towards full text or high-contrast ink whenever needed so every look stays >= 4.5:1.
    /// </summary>
    internal static Vector4 LensAboveColor(UISkin skin, Vector4? editorColor, out Vector4 editorBg)
    {
        Vector4 panelBg = Vector4.Lerp(new Vector4(0.0f, 0.0f, 0.0f, 1.0f), skin.PanelColor with { W = 1.0f }, skin.PanelColor.W);
        Vector4 fill = editorColor ?? (skin.FieldColor.W > 0.0f ? skin.FieldColor : new Vector4(0.0f, 0.0f, 0.0f, 0.35f));
        editorBg = Vector4.Lerp(panelBg, fill with { W = 1.0f }, fill.W);

        Vector4 dim = skin.DimTextColor;
        if (UIPalette.Contrast(dim, editorBg) >= UIPalette.READS)
            return dim;

        Vector4 fullText = skin.TextColor with { W = 1.0f };
        Vector4 away = UIPalette.Contrast(fullText, editorBg) >= UIPalette.READS
            ? fullText
            : UIPalette.Luminance(editorBg) > 0.18f
                ? new Vector4(0.0f, 0.0f, 0.0f, 1.0f)
                : new Vector4(1.0f, 1.0f, 1.0f, 1.0f);
        for (float share = 0.05f; share <= 1.001f && UIPalette.Contrast(dim, editorBg) < UIPalette.READS; share += 0.05f)
            dim = Vector4.Lerp(skin.DimTextColor, away, MathF.Min(share, 1.0f));
        return dim;
    }

    /// <summary>Helper method to paint the lens rows in sight, each lens small and dim from where its line's text starts.</summary>
    private void PaintLensesAbove(UIDrawList list, UISkin skin, float scale, UIRect area, float left, float lineHeight, int first, int last, UISyntaxColors colors)
    {
        lensAboveBoxes.Clear();
        if (lensesAbove.Count == 0)
            return;

        UIFont font = FontOf(skin);
        float small = scale * LENS_ABOVE_TEXT;
        float height = font.LineHeight * small;

        // Quiet like the theme's dim text (lifted to >= 4.5:1 on the editor surface), and brighter under the pointer
        Vector4 dim = LensAboveColor(skin, Color, out Vector4 editorBg);
        Vector4 hoverTarget = UIPalette.Contrast(colors.Name with { W = 1.0f }, editorBg) >= UIPalette.READS
            ? colors.Name with { W = 1.0f }
            : skin.TextColor with { W = 1.0f };
        Vector4 lit = Vector4.Lerp(dim, hoverTarget, 0.45f);
        if (UIPalette.Contrast(lit, editorBg) < UIPalette.READS)
            lit = dim;
        Vector4 bar = dim with { W = dim.W * 0.5f };
        Vector2 pointer = IsHovered && Module is { } module ? module.ToLocal(module.Compositor.Pointer.Position) : new Vector2(float.MinValue);
        float gap = font.Measure(LENS_GAP, small, markup: false).X;

        for (int index = first; index <= last && index < rows.Count; index++)
        {
            CodeRow row = rows[index];
            int at = row.Lens ? FirstLensAbove(row.Line) : -1;
            if (at < 0 || row.Line >= document.LineCount)
                continue;

            list.BeginPart(PART_LENS_ABOVE - row.Line);
            string text = document.LineAt(row.Line);
            int indent = 0;
            while (indent < text.Length && text[indent] is ' ' or '\t')
                indent++;

            // Down against the line it's over, the way Visual Studio's sits on its declaration
            float x = left + ColumnX(skin, scale, row.Line, indent);
            float top = RowTop(area, index, lineHeight) - (lineHeight - height);
            bool any = false;
            for (int i = at; i < lensesAbove.Count && lensesAbove[i].Line == row.Line; i++)
            {
                string said = lensesAbove[i].Text;
                if (said.Length == 0)
                    continue;

                if (any)
                {
                    list.Text(LENS_GAP, new Vector2(x, top), small, bar, markup: false);
                    x += gap;
                }

                float width = font.Measure(said, small, markup: false).X;
                var box = new UIRect(new Vector2(x, top - height), new Vector2(x + width, top));
                lensAboveBoxes.Add((i, box));
                bool hovered = OnLensAbovePressed is not null && box.Contains(pointer);
                list.Text(said, new Vector2(x, top), small, hovered ? lit : dim, markup: false);

                // The one under the pointer underlined, the way a link is
                if (hovered)
                {
                    float under = top - height + MathF.Max(1.0f, MathF.Round(height * 0.1f));
                    list.Rect(new UIRect(new Vector2(x, under), new Vector2(x + width, under + MathF.Max(1.0f, MathF.Round(scale)))), lit);
                }

                x += width;
                any = true;
            }
        }
    }
}
