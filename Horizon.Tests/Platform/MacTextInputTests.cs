using System.Numerics;

using Horizon.Platform;
using Horizon.UI.Components;
using Horizon.UI.Scripting;

namespace Horizon.Tests.Platform;

public class MacTextInputTests
{
    [Fact]
    public void Substring_uses_absolute_utf16_offsets_and_keeps_surrogate_pairs_together()
    {
        var state = new TextInputState(100, "a🙂b", new TextInputRange(101, 2));

        Assert.Equal("🙂", state.Substring(new TextInputRange(102, 1), out var actual));
        Assert.Equal(new TextInputRange(101, 2), actual);
        Assert.Equal(new TextInputRange(101, 0), state.Clip(new TextInputRange(102, 0)));
        Assert.Equal("a", state.Substring(new TextInputRange(97, 4), out actual));
        Assert.Equal(new TextInputRange(100, 1), actual);
        Assert.Null(state.Substring(new TextInputRange(99, 0), out actual));
        Assert.Equal(TextInputRange.None, actual);
    }

    [Fact]
    public void Marked_text_covers_the_target_without_mutating_the_document()
    {
        var original = new TextInputState(5, "a🙂word", new TextInputRange(8, 4));
        var marked = original.WithMark("にほん", new TextInputRange(1, 2), TextInputRange.None);

        Assert.Equal("a🙂word", marked.Committed);
        Assert.Equal("a🙂にほん", marked.Text);
        Assert.Equal(new TextInputRange(8, 3), marked.MarkedRange);
        Assert.Equal(new TextInputRange(9, 2), marked.Selection);
        Assert.Equal("にほん", marked.Substring(marked.MarkedRange, out _));

        var partial = marked.WithMark("本", new TextInputRange(1, 0), new TextInputRange(1, 2));
        Assert.Equal("a🙂に本", partial.Text);
        Assert.Equal(new TextInputRange(10, 0), partial.Selection);
        Assert.True(partial.TryCommit("日本", TextInputRange.None, out var target, out string inserted));
        Assert.Equal(original.Selection, target);
        Assert.Equal("日本", inserted);
        Assert.Equal(original.Text, partial.WithMark("", default, TextInputRange.None).Text);
    }

    [Fact]
    public void Correction_replaces_a_utf16_range_and_preserves_untouched_marked_characters()
    {
        var original = new TextInputState(5, "a🙂old end", new TextInputRange(8, 3));
        var marked = original.WithMark("abcde", new TextInputRange(1, 2), TextInputRange.None);

        Assert.True(marked.TryCommit("X", new TextInputRange(9, 2), out var target, out string inserted));
        Assert.Equal(new TextInputRange(8, 3), target);
        Assert.Equal("aXde", inserted);
        Assert.True(marked.TryCommit("!", new TextInputRange(13, 4), out target, out inserted));
        Assert.Equal(new TextInputRange(11, 4), target);
        Assert.Equal("!", inserted);
        Assert.False(marked.TryCommit("outside", new TextInputRange(0, 6), out _, out _));

        Assert.True(original.TryCommit("★", new TextInputRange(7, 1), out target, out inserted));
        Assert.Equal(new TextInputRange(6, 2), target);
        Assert.Equal("★", inserted);
    }

    [Fact]
    public void First_rectangle_reports_the_first_visual_line_and_hit_tests_window_points()
    {
        var state = new TextInputState(10, "a🙂bc", new TextInputRange(15, 0));
        var context = new TextInputContext(new object(), state, new TextInputRect(22, 35, 1, 12), [
            new TextInputLine(10, 20, 12, [8, 14, 22, 30]),
            new TextInputLine(13, 35, 12, [8, 15, 22])
        ], null, _ => { });

        Assert.Equal(new TextInputRect(14, 20, 16, 12), context.FirstRect(state, new TextInputRange(11, 4), out var actual));
        Assert.Equal(new TextInputRange(11, 2), actual);
        Assert.Equal(new TextInputRect(8, 35, 0, 12), context.FirstRect(state, new TextInputRange(13, 0), out _));
        Assert.Equal(new TextInputRect(22, 35, 0, 12), context.FirstRect(state, state.Selection, out _));
        Assert.Equal(11, context.CharacterIndex(state, new Vector2(24, 24)));
        Assert.Equal(14, context.CharacterIndex(state, new Vector2(17, 37)));
        Assert.Equal(-1, context.CharacterIndex(state, new Vector2(17, 60)));
    }

    [Fact]
    public void Candidate_geometry_follows_the_selected_clause_in_the_marked_line()
    {
        var state = new TextInputState(3, "hello", new TextInputRange(5, 2))
            .WithMark("abc", new TextInputRange(1, 2), TextInputRange.None);
        var context = new TextInputContext(new object(), state, new TextInputRect(15, 20, 1, 12), [],
            new TextInputLine(5, 20, 12, [15, 21, 27, 33]), _ => { });

        Assert.Equal(new TextInputRect(21, 20, 12, 12), context.FirstRect(state, state.Selection, out var actual));
        Assert.Equal(new TextInputRange(6, 2), actual);
        Assert.Equal(7, context.CharacterIndex(state, new Vector2(28, 25)));
    }

    [Fact]
    public void A_service_reads_and_replaces_the_committed_selection()
    {
        var state = new TextInputState(4, " see 🙂", new TextInputRange(9, 2))
            .WithMark("marked", new TextInputRange(1, 2), TextInputRange.None);
        TextInputEdit? sent = null;
        var context = new TextInputContext(new object(), state, default, [], null, edit => sent = edit);

        Assert.Equal("🙂", context.SelectedText);
        context.ReplaceSelection("world");
        Assert.Equal(new TextInputRange(9, 2), sent!.Replacement);
        Assert.Equal("world", sent.Text);
        Assert.Same(state, sent.Expected);
    }

    [Theory]
    [InlineData(0, 1, false)]
    [InlineData(0, 13, true)]
    [InlineData(1, 5, true)]
    public void Code_editor_identifies_prose_by_the_syntax_at_the_requested_position(int line, int column, bool prose)
    {
        var editor = new CodeEditor("let name = \"hello world\"\n// A comment\n")
        {
            Highlighter = HidlHighlighter.Instance
        };
        typeof(CodeEditor).GetMethod("Recolour", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.Invoke(editor, null);
        Assert.Equal(prose, editor.IsProseAt(new UITextPosition(line, column)));
    }

    [Fact]
    public void Plain_text_and_markdown_are_prose()
    {
        var plain = new CodeEditor("a word") { Highlighter = null };
        var markdown = new CodeEditor("# A heading") { Highlighter = CodeLanguages.ForFile("readme.md") };
        Assert.True(plain.IsProseAt(new UITextPosition(0, 3)));
        Assert.True(markdown.IsProseAt(new UITextPosition(0, 3)));
    }
}
