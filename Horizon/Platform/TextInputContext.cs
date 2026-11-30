using System.Numerics;

namespace Horizon.Platform;

/// <summary>An absolute UTF-16 range in a text control, or <see cref="None"/> when absent.</summary>
public readonly record struct TextInputRange(int Start, int Length)
{
    public static TextInputRange None => new(-1, 0);
    public int End => Start + Length;
    public bool IsFound => Start >= 0;
}

/// <summary>A top-left-origin rectangle in window points.</summary>
public readonly record struct TextInputRect(float X, float Y, float Width, float Height);

/// <summary>Inline preedit and the committed text it temporarily covers.</summary>
public readonly record struct TextInputMark(TextInputRange Replacement, string Text, TextInputRange Selection);

/// <summary>An immutable UTF-16 window into a control's text, including its uncommitted preedit.</summary>
public sealed class TextInputState
{
    public TextInputState(int start, string committed, TextInputRange selection, TextInputMark? mark = null)
    {
        Start = start;
        Committed = committed;
        CommittedSelection = selection;
        Mark = mark;
        Text = mark is { } at
            ? string.Concat(committed.AsSpan(0, at.Replacement.Start - start), at.Text,
                committed.AsSpan(at.Replacement.End - start))
            : committed;
    }

    public int Start { get; }
    public string Committed { get; }
    public string Text { get; }
    public TextInputRange CommittedSelection { get; }
    public TextInputMark? Mark { get; }

    public TextInputRange MarkedRange => Mark is { } at ? new(at.Replacement.Start, at.Text.Length) : TextInputRange.None;
    public TextInputRange Selection => Mark is { } at ? new(at.Replacement.Start + at.Selection.Start, at.Selection.Length) : CommittedSelection;

    /// <summary>Intersects a range with the window and expands boundaries that cut a UTF-16 surrogate pair.</summary>
    public TextInputRange Clip(TextInputRange proposed) => Clip(Text, Start, proposed);

    public static TextInputRange Clip(string text, int start, TextInputRange proposed)
    {
        int end = start + text.Length;
        long proposedEnd = (long)proposed.Start + proposed.Length;
        if (!proposed.IsFound || proposed.Length < 0 || proposed.Start > end || proposedEnd < start)
            return TextInputRange.None;

        int first = Math.Max(start, proposed.Start) - start;
        int last = (int)Math.Min(end, proposedEnd) - start;
        if (SplitsPair(text, first))
            first--;
        if (SplitsPair(text, last))
            last += proposed.Length > 0 ? 1 : -1;
        return new TextInputRange(start + first, last - first);
    }

    public string? Substring(TextInputRange proposed, out TextInputRange actual)
    {
        actual = Clip(proposed);
        return actual.IsFound ? Text.Substring(actual.Start - Start, actual.Length) : null;
    }

    /// <summary>Apple measures a partial setMarkedText replacement from the beginning of the current mark.</summary>
    public TextInputState WithMark(string text, TextInputRange selection, TextInputRange replacement)
    {
        if (text.Length == 0)
            return new(Start, Committed, CommittedSelection);
        if (!selection.IsFound)
            selection = new TextInputRange(text.Length, 0);

        TextInputRange target = CommittedSelection;
        if (Mark is { } mark)
        {
            target = mark.Replacement;
            if (replacement.IsFound && Clip(mark.Text, 0, replacement) is { IsFound: true } part)
            {
                text = string.Concat(mark.Text.AsSpan(0, part.Start), text, mark.Text.AsSpan(part.End));
                selection = new TextInputRange(part.Start + selection.Start, selection.Length);
            }
        }
        else if (replacement.IsFound && Covers(replacement))
        {
            target = Clip(replacement);
        }

        selection = Clip(text, 0, selection);
        if (!selection.IsFound)
            selection = new TextInputRange(text.Length, 0);
        return new(Start, Committed, CommittedSelection, new TextInputMark(target, text, selection));
    }

    /// <summary>Maps an AppKit insertion to committed text, preserving portions of a mark outside the replacement.</summary>
    public bool TryCommit(string text, TextInputRange replacement, out TextInputRange target, out string inserted)
    {
        inserted = text;
        if (!replacement.IsFound)
        {
            target = Mark?.Replacement ?? CommittedSelection;
            return true;
        }

        target = TextInputRange.None;
        if (!Covers(replacement))
            return false;

        var range = Clip(replacement);
        if (Mark is not { } mark)
        {
            target = range;
            return true;
        }

        var marked = MarkedRange;
        if (range.End <= marked.Start || range.Start >= marked.End)
        {
            int shift = range.Start >= marked.End ? mark.Replacement.Length - marked.Length : 0;
            target = new TextInputRange(range.Start + shift, range.Length);
            return true;
        }

        int first = Math.Min(range.Start, marked.Start);
        int last = Math.Max(range.End, marked.End) + mark.Replacement.Length - marked.Length;
        int prefix = Math.Max(0, range.Start - marked.Start);
        int suffix = Math.Max(0, marked.End - range.End);
        target = new TextInputRange(first, last - first);
        inserted = string.Concat(mark.Text.AsSpan(0, prefix), text, mark.Text.AsSpan(mark.Text.Length - suffix));
        return true;
    }

    public bool Covers(TextInputRange range) =>
        range.Start >= Start && range.Length >= 0 && (long)range.Start + range.Length <= (long)Start + Text.Length;

    internal int ToCommitted(int at) => Mark is { } mark && at >= MarkedRange.End
        ? at + mark.Replacement.Length - mark.Text.Length : at;

    internal int FromCommitted(int at) => Mark is { } mark && at >= mark.Replacement.End
        ? at + mark.Text.Length - mark.Replacement.Length : at;

    private static bool SplitsPair(string text, int at) =>
        at > 0 && at < text.Length && char.IsHighSurrogate(text[at - 1]) && char.IsLowSurrogate(text[at]);
}

/// <summary>Character boundary positions on one visual row, in window points.</summary>
public sealed class TextInputLine(int start, float top, float height, float[] boundaries)
{
    public int Start { get; } = start;
    public int End => Start + boundaries.Length - 1;

    internal TextInputRect Rect(TextInputRange range)
    {
        float x = boundaries[range.Start - Start];
        return new TextInputRect(x, top, boundaries[range.End - Start] - x, height);
    }

    internal int IndexAt(Vector2 point)
    {
        if (point.Y < top || point.Y >= top + height || point.X < boundaries[0] || point.X > boundaries[^1])
            return -1;
        int after = Array.BinarySearch(boundaries, point.X);
        return Start + Math.Clamp(after >= 0 ? after : ~after - 1, 0, boundaries.Length - 1);
    }
}

/// <summary>The text and geometry published by the focused control. Native clients may read this on their own thread.</summary>
public sealed class TextInputContext(
    object owner, TextInputState state, TextInputRect caret, TextInputLine[] lines, TextInputLine? markedLine,
    Action<TextInputEdit> edit, object? lastEdit = null)
{
    public object Owner { get; } = owner;
    public TextInputState State { get; } = state;
    public TextInputRect Caret { get; } = caret;
    public object? LastEdit { get; } = lastEdit;

    /// <summary>Reads the control's committed selection, including while a preedit is visible.</summary>
    public string SelectedText => State.Committed.Substring(
        State.CommittedSelection.Start - State.Start, State.CommittedSelection.Length);

    /// <summary>Queues a selection replacement on the UI thread. A stale selection or lost focus discards the edit.</summary>
    public void ReplaceSelection(string text) => edit(new TextInputEdit(State, State.CommittedSelection, text));

    /// <summary>Queues a native input method's preedit update or committed replacement.</summary>
    public void Edit(TextInputEdit request) => edit(request);

    /// <summary>Returns the first visual fragment of the range, which can end at a wrap or newline.</summary>
    public TextInputRect? FirstRect(TextInputState current, TextInputRange proposed, out TextInputRange actual)
    {
        actual = current.Clip(proposed);
        if (!actual.IsFound)
            return null;

        var mark = current.MarkedRange;
        if (mark.IsFound && actual.Start >= mark.Start && actual.Start <= mark.End)
        {
            if (markedLine is not null && current.Mark == State.Mark)
            {
                actual = actual with { Length = Math.Min(actual.Length, mark.End - actual.Start) };
                return markedLine.Rect(actual);
            }

            // A native callback can ask again before the UI paints the new mark. Use the existing anchor
            // until the next publication supplies the new clause's metrics.
            actual = new TextInputRange(mark.Start, 0);
            return LineAt(mark.Start)?.Rect(actual) ?? (Caret with { Width = 0 });
        }

        if (!mark.IsFound && actual.Length == 0 && actual == current.Selection && ReferenceEquals(State, current))
            return Caret with { Width = 0 };

        int start = current.ToCommitted(actual.Start);
        TextInputLine? row = LineAt(start);
        if (row is null)
        {
            if (actual.Start != current.Selection.Start)
            {
                actual = TextInputRange.None;
                return null;
            }
            actual = actual with { Length = 0 };
            return Caret with { Width = 0 };
        }

        int length = Math.Min(actual.Length, row.End - start);
        if (mark.IsFound && actual.Start < mark.Start)
            length = Math.Min(length, mark.Start - actual.Start);
        actual = actual with { Length = length };
        return row.Rect(new TextInputRange(start, length));
    }

    private TextInputLine? LineAt(int start)
    {
        TextInputLine? atEnd = null;
        foreach (var line in lines)
        {
            if (start >= line.Start && start < line.End)
                return line;
            if (start == line.End)
                atEnd = line;
        }
        return atEnd;
    }

    /// <summary>Returns the UTF-16 character index at a window point, or -1 outside the given text.</summary>
    public int CharacterIndex(TextInputState current, Vector2 point)
    {
        int marked = current.Mark == State.Mark ? markedLine?.IndexAt(point) ?? -1 : -1;
        if (marked >= 0)
            return current.Clip(new TextInputRange(marked, 0)).Start;
        foreach (var row in lines)
        {
            int index = row.IndexAt(point);
            if (index >= 0)
                return current.Clip(new TextInputRange(current.FromCommitted(index), 0)).Start;
        }
        return -1;
    }
}

/// <summary>A preedit update when <see cref="Replacement"/> is absent, or a committed replacement otherwise.</summary>
public sealed record TextInputEdit(TextInputState Expected, TextInputRange Replacement, string Text, TextInputMark? Mark = null);
