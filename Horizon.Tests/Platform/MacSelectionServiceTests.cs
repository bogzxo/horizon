using System.Reflection;

using Horizon.Platform;
using Horizon.Platform.Desktop;
using Horizon.UI.Components;

namespace Horizon.Tests.Platform;

public class MacSelectionServiceTests
{
    [Theory]
    [InlineData(MacSelectionService.PlainText, null, true)]
    [InlineData(MacSelectionService.PlainText, "", true)]
    [InlineData(MacSelectionService.LegacyPlainText, MacSelectionService.PlainText, true)]
    [InlineData(MacSelectionService.PlainText, MacSelectionService.LegacyPlainText, true)]
    [InlineData(MacSelectionService.PlainText, "public.rtf", false)]
    [InlineData("public.rtf", MacSelectionService.PlainText, false)]
    [InlineData(null, MacSelectionService.PlainText, false)]
    public void Only_plain_text_selection_services_are_valid(string? send, string? receive, bool valid)
    {
        var selection = new TextInputState(0, "word", new TextInputRange(0, 4));
        var caret = new TextInputState(0, "word", new TextInputRange(0, 0));
        Assert.Equal(valid, MacSelectionService.CanRequest(Context(new object(), selection, _ => { }), send, receive));
        Assert.False(MacSelectionService.CanRequest(Context(new object(), caret, _ => { }), send, receive));
        Assert.False(MacSelectionService.CanRequest(null, send, receive));
    }

    [Theory]
    [InlineData(false, "prefix WORD word suffix")]
    [InlineData(true, "prefix word word suffix")]
    public void Reply_queues_the_sent_snapshot_and_the_editor_rejects_a_moved_selection(bool stale, string expected)
    {
        var editor = new CodeEditor("prefix word word suffix");
        editor.Document.Select(new UITextPosition(0, 7), new UITextPosition(0, 11));
        var committed = new TextInputState(0, editor.Text, new TextInputRange(7, 4));
        var state = committed.WithMark("preedit", default, TextInputRange.None);
        var edits = new Queue<TextInputEdit>();
        var service = new MacSelectionService();
        var board = new FakePasteboard("test");
        Assert.True(service.Write(Context(editor, state, edits.Enqueue), board.Name, board.Write));
        Assert.Equal("word", board.Read());
        Assert.Empty(edits);

        if (stale)
            editor.Document.Select(new UITextPosition(0, 12), new UITextPosition(0, 16));
        board.Write("WORD");
        Assert.True(service.Read(board.Name, board.Read));
        Assert.False(service.Read(board.Name, board.Read));

        var edit = Assert.Single(edits);
        Assert.Same(state, edit.Expected);
        Assert.Equal(new TextInputRange(7, 4), edit.Replacement);
        Assert.Equal("prefix word word suffix", editor.Text);

        // Apply the queued edit through the same selection guard used by the UI thread.
        typeof(CodeEditor).GetMethod("ApplyTextInput", BindingFlags.Instance | BindingFlags.NonPublic)!
            .Invoke(editor, [edit]);
        Assert.Equal(expected, editor.Text);
    }

    [Fact]
    public void An_unrelated_pasteboard_cannot_consume_the_snapshot_and_empty_text_is_a_valid_reply()
    {
        var state = new TextInputState(0, "word", new TextInputRange(0, 4));
        var edits = new List<TextInputEdit>();
        var service = new MacSelectionService();
        var board = new FakePasteboard("request");
        var unrelated = new FakePasteboard("unrelated");
        unrelated.Write("other");

        Assert.True(service.Write(Context(new object(), state, edits.Add), board.Name, board.Write));
        Assert.False(service.Read(unrelated.Name, unrelated.Read));
        Assert.Empty(edits);
        board.Write("");
        Assert.True(service.Read(board.Name, board.Read));
        Assert.Equal("", Assert.Single(edits).Text);
    }

    private static TextInputContext Context(object owner, TextInputState state, Action<TextInputEdit> edit) =>
        new(owner, state, default, [], null, edit);

    private sealed class FakePasteboard(string name)
    {
        private string? text;
        internal string Name { get; } = name;
        internal string? Read() => text;
        internal bool Write(string value)
        {
            text = value;
            return true;
        }
    }
}
