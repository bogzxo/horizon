using System.Numerics;
using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

[Collection("UI focus restoration")]
public class CodeEditorCompletionSelectionTests
{
    [Fact]
    public void NativeReplacementAndSelectionPreserveSuffixAndUndoAsOneEdit()
    {
        using var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        var editor = compositor.CreateModule().AddComponent(new CodeEditor("box.ca + other"));
        editor.Document.MoveTo(new(0, 6));
        int version = editor.Document.Version;
        editor.CompletionSource = _ => new(4, [new("call", Insert: "call(arg)", ExpectedVersion: version,
            ReplacementStart: new(0, 4), ReplacementEnd: new(0, 6), SelectionStart: 5, SelectionLength: 3)]);
        editor.Complete();
        editor.AcceptCompletion();
        Assert.Equal("box.call(arg) + other", editor.Text);
        Assert.Equal("arg", editor.Document.SelectedText);
        editor.Document.Undo();
        Assert.Equal("box.ca + other", editor.Text);
    }

    [Fact]
    public void SelectionFollowsAdditionalImportsAndNormalizedLineEndings()
    {
        var document = new UITextDocument { Text = "ca + other" };
        document.MoveTo(new(0, 2));
        Assert.True(document.ApplyCompletion(new(new(0, 0), new(0, 2), "call(\r\narg)"),
            [new(new(0, 0), new(0, 0), "import\n")], selectionStart: 7, selectionLength: 3));
        Assert.Equal("import\ncall(\narg) + other", document.Text);
        Assert.Equal("arg", document.SelectedText);
        document.Undo();
        Assert.Equal("ca + other", document.Text);
    }

    [Fact]
    public void ACompletionCannotBeAcceptedAfterItsExternalContextRetires()
    {
        bool current = true;
        using var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        var editor = compositor.CreateModule().AddComponent(new CodeEditor("va"));
        editor.Document.MoveTo(new(0, 2));
        editor.CompletionSource = _ => new(0, [new("value")]);
        editor.CompletionAvailable = () => current;
        editor.Complete();
        Assert.True(editor.CompletionOpen);
        current = false;
        editor.AcceptCompletion();
        Assert.Equal("va", editor.Text);
        Assert.False(editor.CompletionOpen);
    }

    [Fact]
    public void CompletionPopupClampsHorizontallyInsideModuleFrameRightEdge()
    {
        var skin = new UISkin(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));
        using var compositor = new UICompositor(new Camera2D(new Vector2(800, 600)));
        var module = compositor.CreateModule();
        var editor = module.AddComponent(new CodeEditor("prefix_very_long_word")
        {
            Anchor = Origin.TopRight,
            Size = new Vector2(220.0f, 160.0f)
        });

        module.Layout(UIRect.FromCenter(Vector2.Zero, new Vector2(800.0f, 600.0f)), skin);
        var draw = new UIDrawList();
        draw.Begin(skin, 1, 1.0f / 60.0f, 1.0f / 60.0f);
        module.Paint(draw);
        draw.End();

        editor.Document.MoveTo(new(0, editor.Text.Length));
        editor.CompletionSource = _ => new(0, [new UICompletion("prefix_very_long_word_completion_identifier_name", "long detail text", Kind: "method")]);
        editor.Complete();
        Assert.True(editor.CompletionOpen);

        UIRect popup = editor.CompletionBounds();
        Assert.False(popup.IsEmpty);
        Assert.True(popup.Max.X <= module.Frame.Max.X - 6.0f + 0.01f, $"Popup overflowed right edge: {popup.Max.X} > {module.Frame.Max.X - 6.0f}");
        Assert.True(popup.Min.X >= module.Frame.Min.X + 6.0f - 0.01f, $"Popup overflowed left edge: {popup.Min.X} < {module.Frame.Min.X + 6.0f}");
    }
}
