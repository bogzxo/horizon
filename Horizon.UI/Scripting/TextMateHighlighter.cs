using System.Buffers;
using System.Runtime.InteropServices;

using TextMateSharp.Grammars;

namespace Horizon.UI.Scripting;

/// <summary>
/// Colours code with a TextMate grammar, the kind VS Code colours everything with, through TextMateSharp (a port of
/// vscode-textmate over Oniguruma). A grammar reads a line at a time and leaves off in a state (its rule stack, inside
/// a block comment, inside a string) that the next line starts from, so the whole is read line by line from the top
/// and every line's starting state is kept (<see cref="CodeLineStart.State"/>), which is what lets one line be coloured
/// again on its own as it is typed. The scopes a grammar puts on a token become the skin's kinds through
/// <see cref="SyntaxScopes"/>, and the brackets of the code, in whatever language, are coloured by how deep they are,
/// the way VS Code's bracket pairs are, which is also what the editor folds and indents by.
/// <para>
/// A grammar isn't safe to use from two threads at once, so background reads take a lock round every line.
/// Paint-time reads skip a busy grammar and retry later, keeping the editor responsive while a file is coloured.
/// </para>
/// </summary>
public sealed class TextMateHighlighter : ICodeHighlighter
{
    // How long one line may take before the grammar gives up on it, a pathological regex on a minified line. It's time
    // by the clock, a thread waiting for a core counts too, so the engine's tests (thousands at once on a busy machine)
    // give it longer, and what they compare isn't a line cut short by how busy the machine was
    internal static TimeSpan LineLimit { get; set; } = TimeSpan.FromMilliseconds(250);

    // A line longer than this is read a piece at a time (see LongLineSpans), each piece the grammar's line with the state
    // carried on from the one before, the lock taken a piece at a time. An agent's chat saved as JSON is one line of a
    // fifth of a megabyte, read whole it ran into LINE_LIMIT and was left plain from where it gave up, a quarter of a
    // second on the editor's thread when it opened and again at every letter typed into it
    internal const int LONG_LINE = 8 * 1024;

    // About how long a piece is, cut just after a comma, a bracket or a space near its end so a token is seldom cut in two
    internal const int PIECE = 2048;

    private static readonly SearchValues<char> Brackets = SearchValues.Create("()[]{}");

    // Bounded per-grammar trie caching (SyntaxKind, HoldsBrackets) for full scope stacks so tokenizing doesn't repeat
    // prefix checks and ConcurrentDictionary lookups on every token. Only touched while holding lock (grammar).
    private const int MAX_SCOPE_NODES = 2048;

    private sealed class ScopeNode
    {
        public Dictionary<string, ScopeNode>? Children;
        public SyntaxKind Kind;
        public bool HoldsBrackets;
        public bool Resolved;
    }

    private readonly IGrammar grammar;
    private readonly ScopeNode scopeRoot = new();
    private int scopeNodeCount;
    // Reusable scratch buffer for ReadLine (always under lock (grammar)) so each line's returned List<SyntaxSpan>
    // is allocated at exact capacity with zero intermediate growth arrays or trailing slack
    private readonly List<SyntaxSpan> lineScratch = [];

    public string Name { get; }

    /// <summary>TextMate tokenizes line by line and never needs the full joined document string.</summary>
    public bool NeedsFullText => false;

    /// <summary>The scope the grammar is under, source.cs, source.python, text.html.markdown.</summary>
    public string ScopeName => grammar.GetScopeName();

    // Incremental dirty-line cache for callers that lex by lines + version without passing an explicit CodeColouring,
    // plus a lock-free last-line snapshot so FreshColours() avoids redundant lock(grammar) contention.
    private int cachedVersion = -1;
    private int firstDirtyLine = int.MaxValue;
    private CodeColouring? cachedColouring;
    private volatile SingleLineCache? lastSingleLine;

    private sealed record SingleLineCache(string Line, int Depth, object? State, List<SyntaxSpan> Spans);

    /// <summary>How many lines were actually tokenized by the grammar in the most recent read call (for diagnostics/tests).</summary>
    internal int LastLexedLineCount { get; private set; }

    /// <summary>Marks lines from <paramref name="line"/> onward as dirty for subsequent incremental reads.</summary>
    public void MarkDirty(int line)
    {
        int clamped = Math.Max(0, line);
        if (clamped < firstDirtyLine)
            firstDirtyLine = clamped;
    }

    public TextMateHighlighter(IGrammar grammar, string name)
    {
        this.grammar = grammar;
        Name = name;
    }

    public List<SyntaxSpan>[] Read(string code, int lineCount, CodeLineStart[]? starts = null, List<HidlSwatch>? swatches = null, List<HidlArt>? art = null)
    {
        swatches?.Clear();
        art?.Clear();

        var spans = new List<SyntaxSpan>[Math.Max(1, lineCount)];
        IStateStack? state = null;
        int depth = 0, at = 0, lexed = 0;

        // The lock is taken a line at a time, a big file read on the pool held it for seconds and a line typed on the
        // editor's thread meanwhile waited for all of it
        for (int line = 0; line < spans.Length; line++)
        {
            int end = at < code.Length ? code.IndexOf('\n', at) : -1;
            if (end < 0)
                end = Math.Max(at, code.Length);

            if (starts is not null && line < starts.Length)
                starts[line] = new CodeLineStart(depth, state);

            spans[line] = ReadWhole(code.AsMemory(at, end - at), ref state, ref depth);
            lexed++;
            at = end + 1;
        }

        LastLexedLineCount = lexed;
        if (swatches is not null && ScopeName is "source.hlsl" or "source.slang")
            HidlHighlighter.ExtractShaderSwatches(code, swatches);
        return spans;
    }

    public List<SyntaxSpan>[] ReadLines(string[] lines, CodeLineStart[]? starts = null, List<HidlSwatch>? swatches = null, List<HidlArt>? art = null) =>
        ReadLines(lines, starts, swatches, art, destination: null);

    internal List<SyntaxSpan>[] ReadLines(string[] lines, CodeLineStart[]? starts, List<HidlSwatch>? swatches, List<HidlArt>? art, List<SyntaxSpan>[]? destination)
    {
        swatches?.Clear();
        art?.Clear();

        int count = Math.Max(1, lines.Length);
        var spans = destination is not null && destination.Length == count ? destination : new List<SyntaxSpan>[count];
        IStateStack? state = null;
        int depth = 0;

        for (int line = 0; line < count; line++)
        {
            if (starts is not null && line < starts.Length)
                starts[line] = new CodeLineStart(depth, state);

            spans[line] = ReadWhole((line < lines.Length ? lines[line] : string.Empty).AsMemory(), ref state, ref depth);
        }

        LastLexedLineCount = count;
        if (swatches is not null && ScopeName is "source.hlsl" or "source.slang")
            HidlHighlighter.ExtractShaderSwatches(lines, swatches);
        return spans;
    }

    /// <summary>
    /// Incrementally re-lexes <paramref name="lines"/> from the earliest dirty line using cached per-line
    /// <see cref="IStateStack"/> entries, stopping as soon as output state converges with the cached state.
    /// </summary>
    public List<SyntaxSpan>[] ReadIncremental(string[] lines, int version, int dirtyLine = 0, CodeLineStart[]? starts = null)
    {
        int count = Math.Max(1, lines.Length);
        CodeLineStart[] lineStarts = starts is not null && starts.Length >= count ? starts : new CodeLineStart[count];

        CodeColouring? previous = cachedColouring;
        if (previous is not null && version == cachedVersion && firstDirtyLine == int.MaxValue && previous.Lines.Length == lines.Length)
        {
            if (starts is not null)
                Array.Copy(previous.Starts, 0, starts, 0, Math.Min(starts.Length, previous.Starts.Length));
            LastLexedLineCount = 0;
            return previous.Spans;
        }

        List<SyntaxSpan>[] result;
        if (previous is not null && previous.Lines.Length > 0)
        {
            int hint = Math.Min(firstDirtyLine, Math.Max(0, dirtyLine));
            result = ReadAgain(lines, lineStarts, previous, copyKept: false, dirtyHint: hint);
        }
        else
        {
            result = ReadLines(lines, lineStarts);
        }

        cachedColouring = new CodeColouring(lines, result, lineStarts);
        cachedVersion = version;
        firstDirtyLine = int.MaxValue;
        return result;
    }

    public List<SyntaxSpan>[] ReadAgain(string code, string[] lines, CodeLineStart[] starts, CodeColouring last, List<HidlSwatch>? swatches = null, List<HidlArt>? art = null)
    {
        swatches?.Clear();
        art?.Clear();
        List<SyntaxSpan>[] result = ReadAgain(lines, starts, last, copyKept: false);
        if (swatches is not null && ScopeName is "source.hlsl" or "source.slang")
            HidlHighlighter.ExtractShaderSwatches(lines, swatches);
        return result;
    }

    /// <summary>
    /// Helper method for <see cref="ReadAgain(string, string[], CodeLineStart[], CodeColouring, List{HidlSwatch}?, List{HidlArt}?)"/>,
    /// the lines before the first that changed and after the last kept as they were, the ones between read again from
    /// the state the first of them started in. The reading stops at the first line past the edit that starts in the
    /// state and at the depth of brackets it started in last time, everything after it is coloured the same as it was.
    /// </summary>
    /// <param name="copyKept">Whether what's kept is copied, for a highlighter that writes over the spans after (HIDL's).</param>
    internal List<SyntaxSpan>[] ReadAgain(string[] lines, CodeLineStart[] starts, CodeColouring last, bool copyKept, int dirtyHint = 0) =>
        ReadAgain(lines, starts, last, copyKept, out _, out _, dirtyHint, destination: null);

    internal List<SyntaxSpan>[] ReadAgain(
        string[] lines,
        CodeLineStart[] starts,
        CodeColouring last,
        bool copyKept,
        out int singleChangedLine,
        out int lexedLines,
        int dirtyHint = 0,
        List<SyntaxSpan>[]? destination = null)
    {
        singleChangedLine = -1;
        lexedLines = 0;

        int count = Math.Max(1, lines.Length), was = last.Lines.Length;
        var spans = destination is not null && destination.Length == count ? destination : new List<SyntaxSpan>[count];
        if (lines.Length == 0 || was == 0 || last.Spans.Length != was || last.Starts.Length != was)
        {
            lexedLines = ReadFrom(lines, starts, spans, 0, CodeLineStart.First, last, int.MaxValue, copyKept);
            return spans;
        }

        // The first line that isn't what it was, and how many at the end are
        int limit = Math.Min(lines.Length, was);
        int first = Math.Clamp(dirtyHint, 0, limit);
        // Verify prefix before dirtyHint if caller passed a hint > 0 (fast reference check on identical strings)
        if (first > 0)
        {
            for (int i = 0; i < first; i++)
            {
                if (!ReferenceEquals(lines[i], last.Lines[i]) && !string.Equals(lines[i], last.Lines[i], StringComparison.Ordinal))
                {
                    first = i;
                    break;
                }
            }
        }
        while (first < limit && string.Equals(lines[first], last.Lines[first], StringComparison.Ordinal))
            first++;
        int same = 0;
        while (same < limit - first && string.Equals(lines[lines.Length - 1 - same], last.Lines[was - 1 - same], StringComparison.Ordinal))
            same++;

        // If every remaining line matches the prefix of the previous colouring (e.g. rapid tail deletions or no change),
        // reuse them directly without indexing past the shrunk line array.
        if (first >= count)
        {
            if (!copyKept)
            {
                Array.Copy(last.Spans, 0, spans, 0, count);
                if (starts.Length > 0)
                    Array.Copy(last.Starts, 0, starts, 0, Math.Min(count, starts.Length));
            }
            else
            {
                for (int line = 0; line < count; line++)
                {
                    spans[line] = Kept(last.Spans[line], true);
                    if (line < starts.Length)
                        starts[line] = last.Starts[line];
                }
            }

            LastLexedLineCount = 0;
            return spans;
        }

        // From where the first changed line started last time, or the last line again for lines added after the end
        int from = Math.Clamp(first, 0, Math.Min(was - 1, count - 1));
        if (!copyKept)
        {
            if (from > 0)
            {
                Array.Copy(last.Spans, 0, spans, 0, from);
                if (starts.Length > 0)
                    Array.Copy(last.Starts, 0, starts, 0, Math.Min(from, starts.Length));
            }
        }
        else
        {
            for (int line = 0; line < from; line++)
            {
                spans[line] = Kept(last.Spans[line], true);
                if (line < starts.Length)
                    starts[line] = last.Starts[line];
            }
        }

        lexedLines = ReadFrom(lines, starts, spans, from, last.Starts[from], last, lines.Length - same, copyKept);
        if (lines.Length == was && first + same == count - 1)
            singleChangedLine = first;
        return spans;
    }

    // The lines from one on, read until one at or past where the lines are the same again starts as it did last time
    private int ReadFrom(string[] lines, CodeLineStart[] starts, List<SyntaxSpan>[] spans, int from, CodeLineStart start, CodeColouring last, int sameFrom, bool copyKept)
    {
        IStateStack? state = start.State as IStateStack;
        int depth = start.Depth, shift = lines.Length - last.Lines.Length;
        int lexed = 0;

        for (int line = from; line < spans.Length; line++)
        {
            int old = line - shift;
            int remaining = spans.Length - line;
            if (line >= sameFrom && old >= 0 && old < last.Starts.Length
                && old + remaining <= last.Spans.Length && old + remaining <= last.Starts.Length
                && depth == last.Starts[old].Depth && Equals(state, last.Starts[old].State))
            {
                if (!copyKept)
                {
                    Array.Copy(last.Spans, old, spans, line, remaining);
                    int startsCopy = Math.Min(remaining, Math.Max(0, starts.Length - line));
                    if (startsCopy > 0)
                        Array.Copy(last.Starts, old, starts, line, startsCopy);
                }
                else
                {
                    for (; line < spans.Length; line++)
                    {
                        int oldLine = line - shift;
                        spans[line] = Kept(last.Spans[oldLine], true);
                        if (line < starts.Length)
                            starts[line] = last.Starts[oldLine];
                    }
                }

                LastLexedLineCount = lexed;
                return lexed;
            }

            if (line < starts.Length)
                starts[line] = new CodeLineStart(depth, state);

            // The line as it was last time, a long one is read again from just before what changed in it
            int was = old >= 0 && old < last.Lines.Length ? old : last.Lines.Length > 0 ? Math.Clamp(line, 0, last.Lines.Length - 1) : -1;
            bool known = was >= 0 && was < last.Spans.Length && was < last.Lines.Length;
            spans[line] = ReadWhole((line < lines.Length ? lines[line] : string.Empty).AsMemory(), ref state, ref depth,
                known ? last.Spans[was] : null, known ? last.Lines[was] : null);
            lexed++;
        }

        LastLexedLineCount = lexed;
        return lexed;
    }

    private static List<SyntaxSpan> Kept(List<SyntaxSpan> spans, bool copy) => copy ? [.. spans] : spans;

    public bool TryReadLine(string line, in CodeLineStart start, out List<SyntaxSpan>? spans)
    {
        if (lastSingleLine is { } cached && ReferenceEquals(cached.Line, line) && cached.Depth == start.Depth && Equals(cached.State, start.State))
        {
            spans = cached.Spans;
            return true;
        }

        spans = null;
        if (line.Length > LONG_LINE)
        {
            IStateStack? from = start.State as IStateStack;
            int at = start.Depth;
            spans = ReadWhole(line.AsMemory(), ref from, ref at);
            return true;
        }

        if (!Monitor.TryEnter(grammar)) return false;
        try
        {
            IStateStack? state = start.State as IStateStack;
            int depth = start.Depth;
            spans = ReadLine(line.AsMemory(), ref state, ref depth);
            lastSingleLine = new SingleLineCache(line, start.Depth, start.State, spans);
            return true;
        }
        finally { Monitor.Exit(grammar); }
    }

    public List<SyntaxSpan> ReadLine(string line, in CodeLineStart start)
    {
        IStateStack? state = start.State as IStateStack;
        int depth = start.Depth;
        return ReadWhole(line.AsMemory(), ref state, ref depth);
    }

    public List<SyntaxSpan>? ReadUpTo(string line, in CodeLineStart start, int goal, int budget, List<SyntaxSpan>? last, string? lastLine) =>
        ReadLong(line.AsMemory(), start, goal, budget, last as LongLineSpans, lastLine.AsMemory());

    // Helper method for one line of a whole read from a state, leaving the state where the line left it. A long one is
    // read a piece at a time, each under the lock, going on from how it was read last time when that's given
    private List<SyntaxSpan> ReadWhole(ReadOnlyMemory<char> text, ref IStateStack? state, ref int depth, List<SyntaxSpan>? last = null, string? lastText = null)
    {
        if (text.Length > LONG_LINE)
        {
            LongLineSpans read = ReadLong(text, new CodeLineStart(depth, state), text.Length, int.MaxValue, last as LongLineSpans, lastText.AsMemory());
            state = read.End.State as IStateStack;
            depth = read.End.Depth;
            return read;
        }

        lock (grammar)
            return ReadLine(text, ref state, ref depth);
    }

    /// <summary>
    /// Helper method to read a long line a piece at a time (see <see cref="LongLineSpans"/>), as far as a place in it and
    /// no more than so many letters this time. Given how it was read before, what's the same at its start is taken over
    /// up to the last piece that started in it, and past what changed, a piece the last read started at a place where
    /// the grammar is in the state it was in then has everything after it taken over too, moved along by what the edit
    /// added or took out. A letter typed into the middle of a fifth of a megabyte reads a piece or two again.
    /// </summary>
    private LongLineSpans ReadLong(ReadOnlyMemory<char> text, CodeLineStart start, int goal, int budget, LongLineSpans? last, ReadOnlyMemory<char> lastText)
    {
        ReadOnlySpan<char> now = text.Span;
        var read = new LongLineSpans(now.Length);
        int pos = 0, delta = 0, tail = int.MaxValue, next = 0, spanCursor = 0;
        CodeLineStart at = start;

        if (last is { Pieces.Count: > 0 } && last.Pieces[0].Start == start && lastText.Length == last.Length)
        {
            ReadOnlySpan<char> was = lastText.Span;
            int same = now.CommonPrefixLength(was);

            // The pieces that started in what's the same, and the spans before the last of them
            int kept = last.Pieces.Count - 1;
            while (kept > 0 && last.Pieces[kept].At > same)
                kept--;
            for (int i = 0; i <= kept; i++)
                read.Pieces.Add(last.Pieces[i]);
            (pos, at) = last.Pieces[kept];
            for (; spanCursor < last.Count; spanCursor++)
            {
                SyntaxSpan span = last[spanCursor];
                if (span.Start >= pos) break;
                read.Add(span);
            }

            // How much is the same at the end, not reaching back into what's the same at the start
            int most = Math.Min(now.Length, was.Length) - same, suffix = 0;
            while (suffix < most && now[now.Length - 1 - suffix] == was[was.Length - 1 - suffix])
                suffix++;
            delta = now.Length - was.Length;
            tail = was.Length - suffix;
            next = kept + 1;
        }
        else
        {
            read.Pieces.Add((0, start));
        }

        int begun = pos;
        while (pos < now.Length && pos < goal && pos - begun < budget)
        {
            // The first piece of the last read that starts here or after, in the part that's the same at the end
            while (last is not null && next < last.Pieces.Count && last.Pieces[next].At + delta < pos)
                next++;
            bool aligned = last is not null && next < last.Pieces.Count && last.Pieces[next].At >= tail;

            // Started where one of the last read's did, in the state it was in, everything after it is as it was
            if (aligned && last!.Pieces[next].At + delta == pos && last.Pieces[next].Start == at)
            {
                int from = last.Pieces[next].At;
                int reusedTo = Math.Min(now.Length, last.ReadTo + delta);
                if (from < last.ReadTo)
                {
                    for (int i = next; i < last.Pieces.Count; i++)
                    {
                        int moved = last.Pieces[i].At + delta;
                        if (moved > read.Pieces[^1].At && moved <= now.Length)
                            read.Pieces.Add((moved, last.Pieces[i].Start));
                    }

                    for (int i = spanCursor; i < last.Count; i++)
                    {
                        SyntaxSpan span = last[i];
                        if (span.Start >= from)
                            read.Add(span with { Start = span.Start + delta });
                    }
                }

                // If the previous read covered the whole line or already reached our goal/budget, we're done;
                // otherwise continue tokenizing from where the partial read stopped.
                if (last.Whole || reusedTo >= Math.Min(now.Length, goal) || reusedTo - begun >= budget)
                {
                    read.ReadTo = reusedTo;
                    read.End = last.End;
                    return read;
                }

                pos = reusedTo;
                at = last.End;
                last = null;
                continue;
            }

            if (read.Pieces[^1].At != pos)
                read.Pieces.Add((pos, at));

            // Past the edit a piece ends where one of the last read's did, so the two can meet again, elsewhere near PIECE
            int end = Math.Min(now.Length, pos + PIECE);
            if (end < now.Length)
            {
                if (aligned && last!.Pieces[next].At + delta == pos)
                    aligned = ++next < last.Pieces.Count;
                int there = aligned ? Math.Min(now.Length, last!.Pieces[next].At + delta) : -1;
                end = there > pos && there <= pos + PIECE * 2 ? there : CutNear(now, pos, end);
            }

            // Guarantee strict forward progress without splitting a UTF-16 surrogate pair
            if (end <= pos)
            {
                end = Math.Min(now.Length, pos + 1);
                if (end < now.Length && char.IsHighSurrogate(now[end - 1]) && char.IsLowSurrogate(now[end]))
                    end++;
            }

            IStateStack? state = at.State as IStateStack;
            int depth = at.Depth;
            lock (grammar)
                ReadInto(read, text[pos..end], pos, ref state, ref depth);
            at = new CodeLineStart(depth, state);
            pos = end;
        }

        read.ReadTo = pos;
        read.End = at;
        if (pos < now.Length && read.Pieces[^1].At != pos)
            read.Pieces.Add((pos, at));
        return read;
    }

    // Where a piece from a place is cut, just after the last comma, bracket or space in the second half of it, at the
    // most letters otherwise, never between the two halves of a letter outside the basic plane, and always advancing past from
    internal static int CutNear(ReadOnlySpan<char> line, int from, int most)
    {
        if (from >= line.Length)
            return line.Length;

        most = Math.Clamp(most, from + 1, line.Length);
        int half = from + PIECE / 2;
        for (int i = most - 1; i > half; i--)
        {
            if (line[i] is ',' or ';' or ' ' or '\t' or '}' or ']' or ')')
                return i + 1;
        }

        if (char.IsHighSurrogate(line[most - 1]))
        {
            if (most - 1 > from)
                return most - 1;
            if (most < line.Length && char.IsLowSurrogate(line[most]))
                return most + 1;
        }

        return most;
    }

    /// <summary>
    /// Helper method to read one line from a state, leaving the state and the depth of brackets where the line left
    /// them. The grammar's tokens become spans of the skin's kinds, whitespace at their ends left out and neighbours
    /// of one kind joined, so a line is as few draws as it can be.
    /// </summary>
    private List<SyntaxSpan> ReadLine(ReadOnlyMemory<char> text, ref IStateStack? state, ref int depth)
    {
        if (text.Length == 0)
        {
            // An empty line still moves the state on, a block comment is still open after one
            state = grammar.TokenizeLine(new LineText(text), state!, LineLimit).RuleStack;
            return [];
        }

        lineScratch.Clear();
        ReadInto(lineScratch, text, 0, ref state, ref depth);
        int count = lineScratch.Count;
        if (count == 0)
            return [];

        var spans = new List<SyntaxSpan>(count);
        CollectionsMarshal.SetCount(spans, count);
        CollectionsMarshal.AsSpan(lineScratch).CopyTo(CollectionsMarshal.AsSpan(spans));
        return spans;
    }

    // Helper method to resolve a token's scope stack through the per-grammar trie cache (called under lock (grammar))
    private void ResolveScopes(IReadOnlyList<string> scopes, out SyntaxKind kind, out bool holdsBrackets)
    {
        ScopeNode node = scopeRoot;
        for (int i = 1; i < scopes.Count; i++)
        {
            string scope = scopes[i];
            if (node.Children is null)
            {
                if (scopeNodeCount >= MAX_SCOPE_NODES)
                {
                    kind = SyntaxScopes.KindOf(scopes);
                    holdsBrackets = SyntaxScopes.HoldsBrackets(scopes);
                    return;
                }
                node.Children = new Dictionary<string, ScopeNode>(StringComparer.Ordinal);
            }

            if (!node.Children.TryGetValue(scope, out ScopeNode? next))
            {
                if (scopeNodeCount >= MAX_SCOPE_NODES)
                {
                    kind = SyntaxScopes.KindOf(scopes);
                    holdsBrackets = SyntaxScopes.HoldsBrackets(scopes);
                    return;
                }
                next = new ScopeNode();
                node.Children[scope] = next;
                scopeNodeCount++;
            }

            node = next;
        }

        if (!node.Resolved)
        {
            node.Kind = SyntaxScopes.KindOf(scopes);
            node.HoldsBrackets = SyntaxScopes.HoldsBrackets(scopes);
            node.Resolved = true;
        }

        kind = node.Kind;
        holdsBrackets = node.HoldsBrackets;
    }

    // Helper method for ReadLine, a line or a piece of one read into spans, its spans moved along by where it is in its
    // line, none of them joined onto one before it (a piece's first onto the last of the piece before)
    private void ReadInto(List<SyntaxSpan> spans, ReadOnlyMemory<char> text, int offset, ref IStateStack? state, ref int depth)
    {
        int first = spans.Count;
        ITokenizeLineResult result = grammar.TokenizeLine(new LineText(text), state!, LineLimit);
        state = result.RuleStack;
        ReadOnlySpan<char> line = text.Span;

        IReadOnlyList<string>? prevScopes = null;
        SyntaxKind prevKind = SyntaxKind.Name;
        bool prevHoldsBrackets = true;

        foreach (IToken token in result.Tokens)
        {
            int from = Math.Clamp(token.StartIndex, 0, line.Length), to = Math.Clamp(token.EndIndex, from, line.Length);
            while (from < to && char.IsWhiteSpace(line[from])) from++;
            while (to > from && char.IsWhiteSpace(line[to - 1])) to--;
            if (to <= from)
                continue;

            SyntaxKind kind;
            bool holdsBrackets;
            IReadOnlyList<string> scopes = token.Scopes;
            if (scopes.Count <= 1)
            {
                kind = SyntaxKind.Name;
                holdsBrackets = true;
            }
            else if (ReferenceEquals(scopes, prevScopes))
            {
                kind = prevKind;
                holdsBrackets = prevHoldsBrackets;
            }
            else
            {
                ResolveScopes(scopes, out kind, out holdsBrackets);
                prevScopes = scopes;
                prevKind = kind;
                prevHoldsBrackets = holdsBrackets;
            }

            if (!holdsBrackets || line.Slice(from, to - from).IndexOfAny(Brackets) < 0)
            {
                AddTrimmed(spans, first, offset, from, to, kind);
                continue;
            }

            // The brackets in it coloured by their depth, whatever is between them as the token is
            int runStart = from;
            for (int i = from; i < to; i++)
            {
                char c = line[i];
                bool opens = c is '(' or '[' or '{', closes = c is ')' or ']' or '}';
                if (!opens && !closes)
                    continue;

                Add(spans, first, offset, line, runStart, i, kind);
                if (opens)
                {
                    AddTrimmed(spans, first, offset, i, i + 1, BracketAt(depth++));
                }
                else
                {
                    depth = Math.Max(0, depth - 1);
                    AddTrimmed(spans, first, offset, i, i + 1, BracketAt(depth));
                }

                runStart = i + 1;
            }

            Add(spans, first, offset, line, runStart, to, kind);
        }

    }

    private static SyntaxKind BracketAt(int depth) => (depth % 3) switch
    {
        0 => SyntaxKind.Bracket1,
        1 => SyntaxKind.Bracket2,
        _ => SyntaxKind.Bracket3
    };

    // Helper method to put a stretch of a line in as one kind, less the whitespace at its ends, joined onto the span
    // before it when that is the same kind
    private static void Add(List<SyntaxSpan> spans, int first, int offset, ReadOnlySpan<char> line, int from, int to, SyntaxKind kind)
    {
        while (from < to && char.IsWhiteSpace(line[from])) from++;
        while (to > from && char.IsWhiteSpace(line[to - 1])) to--;
        if (to <= from)
            return;

        AddTrimmed(spans, first, offset, from, to, kind);
    }

    private static void AddTrimmed(List<SyntaxSpan> spans, int first, int offset, int from, int to, SyntaxKind kind)
    {
        from += offset;
        to += offset;
        if (spans.Count > first && spans[^1] is { } last && last.Kind == kind && kind is not (SyntaxKind.Bracket1 or SyntaxKind.Bracket2 or SyntaxKind.Bracket3))
        {
            spans[^1] = last with { Length = to - last.Start };
            return;
        }

        spans.Add(new SyntaxSpan(from, to - from, kind));
    }
}
