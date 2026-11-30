using System.Numerics;

using Horizon.UI.Drawing;
using Horizon.UI.Scripting;
using Horizon.UI.Skinning;

namespace Horizon.UI.Components;

// The rows the code is drawn in. A line was a row once, then a long line could be wrapped over several (WordWrap) and an
// object folded away into the one line that opens it, so everything that drew or hit a line goes by rows now. A row is a
// piece of a line, from a column to a column, with how far in it starts (a wrapped line's rows after the first start as
// far in as the line does). Folding goes by brackets, a line that opens one closed further down can fold, and the lines
// the top of the view is inside of (moves: { then uppercut: { then phases: {) are held at the top, VS Code's sticky scroll.
public partial class CodeEditor
{
    // How many lines are held at the top at the most
    private const int MAX_STICKY = 4;

    /// <summary>
    /// A row the code is drawn in, a piece of a line from one column to another, so far in from the left. A lens row has
    /// none of the line on it, it's the room over the line its lenses are written in (CodeEditor.LensesAbove). A predicted
    /// row has none of it either, it's a line of a prediction under the line, counted from 1 (CodeEditor.Prediction).
    /// </summary>
    private readonly record struct CodeRow(int Line, int Start, int End, float Indent, bool Lens = false, int Predicted = 0, bool Block = false)
    {
        /// <summary>Whether none of the line's text is on it, a lens row, a predicted one or a row of a gap kept open (CodeEditor.SetBlockSpace).</summary>
        public bool Virtual => Lens || Predicted > 0 || Block;
    }

    private readonly List<CodeRow> rows = [];

    // The first row of every line, and for a line folded away the row of the line it's folded into
    private int[] lineRow = [0];

    // What the rows were made for, made again when any of it changes. The shapes the code wraps round (and the scroll
    // they were last flowed at to the pixel, they stay put on screen as the code goes by) count only while there are any
    private (int Version, int Folds, bool Wrap, float Width, float Scale, int Shapes, int Scrolled, int Inlays, int Lenses, int? Predicted, int Blocks) rowsFor = (-1, -1, false, -1.0f, -1.0f, 0, 0, -1, -1, null, -1);
    private int rowsLastDocVersion = -1;
    internal int RowsRebuildCount { get; private set; }

    // The fewest columns a row is cut down to by a shape, with less room than that beside one it runs over it instead
    private const int MIN_SHAPED_COLUMNS = 8;

    // The shapes the rows are being made round, where they are on screen, and where the rows are as they're made
    private readonly List<UIWrapArea> shapesNow = [];
    private float shapedTop, shapedLeft, shapedLineHeight;

    // Where every bracket that opens on a line and closes on a later one closes, by the line it opens on, as the last
    // colouring found them. The lines that are folded, by the line they open on, and a count of the changes to them
    private Dictionary<int, int> foldable = [];
    private List<(int Start, int End, int MaxEnd)> foldableSorted = [];
    private readonly HashSet<int> folded = [];
    private readonly List<(int Start, int End)> foldableScratch = [];
    private readonly List<int> foldedScratch = [];
    private readonly List<(int Start, int End)> foldedIntervals = [];
    private int foldedIntervalsVersion = -1;
    private int foldsChanged;

    // What the lines and the caret were last tick, to move the folds along with lines put in or taken out above them
    private int linesWere = 1, caretLineWas;

    // The lines held at the top, and what they were worked out for
    private readonly List<int> sticky = [];
    private (int Line, int Version, int Coloured, int Folds) stickyFor = (-1, -1, -1, -1);

    /// <summary>Whether long lines are wrapped at the edge (Alt+Z in Hex), off they run off it and the view scrolls along.</summary>
    public bool WordWrap
    {
        get => wordWrap;
        set
        {
            wordWrap = value;
            if (value)
                scrollX = 0.0f;
        }
    }

    private bool wordWrap;

    /// <summary>Whether the lines the top of the view is inside of are held at the top as it scrolls.</summary>
    public bool StickyScroll { get; set; } = true;

    /// <summary>How many rows the code takes as it's drawn, more than its lines when they wrap, fewer when some are folded.</summary>
    public int RowCount => rows.Count;

    /// <summary>How many of the rows are the room over a line for its lenses (CodeEditor.LensesAbove) rather than any of the code.</summary>
    public int LensRowCount => lensRows;

    private int lensRows;

    /// <summary>The lines that are folded, by the line each opens on.</summary>
    public IReadOnlyCollection<int> FoldedLines => folded;

    /// <summary>Whether a line opens a bracket that closes further down, and so can be folded.</summary>
    public bool CanFold(int line) => line >= 0 && line < document.LineCount && foldable.ContainsKey(line);

    /// <summary>A line folded or opened again, a line that can't be folded is left alone.</summary>
    public void ToggleFold(int line)
    {
        if (folded.Remove(line) || (CanFold(line) && folded.Add(line)))
            foldsChanged++;
    }

    /// <summary>Control, shift and [, the innermost thing the caret is inside of that can fold is folded.</summary>
    public void FoldAtCaret()
    {
        int line = document.Caret.Line, best = -1;
        foreach (var (start, end) in foldable)
        {
            if (start <= line && line <= end && start > best && !folded.Contains(start))
                best = start;
        }

        if (best >= 0)
        {
            folded.Add(best);
            foldsChanged++;
            document.MoveTo(new UITextPosition(best, document.LineAt(best).Length));
        }
    }

    /// <summary>Control, shift and ], what's folded on the caret's line or round it opened again.</summary>
    public void UnfoldAtCaret()
    {
        int line = document.Caret.Line;
        foldedScratch.Clear();
        foreach (int start in folded)
        {
            if (start == line || (foldable.TryGetValue(start, out int end) && start < line && line <= end))
                foldedScratch.Add(start);
        }

        if (foldedScratch.Count > 0)
        {
            for (int i = 0; i < foldedScratch.Count; i++)
                folded.Remove(foldedScratch[i]);
            foldsChanged++;
        }
    }

    /// <summary>
    /// Every bracket that opens on a line and closes further down folded, as deep as a level and deeper, 1 folding everything
    /// there is and 2 leaving the outermost open (the keys of a file's top object, its moves, folded each).
    /// </summary>
    public void FoldAll(int level = 1)
    {
        var ends = new Stack<int>();
        foreach (int start in foldable.Keys.Order())
        {
            while (ends.Count > 0 && ends.Peek() < start) ends.Pop();
            int depth = nativeFoldingRanges is null ? DepthAt(start) : ends.Count;
            if (depth >= level - 1)
                folded.Add(start);
            ends.Push(foldable[start]);
        }

        foldsChanged++;
    }

    /// <summary>Everything folded opened again.</summary>
    public void UnfoldAll()
    {
        folded.Clear();
        foldsChanged++;
    }

    // How deep in brackets a line starts, as the last colouring found it
    private int DepthAt(int line) => line >= 0 && line < lineStarts.Length ? lineStarts[line].Depth : 0;

    /// <summary>
    /// Pure helper that scans bracket pairs and merges optional native folding ranges into a dictionary; safe to run on
    /// a background thread inside <see cref="StartColouring"/>.
    /// </summary>
    private static void ScanFoldableInto(Dictionary<int, int> target, string[] lines, List<SyntaxSpan>[] lineSpans, IReadOnlyList<UICodeFoldingRange>? nativeRanges, bool completeNative)
    {
        target.Clear();
        if (nativeRanges is null || !completeNative)
        {
            var open = new Stack<int>();
            int limit = Math.Min(lines.Length, lineSpans.Length);
            for (int line = 0; line < limit; line++)
            {
                string text = lines[line];
                List<SyntaxSpan> row = lineSpans[line];
                for (int i = 0; i < row.Count; i++)
                {
                    SyntaxSpan span = row[i];
                    if (span.Kind is not (SyntaxKind.Bracket1 or SyntaxKind.Bracket2 or SyntaxKind.Bracket3) || span.Start >= text.Length)
                        continue;

                    char character = text[span.Start];
                    if (character is '{' or '[' or '(')
                    {
                        open.Push(line);
                    }
                    else if (open.Count > 0)
                    {
                        int from = open.Pop();
                        if (from < line && (!target.TryGetValue(from, out int was) || was < line))
                            target[from] = line;
                    }
                }
            }
        }

        if (nativeRanges is { Count: > 0 } native)
        {
            var ordered = new UICodeFoldingRange[native.Count];
            for (int i = 0; i < native.Count; i++)
                ordered[i] = native[i];
            Array.Sort(ordered, static (a, b) => a.End.CompareTo(b.End));
            for (int i = 0; i < ordered.Length; i++)
                target[ordered[i].Start] = ordered[i].End;
        }
    }

    private static List<(int Start, int End, int MaxEnd)> BuildFoldableSorted(Dictionary<int, int> source)
    {
        var sorted = new List<(int Start, int End, int MaxEnd)>(source.Count);
        FillFoldableSorted(source, sorted);
        return sorted;
    }

    private static void FillFoldableSorted(Dictionary<int, int> source, List<(int Start, int End, int MaxEnd)> target)
    {
        target.Clear();
        if (source.Count == 0)
            return;

        if (target.Capacity < source.Count)
            target.Capacity = source.Count;
        foreach (var (start, end) in source)
            target.Add((start, end, end));
        target.Sort(static (a, b) => a.Start.CompareTo(b.Start));
        int maxEnd = int.MinValue;
        for (int i = 0; i < target.Count; i++)
        {
            var entry = target[i];
            if (entry.End > maxEnd)
                maxEnd = entry.End;
            target[i] = (entry.Start, entry.End, maxEnd);
        }
    }

    /// <summary>
    /// Where the brackets open and close worked out again out of the colouring that was just taken in, and the folds that
    /// don't open anything any more let go of.
    /// </summary>
    private void FindFoldable()
    {
        foldsWere.Clear();
        foreach (int start in folded)
        {
            if (foldable.TryGetValue(start, out int end))
                foldsWere[start] = end;
        }

        ScanFoldableInto(foldable, colouredLines, spans, nativeFoldingRanges, completeNativeFolding);
        foldableNativeRanges = nativeFoldingRanges;
        foldableCompleteNative = completeNativeFolding;
        ReconcileFoldedAndSort(alreadySorted: false);
    }

    /// <summary>
    /// O(1) swap of precomputed background foldable scopes into the editor on the UI thread, reconciling active folds
    /// without re-scanning or re-sorting the document unless a broken active fold had to be preserved.
    /// </summary>
    private void ApplyPrecomputedFoldable(Dictionary<int, int> precomputedFoldable, List<(int Start, int End, int MaxEnd)> precomputedSorted)
    {
        if (folded.Count == 0)
        {
            foldable = precomputedFoldable;
            foldableSorted = precomputedSorted;
            foldedIntervalsVersion = -1;
            linesWere = document.LineCount;
            caretLineWas = document.Caret.Line;
            return;
        }

        foldsWere.Clear();
        foreach (int start in folded)
        {
            if (foldable.TryGetValue(start, out int end))
                foldsWere[start] = end;
        }

        foldable = precomputedFoldable;
        foldableSorted = precomputedSorted;
        ReconcileFoldedAndSort(alreadySorted: true);
    }

    private void ReconcileFoldedAndSort(bool alreadySorted)
    {
        // A fold that doesn't open anything now keeps where it ended, the brackets are only out for a moment while
        // something's half typed (a quote, a brace), and let go of it opened the fold and every line under it jumped
        // down. It opens the way any fold does, the caret going in
        bool addedKept = false;
        foreach (var (start, end) in foldsWere)
        {
            if (nativeFoldingRanges is null && !foldable.ContainsKey(start) && end > start && end < document.LineCount)
            {
                foldable[start] = end;
                addedKept = true;
            }
        }

        foldedScratch.Clear();
        foreach (int start in folded)
        {
            if (!foldable.ContainsKey(start))
                foldedScratch.Add(start);
        }
        if (foldedScratch.Count > 0)
        {
            for (int i = 0; i < foldedScratch.Count; i++)
                folded.Remove(foldedScratch[i]);
            foldsChanged++;
        }

        if (!alreadySorted || addedKept)
            RebuildFoldableSorted();
        foldedIntervalsVersion = -1;
        linesWere = document.LineCount;
        caretLineWas = document.Caret.Line;
    }

    // Helper method to build a sorted prefix-max index of foldable scopes so StickyLines queries run in O(log N + depth).
    private void RebuildFoldableSorted() => FillFoldableSorted(foldable, foldableSorted);

    // Helper method to build a sorted non-overlapping list of outermost active folds for O(log F) IsHidden queries.
    private void EnsureFoldedIntervals()
    {
        if (foldedIntervalsVersion == foldsChanged)
            return;

        foldedIntervalsVersion = foldsChanged;
        foldedIntervals.Clear();
        if (folded.Count == 0)
            return;

        foldableScratch.Clear();
        foreach (int start in folded)
        {
            if (foldable.TryGetValue(start, out int end) && end > start)
                foldableScratch.Add((start, end));
        }

        if (foldableScratch.Count == 0)
            return;

        foldableScratch.Sort(static (a, b) => a.Start != b.Start ? a.Start.CompareTo(b.Start) : b.End.CompareTo(a.End));
        int maxEnd = -1;
        for (int i = 0; i < foldableScratch.Count; i++)
        {
            var interval = foldableScratch[i];
            if (interval.End <= maxEnd)
                continue;
            foldedIntervals.Add(interval);
            maxEnd = interval.End;
        }
    }

    // The folds there were before the brackets were found again, by the line each opens on, and where each ended
    private readonly Dictionary<int, int> foldsWere = [];

    // Every tick, the folds moved along with lines put in or taken out above them, and opened when the caret goes inside
    private void UpdateFolds()
    {
        int lines = document.LineCount, caret = document.Caret.Line;
        if (lines != linesWere && (foldable.Count > 0 || folded.Count > 0))
        {
            int by = lines - linesWere, pivot = Math.Min(caret, caretLineWas);
            int removed = by < 0 ? -by : 0;
            bool changed = false;

            if (foldable.Count > 0)
            {
                foldableScratch.Clear();
                foreach (var (start, end) in foldable)
                {
                    if (by < 0 && start > pivot && start <= pivot + removed)
                        continue;

                    int newStart = start > pivot ? start + by : start;
                    int newEnd;
                    if (by > 0)
                        newEnd = end >= pivot ? end + by : end;
                    else
                        newEnd = end > pivot + removed ? end + by : end > pivot ? pivot : end;

                    newEnd = Math.Min(newEnd, lines - 1);
                    if (newStart >= 0 && newStart < lines && newEnd > newStart)
                        foldableScratch.Add((newStart, newEnd));
                }

                foldable.Clear();
                for (int i = 0; i < foldableScratch.Count; i++)
                {
                    var (start, end) = foldableScratch[i];
                    if (!foldable.TryGetValue(start, out int existing) || end > existing)
                        foldable[start] = end;
                }

                RebuildFoldableSorted();
                changed = true;
            }

            if (folded.Count > 0)
            {
                foldedScratch.Clear();
                foreach (int start in folded)
                {
                    if (by < 0 && start > pivot && start <= pivot + removed)
                        continue;
                    int newStart = start > pivot ? start + by : start;
                    if (newStart >= 0 && newStart < lines && foldable.ContainsKey(newStart))
                        foldedScratch.Add(newStart);
                }

                folded.Clear();
                for (int i = 0; i < foldedScratch.Count; i++)
                    folded.Add(foldedScratch[i]);
                changed = true;
            }

            if (changed)
                foldsChanged++;
        }

        linesWere = lines;
        caretLineWas = caret;

        // A caret that went inside something folded opens every enclosing fold, a caret is never hidden
        while (folded.Count > 0 && IsHidden(caret, out int into))
        {
            folded.Remove(into);
            foldsChanged++;
        }
    }

    // Whether a line is folded away, and into which line, the outermost fold round it
    private bool IsHidden(int line, out int into)
    {
        if (folded.Count == 0)
        {
            into = -1;
            return false;
        }

        EnsureFoldedIntervals();
        int low = 0, high = foldedIntervals.Count;
        while (low < high)
        {
            int mid = (low + high) >>> 1;
            if (foldedIntervals[mid].Start < line)
                low = mid + 1;
            else
                high = mid;
        }

        int candidate = low - 1;
        if (candidate >= 0 && line <= foldedIntervals[candidate].End)
        {
            into = foldedIntervals[candidate].Start;
            return true;
        }

        into = -1;
        return false;
    }

    /// <summary>The rows made again if anything they hang on changed (the text, the folds, the wrapping and the width it wraps at).</summary>
    private void EnsureRows(UISkin skin, float scale)
    {
        UIRect area = TextArea(skin, scale);
        float width = wordWrap ? MathF.Round(area.Width) : 0.0f;
        float lineHeight = FontOf(skin).LineHeight * scale;

        // Where the shapes are this time, and what of it the rows hang on
        shapesNow.Clear();
        if (wordWrap)
        {
            if (BackdropShape is { } picked && Backdrop is { IsValid: true } picture && BackdropOpacity > 0.0f)
                shapesNow.Add(new UIWrapArea(picked, BackdropBounds(area, picture), BackdropMargin));
            foreach (UIWrapArea placed in WrapAreas)
                shapesNow.Add(placed with { Bounds = new UIRect(placed.Bounds.Min + area.Min, placed.Bounds.Max + area.Min) });
        }

        int shapes = 0, scrolled = 0;
        if (shapesNow.Count > 0)
        {
            var hash = new HashCode();
            foreach (UIWrapArea placed in shapesNow)
            {
                hash.Add(placed.Shape);
                hash.Add(placed.Bounds);
                hash.Add(placed.Margin);
            }

            shapes = hash.ToHashCode() | 1;
            scrolled = (int)MathF.Round(scrollY);
        }

        int? visiblePredictionRows = VisiblePredictionRowsVersion;
        bool blocked = blockSpaces.Count > 0;
        bool contentDependent = wordWrap || visiblePredictionRows.HasValue || blocked;
        int versionKey = contentDependent ? document.Version : -(document.LineCount + 2);
        var wanted = (versionKey, foldsChanged, wordWrap, width, scale, shapes, scrolled, wordWrap ? inlaysVersion : 0, lensRowsChanged, visiblePredictionRows, blocksChanged);
        if (rowsFor == wanted && rows.Count > 0)
        {
            rowsLastDocVersion = document.Version;
            return;
        }

        // The top of row 0 as the rows are flowed, the scroll to the pixel (to the row it was a staircase, every line
        // flowed for where it was up to a line ago), and the left of the code
        shapedTop = area.Max.Y + scrolled;
        shapedLeft = area.Min.X + TEXT_PAD;
        shapedLineHeight = lineHeight;

        // Rows of lenses or of a prediction coming or going above what's in sight would push it about, so the line at the
        // top of the view keeps its place. Gone to a reference, the counts came a moment after and the line went to was
        // pushed off the bottom
        (int Line, int Row)? anchor = null;
        bool blocksMoved = rowsFor.Blocks != blocksChanged;
        if ((rowsFor.Lenses != lensRowsChanged || rowsFor.Predicted != visiblePredictionRows || blocksMoved) && rowsLastDocVersion == document.Version && rows.Count > 0 && scrollY > 0.0f && lineHeight > 0.0f)
        {
            int top = Math.Clamp((int)(scrollY / lineHeight), 0, rows.Count - 1);
            while (top < rows.Count - 1 && rows[top].Virtual)
                top++;
            int line = rows[top].Line;

            // The caret's line when it's in sight, the one somebody went to and is looking at, so the rows of the lines
            // between the top and it don't push it down either
            int caret = document.Caret.Line;
            // (a gap opening hangs from the caret's line, so it's the top of the view that stays, the code under the gap moves)
            if (!blocksMoved && caret < lineRow.Length && lineRow[caret] >= top && lineRow[caret] < top + (int)(area.Height / lineHeight))
                line = caret;

            if (line < lineRow.Length)
                anchor = (line, lineRow[line]);
        }

        rowsFor = wanted;
        rowsLastDocVersion = document.Version;
        RowsRebuildCount++;
        rows.Clear();
        int count = document.LineCount;
        if (lineRow.Length < count)
            lineRow = new int[count];

        float digit = FontOf(skin).Measure("0", scale, markup: false).X;
        int columns = wordWrap ? Math.Max(8, (int)((width - TEXT_PAD * 2.0f) / MathF.Max(1.0f, digit))) : int.MaxValue;

        // A font whose letters aren't all as wide as a digit (a box for prose in the UI's font) is wrapped by how wide its
        // letters really are. Counted in digits, a line of narrow letters wrapped a third of the way short of the edge
        UIFont font = FontOf(skin);
        if (!ReferenceEquals(font, wrapFont) || scale != wrapScale)
        {
            wrapFont = font;
            wrapScale = scale;
            wrapWidths.Clear();
            wrapProportional = MathF.Abs(font.Measure("i", scale, markup: false).X - digit) > 0.01f
                || MathF.Abs(font.Measure("W", scale, markup: false).X - digit) > 0.01f;
            wrapTab = TabWidth(skin, scale);
        }

        int lens = 0, predicted = 0;
        lensRows = 0;
        BlockRowCount = 0;
        blockRows.Clear();

        // Lines of a prediction put in over the first line
        if (visiblePredictionRows.HasValue)
            AddPredictedRowsBefore(ref predicted);
        for (int line = 0; line < count; line++)
        {
            // The room of a gap kept over the line, above its lens row
            if (blocked)
                AddBlockRows(line, line, above: true, lineHeight);

            // A line with lenses has a row over it for them, the line itself starts on the row after
            if (lensesAbove.Count > 0 && LensAboveOn(line, ref lens))
            {
                rows.Add(new CodeRow(line, 0, 0, 0.0f, Lens: true));
                lensRows++;
            }

            lineRow[line] = rows.Count;
            if (!wordWrap)
                rows.Add(new CodeRow(line, 0, int.MaxValue, 0.0f));
            else
                AddRows(line, document.LineAt(line), columns, digit);

            // A folded line's own rows, then every line it folds is drawn as it. One that isn't has the rows of a
            // prediction's lines under it after its own
            if (folded.Contains(line) && foldable.TryGetValue(line, out int end))
            {
                int into = rows.Count - 1;
                for (int hidden = line + 1; hidden <= end && hidden < count; hidden++)
                    lineRow[hidden] = into;
                int shown = line;
                line = Math.Min(end, count - 1);
                if (blocked)
                    AddBlockRows(shown, line, above: false, lineHeight);
            }
            else
            {
                if (visiblePredictionRows.HasValue)
                    AddPredictedRows(line, ref predicted);
                if (blocked)
                    AddBlockRows(line, line, above: false, lineHeight);
            }
        }

        if (anchor is { } kept && kept.Line < count)
        {
            float moved = (lineRow[kept.Line] - kept.Row) * lineHeight;
            if (moved != 0.0f)
            {
                scrollY = MathF.Max(0.0f, scrollY + moved);
                if (scrollGoal is { } goal)
                    scrollGoal = MathF.Max(0.0f, goal + moved);
            }
        }
    }

    // The font and size the wrap's letter widths are for, whether that font's letters differ in width, and their widths
    private UIFont? wrapFont;
    private float wrapScale, wrapTab;
    private bool wrapProportional;
    private readonly Dictionary<char, float> wrapWidths = [];

    // How wide a letter is drawn in the wrap's font, measured once a letter
    private float LetterWidth(char letter)
    {
        if (letter == '\t')
            return wrapTab;
        if (!wrapWidths.TryGetValue(letter, out float width))
            wrapWidths[letter] = width = wrapFont!.Measure(new ReadOnlySpan<char>(in letter), wrapScale, markup: false).X;
        return width;
    }

    // A line's rows, one when it isn't wrapped or fits, cut at the last space before the edge when it is and doesn't
    private void AddRows(int line, string text, int columns, float digit)
    {
        if (wordWrap && wrapProportional)
        {
            AddMeasuredRows(line, text, columns, digit);
            return;
        }

        float at = 0.0f;
        if (!wordWrap || Columns(text, 0, text.Length) + InlayColumnsOf(line) <= RoomOn(rows.Count, 0.0f, columns, digit, out at))
        {
            rows.Add(new CodeRow(line, 0, text.Length, at));
            return;
        }

        // Rows after the first start as far in as the line does, up to half the width
        int indent = 0;
        while (indent < text.Length && text[indent] is ' ' or '\t') indent++;
        int indentColumns = Math.Min(Columns(text, 0, indent), columns / 2);

        int start = 0;
        bool firstRow = true;
        while (start < text.Length)
        {
            int room = RoomOn(rows.Count, firstRow ? 0.0f : indentColumns * digit, firstRow ? columns : columns - indentColumns, digit, out float rowIndent);
            int end = start, used = 0;
            // A hint just before a character takes its room along with it
            while (end < text.Length)
            {
                int next = TextGraphemes.Next(text, end);
                int width = Columns(text, end, next) + InlayColumnsAt(line, end);
                if (used + width > room)
                    break;
                used += width;
                end = next;
            }

            end = WrapEnd(text, start, end);
            rows.Add(new CodeRow(line, start, end, rowIndent));
            start = end;
            firstRow = false;
        }
    }

    // The same as AddRows for a font whose letters differ in width, a row taking letters while their widths fit the room
    // rather than while their count does. The room is still said in digits (the shapes work in them), as wide as it was
    private void AddMeasuredRows(int line, string text, int columns, float digit)
    {
        float whole = InlayColumnsOf(line) * digit;
        for (int scan = 0; scan < text.Length;)
        {
            int end = TextGraphemes.Next(text, scan);
            whole += WrapWidth(text.AsSpan(scan, end - scan));
            scan = end;
        }
        if (whole <= RoomOn(rows.Count, 0.0f, columns, digit, out float at) * digit)
        {
            rows.Add(new CodeRow(line, 0, text.Length, at));
            return;
        }

        // Rows after the first start as far in as the line does, up to half the width
        int indent = 0;
        while (indent < text.Length && text[indent] is ' ' or '\t') indent++;
        int indentColumns = Math.Min(Columns(text, 0, indent), columns / 2);

        int start = 0;
        bool firstRow = true;
        while (start < text.Length)
        {
            int room = RoomOn(rows.Count, firstRow ? 0.0f : indentColumns * digit, firstRow ? columns : columns - indentColumns, digit, out float rowIndent);
            float fits = room * digit, used = 0.0f;
            int end = start;
            while (end < text.Length)
            {
                int next = TextGraphemes.Next(text, end);
                float width = WrapWidth(text.AsSpan(end, next - end)) + InlayColumnsAt(line, end) * digit;
                if (used + width > fits)
                    break;
                used += width;
                end = next;
            }

            end = WrapEnd(text, start, end);
            rows.Add(new CodeRow(line, start, end, rowIndent));
            start = end;
            firstRow = false;
        }
    }

    private static int WrapEnd(string text, int start, int end)
    {
        if (end == start)
            return TextGraphemes.Next(text, start);
        if (end < text.Length)
        {
            int space = text.LastIndexOf(' ', end - 1, end - start);
            if (space > start)
                return TextGraphemes.Snap(text, space + 1, forward: true);
        }
        return end;
    }

    private float WrapWidth(ReadOnlySpan<char> element) =>
        element.Length == 1 && element[0] < '\u2300' ? LetterWidth(element[0]) : MeasurePiece(wrapFont!, wrapScale, element);

    // How many columns the row about to be made has, and how far in it starts, with the shapes on its height taken out of
    // it. A shape with room before it cuts the row short there, one at the left of it has the row start after it, and one
    // that leaves too little room either way is written over, the way it was before there were shapes
    private int RoomOn(int row, float indent, int columns, float digit, out float at)
    {
        at = indent;
        if (shapesNow.Count == 0)
            return columns;

        float top = shapedTop - row * shapedLineHeight, bottom = top - shapedLineHeight;
        float from = shapedLeft + indent, to = from + columns * digit;

        foreach (UIWrapArea placed in shapesNow)
        {
            if (!placed.Shape.Across(placed.Bounds, bottom, top, out float shapeFrom, out float shapeTo, placed.Margin) || shapeTo <= from || shapeFrom >= to)
                continue;

            if (shapeFrom - from >= MIN_SHAPED_COLUMNS * digit)
                to = MathF.Min(to, shapeFrom);
            else
                from = MathF.Max(from, shapeTo);
        }

        int room = (int)((to - from) / MathF.Max(1.0f, digit));
        if (room < MIN_SHAPED_COLUMNS)
            return columns;

        at = from - shapedLeft;
        return Math.Min(room, columns);
    }

    // How many columns a piece of a line takes, a tab as so many spaces
    private int Columns(string text, int from, int to)
    {
        int columns = 0;
        for (int i = from; i < to; i++)
        {
            int units = text[i] >= '\u2300' ? EmojiText.Length(wrapFont!, text.AsSpan(i, to - i)) : 0;
            if (units > 0)
            {
                columns += 2;
                i += units - 1;
            }
            else
                columns += text[i] == '\t' ? TabSize : 1;
        }
        return columns;
    }

    /// <summary>The row a place is on, the folded line's for a place folded away.</summary>
    private int RowOf(int line, int column)
    {
        if (rows.Count == 0)
            return 0;

        line = Math.Clamp(line, 0, document.LineCount - 1);
        int row = lineRow[Math.Min(line, lineRow.Length - 1)];
        if (row >= rows.Count)
            return rows.Count - 1;
        if (rows[row].Line != line)
            return row;

        // Along the line's rows to the one the column is on, the end of one row being the start of the next, and never on
        // to the rows of a prediction under it
        while (row + 1 < rows.Count && rows[row + 1].Line == line && rows[row + 1].Predicted == 0 && !rows[row + 1].Block && column >= rows[row + 1].Start)
            row++;
        return row;
    }

    private float RowTop(UIRect area, int row, float lineHeight) => area.Max.Y - (row * lineHeight - scrollY);

    /// <summary>The top of the row a place is on.</summary>
    private float TopOf(UIRect area, int line, int column, float lineHeight) => RowTop(area, RowOf(line, column), lineHeight);

    /// <summary>The top of a line's first row, for what goes by the line (its number, its icon).</summary>
    private float LineTop(UIRect area, int line, float lineHeight) => RowTop(area, RowOf(line, 0), lineHeight);

    /// <summary>How far along its row a place is, from the left of the code.</summary>
    private float ColumnX(UISkin skin, float scale, int line, int column)
    {
        string text = document.LineAt(line);
        column = TextGraphemes.Snap(text, Math.Clamp(column, 0, text.Length));
        if (rows.Count == 0)
            return column <= 0 ? 0.0f : Width(skin, scale, text.AsSpan(0, column));

        int index = RowOf(line, column);
        CodeRow row = rows[index];
        if (row.Line != line)
            return 0.0f;

        int from = Math.Min(row.Start, column);
        return row.Indent + (column <= from ? 0.0f : Width(skin, scale, text.AsSpan(from, column - from)) + InlaysWidth(skin, scale, line, from, column));
    }

    /// <summary>How far along its last row the end of a line is, past any hints after it, for what goes after the line.</summary>
    private float EndX(UISkin skin, float scale, int line, int length) => ColumnX(skin, scale, line, length) + InlaysWidth(skin, scale, line, length, int.MaxValue);

    // The lines the top of the view is inside of, outermost first, worked out when the top or the folds change
    private List<int> StickyLines(int firstLine)
    {
        if (!StickyScroll)
        {
            sticky.Clear();
            return sticky;
        }

        var wanted = (firstLine, document.Version, coloured, foldsChanged);
        if (stickyFor == wanted)
            return sticky;

        stickyFor = wanted;
        sticky.Clear();
        int lineCount = document.LineCount;
        if (foldableSorted.Count > 0 && firstLine > 0)
        {
            // HeaderOf(start) scans at most 7 lines above start, so only scopes with Start <= firstLine + 7 can enclose firstLine.
            int limit = firstLine + 7;
            int low = 0, high = foldableSorted.Count;
            while (low < high)
            {
                int mid = (low + high) >>> 1;
                if (foldableSorted[mid].Start <= limit)
                    low = mid + 1;
                else
                    high = mid;
            }

            for (int i = low - 1; i >= 0; i--)
            {
                var (start, end, maxEnd) = foldableSorted[i];
                if (maxEnd < firstLine)
                    break;
                if (start < 0 || start >= lineCount || firstLine > end)
                    continue;

                int header = HeaderOf(start);
                if (header < firstLine && !sticky.Contains(header))
                    sticky.Add(header);
            }
        }

        sticky.Sort();
        if (sticky.Count > MAX_STICKY)
            sticky.RemoveRange(0, sticky.Count - MAX_STICKY);
        return sticky;
    }

    // The line that says what a bracket opens, the bracket's own line unless it's on a line of its own (C# the Allman way,
    // public int Method() and then { under it), where it's the line before it with something on it that isn't a comment
    // or an attribute. The held lines were a column of lone {s
    private int HeaderOf(int start)
    {
        if (document.LineAt(start).AsSpan().Trim() is not ("{" or "[" or "("))
            return start;

        for (int line = start - 1; line >= 0 && line > start - 8; line--)
        {
            ReadOnlySpan<char> text = document.LineAt(line).AsSpan().Trim();
            if (text.Length == 0 || text.StartsWith("//") || (text[0] == '[' && text[^1] == ']'))
                continue;
            return line;
        }

        return start;
    }

    // Where the lines held at the top are, as many rows as there are of them from the top of the code
    private UIRect StickyBounds(UIRect area, float lineHeight, int count)
    {
        // End at a body-row boundary: a half-visible row under the pinned scopes reads as stray glyphs.
        float bottom = area.Max.Y - count * lineHeight;
        float firstWholeRow = MathF.Ceiling((area.Max.Y + scrollY - bottom) / lineHeight - 0.001f);
        bottom = MathF.Max(area.Min.Y, area.Max.Y + scrollY - firstWholeRow * lineHeight);
        return new UIRect(new Vector2(area.Min.X, bottom), area.Max);
    }

    /// <summary>A press on the lines held at the top goes to the one pressed, true when it was on them.</summary>
    private bool PressSticky(Vector2 point)
    {
        if (paintedSkin is not { } skin || sticky.Count == 0)
            return false;

        float lineHeight = FontOf(skin).LineHeight * paintedScale;
        UIRect area = TextArea(skin, paintedScale);
        if (!StickyBounds(area, lineHeight, sticky.Count).Contains(point))
            return false;

        int index = Math.Clamp((int)((area.Max.Y - point.Y) / lineHeight), 0, sticky.Count - 1);
        GoTo(sticky[index], document.LineAt(sticky[index]).Length - document.LineAt(sticky[index]).TrimStart().Length);
        return true;
    }

    /// <summary>A press on the chevron of a line in the gutter folds or opens it, true when it was on one.</summary>
    private bool PressFold(Vector2 point, UITextPosition at)
    {
        if (paintedSkin is not { } skin)
            return false;

        UIRect area = TextArea(skin, paintedScale);
        float digit = FontOf(skin).Measure("0", paintedScale, markup: false).X;
        if (point.X < area.Min.X - digit * GUTTER_GAP || point.X >= area.Min.X || !foldable.ContainsKey(at.Line))
            return false;

        ToggleFold(at.Line);
        return true;
    }
}
