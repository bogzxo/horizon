namespace Horizon.UI.Components;

// Comments, Ctrl+/ and Shift+Alt+A, in whatever the language writes them with (LineComment and BlockComment, which the
// code editor sets from CodeComments as its language changes). A language with no line comment (HTML, CSS) gets its
// lines wrapped in a block comment by Ctrl+/ instead, the way VS Code does it.
public sealed partial class UITextDocument
{
    /// <summary>
    /// The lines of the selection (or the caret's) made comments, or made code again if every one of them is a comment
    /// already. The comment goes in at the indentation of the least indented of them. A language with no line comment
    /// has the lines wrapped in its block comment instead, or unwrapped when they already are.
    /// </summary>
    public void ToggleComment() => CommentLines(null);

    /// <summary>
    /// Visual Studio's Ctrl+K Ctrl+C, the lines of the selection (or the caret's) made comments whatever they are now, a
    /// line that's a comment already one more deep. A language with no line comment has them wrapped in its block comment.
    /// </summary>
    public void CommentSelection() => CommentLines(true);

    /// <summary>
    /// Visual Studio's Ctrl+K Ctrl+U, the comment taken off every line of the selection (or the caret's) that is one, the
    /// rest left as they are. A language with no line comment has them unwrapped from its block comment.
    /// </summary>
    public void UncommentSelection() => CommentLines(false);

    // The lines commented (true), uncommented (false) or either, whichever they all aren't (null, Ctrl+/)
    private void CommentLines(bool? wanted)
    {
        if (LineComment.Length == 0)
        {
            if (BlockComment.Start.Length > 0 && BlockComment.End.Length > 0 && wanted != BlockLines())
                ToggleLinesAsBlock();
            return;
        }

        if (extras.Count > 0 && !batching)
        {
            CommentLinesAtEvery(wanted);
            return;
        }

        Record(EditKind.Other);
        var (first, last) = SelectedLines();
        string mark = LineComment + " ";

        bool allComments = true;
        int indent = int.MaxValue;
        for (int line = first; line <= last; line++)
        {
            string text = lines[line];
            if (text.Trim().Length == 0) continue;
            indent = Math.Min(indent, text.Length - text.TrimStart().Length);
            if (!text.TrimStart().StartsWith(LineComment)) allComments = false;
        }

        if (indent == int.MaxValue)
            return;

        bool taking = wanted is { } commenting ? !commenting : allComments;
        RecordRange(first, last - first + 1, last - first + 1);
        int caretShift = 0, anchorShift = 0;
        for (int line = first; line <= last; line++)
        {
            string text = lines[line];
            if (text.Trim().Length == 0) continue;

            // Uncommenting leaves a line that isn't a comment as it is
            if (taking && !text.TrimStart().StartsWith(LineComment)) continue;

            int shift;
            if (taking)
            {
                int at = text.IndexOf(LineComment, StringComparison.Ordinal);
                int length = text.AsSpan(at).StartsWith(mark) ? mark.Length : LineComment.Length;
                lines[line] = text.Remove(at, length);
                shift = -length;
            }
            else
            {
                lines[line] = text.Insert(indent, mark);
                shift = mark.Length;
            }

            if (line == Caret.Line) caretShift = shift;
            if (line == Anchor.Line) anchorShift = shift;
        }

        Caret = Clamp(Caret with { Column = Math.Max(0, Caret.Column + caretShift) });
        Anchor = Clamp(Anchor with { Column = Math.Max(0, Anchor.Column + anchorShift) });
        preferredColumn = GraphemeColumn(Caret);
        Touched();
    }

    /// <summary>
    /// Shift+Alt+A, the selection put inside a block comment, or taken out of the one it is (or sits just inside of).
    /// Nothing selected, the comment the caret is in on its line is taken off, or an empty one goes in with the caret in
    /// its middle. A language with no block comment gets its line comment instead.
    /// </summary>
    public void ToggleBlockComment()
    {
        var (open, close) = BlockComment;
        if (open.Length == 0 || close.Length == 0)
        {
            ToggleComment();
            return;
        }

        if (extras.Count > 0 && !batching)
        {
            ToggleBlockCommentAtEvery();
            return;
        }

        Record(EditKind.Other);

        if (HasSelection)
        {
            UITextPosition start = SelectionStart, end = SelectionEnd;
            string selected = SelectedText;
            string before = lines[start.Line][..start.Column], after = lines[end.Line][end.Column..];

            if (selected.Length >= open.Length + close.Length && selected.StartsWith(open, StringComparison.Ordinal) && selected.EndsWith(close, StringComparison.Ordinal))
            {
                Unwrap(start, end);
            }
            else if (before.TrimEnd().EndsWith(open, StringComparison.Ordinal) && after.TrimStart().StartsWith(close, StringComparison.Ordinal))
            {
                int openAt = before.TrimEnd().Length - open.Length;
                int closeEnd = end.Column + (after.Length - after.TrimStart().Length) + close.Length;
                Unwrap(new UITextPosition(start.Line, openAt), new UITextPosition(end.Line, closeEnd));
            }
            else
            {
                Wrap(start, end);
            }
        }
        else
        {
            string text = lines[Caret.Line];
            int openAt = text[..Caret.Column].LastIndexOf(open, StringComparison.Ordinal);
            int closeAt = openAt < 0 ? -1 : text.IndexOf(close, Math.Max(Caret.Column, openAt + open.Length), StringComparison.Ordinal);
            bool inside = openAt >= 0 && closeAt >= 0 && text.IndexOf(close, openAt + open.Length, StringComparison.Ordinal) == closeAt;

            if (inside)
            {
                Unwrap(new UITextPosition(Caret.Line, openAt), new UITextPosition(Caret.Line, closeAt + close.Length));
            }
            else
            {
                int at = Caret.Column;
                RecordSingleLine(Caret.Line);
                lines[Caret.Line] = text.Insert(at, open + "  " + close);
                Caret = Anchor = Caret with { Column = at + open.Length + 1 };
            }
        }

        preferredColumn = GraphemeColumn(Caret);
        Touched();
    }

    // Ctrl+/ in a language with only block comments, the whole lines (from the first thing on the first to the last
    // thing on the last) wrapped in one, or unwrapped when that's what they are already
    private void ToggleLinesAsBlock()
    {
        if (extras.Count > 0 && !batching)
        {
            ToggleLinesAsBlockAtEvery();
            return;
        }

        var (first, last) = SelectedLines();
        while (first < last && lines[first].Trim().Length == 0) first++;
        while (last > first && lines[last].Trim().Length == 0) last--;
        if (lines[first].Trim().Length == 0)
            return;

        Record(EditKind.Other);
        var (open, close) = BlockComment;
        string top = lines[first], bottom = lines[last];
        var start = new UITextPosition(first, top.Length - top.TrimStart().Length);
        var end = new UITextPosition(last, bottom.TrimEnd().Length);
        bool wrapped = top.AsSpan(start.Column).StartsWith(open) && bottom.AsSpan(0, end.Column).EndsWith(close)
            && (first != last || end.Column - start.Column >= open.Length + close.Length);

        if (wrapped)
            Unwrap(start, end);
        else
            Wrap(start, end);

        preferredColumn = GraphemeColumn(Caret);
        Touched();
    }

    // Whether the lines of the selection are wrapped in the block comment already, the way ToggleLinesAsBlock sees it.
    // Null for nothing but blank lines, which has nothing to wrap either way
    private bool? BlockLines()
    {
        var (first, last) = SelectedLines();
        while (first < last && lines[first].Trim().Length == 0) first++;
        while (last > first && lines[last].Trim().Length == 0) last--;
        if (lines[first].Trim().Length == 0)
            return null;

        var (open, close) = BlockComment;
        string top = lines[first], bottom = lines[last];
        int start = top.Length - top.TrimStart().Length, end = bottom.TrimEnd().Length;
        return top.AsSpan(start).StartsWith(open) && bottom.AsSpan(0, end).EndsWith(close)
            && (first != last || end - start >= open.Length + close.Length);
    }

    // The block comment's marks put round the text from one place to another, a space inside each. What was selected
    // stays selected, inside of them
    private void Wrap(UITextPosition start, UITextPosition end)
    {
        var (open, close) = BlockComment;
        InsertOnLine(end.Line, end.Column, " " + close, pushesAt: false);
        InsertOnLine(start.Line, start.Column, open + " ", pushesAt: true);
    }

    // The marks taken off a comment that runs from the start of its opening mark to the end of its closing one, the
    // space inside each with them
    private void Unwrap(UITextPosition start, UITextPosition end)
    {
        var (open, close) = BlockComment;
        int from = end.Column - close.Length;
        if (from > 0 && lines[end.Line][from - 1] == ' ' && (end.Line != start.Line || from - 1 >= start.Column + open.Length))
            from--;
        RemoveOnLine(end.Line, from, end.Column - from);

        string top = lines[start.Line];
        int length = open.Length;
        if (start.Column + length < top.Length && top[start.Column + length] == ' ')
            length++;
        RemoveOnLine(start.Line, start.Column, length);
    }

    // Text put into a line, the carets on it after the place moved along with it (and the one right at it as well, when asked)
    private void InsertOnLine(int line, int column, string text, bool pushesAt)
    {
        RecordSingleLine(line);
        lines[line] = lines[line].Insert(column, text);
        UITextPosition Pushed(UITextPosition at) =>
            at.Line == line && (at.Column > column || (pushesAt && at.Column == column)) ? at with { Column = at.Column + text.Length } : at;
        Caret = Pushed(Caret);
        Anchor = Pushed(Anchor);
    }

    // Text taken out of a line, a caret inside of what went left where it was
    private void RemoveOnLine(int line, int column, int length)
    {
        RecordSingleLine(line);
        lines[line] = lines[line].Remove(column, length);
        UITextPosition Pulled(UITextPosition at) =>
            at.Line == line && at.Column > column ? at with { Column = Math.Max(column, at.Column - length) } : at;
        Caret = Pulled(Caret);
        Anchor = Pulled(Anchor);
    }

    private void CommentLinesAtEvery(bool? wanted) => EditAtEvery(EditKind.Other, () => CommentLines(wanted));
    private void ToggleBlockCommentAtEvery() => EditAtEvery(EditKind.Other, ToggleBlockComment);
    private void ToggleLinesAsBlockAtEvery() => EditAtEvery(EditKind.Other, ToggleLinesAsBlock);
}
