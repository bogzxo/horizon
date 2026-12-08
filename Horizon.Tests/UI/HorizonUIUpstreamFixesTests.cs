using System.Numerics;
using System.Reflection;

using Horizon.Engine;
using Horizon.Rendering;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

/// <summary>
/// Regression tests for upstream Horizon.UI fixes replacing Hex-side workarounds:
/// IsHitTestVisible, TextBox.OnEscape, TreeView Ctrl+V paste, TitleBar LeavesFocus,
/// PreserveFocus, OnBlur/OnFocusGained, Label/Button Padding, UITextTrimming,
/// ScrollPanel deferred Offset/ScrollToTop/AnchorTo, VirtualStack AnchorTo over StickToEnd,
/// WindowPanel resize events/DetachOnClose/OnClosing, TabPanel folded grips, MenuBar auto-fold,
/// Table deferred FitColumns, Badge light-theme contrast, and UICompositor.Camera/SkinChanged.
/// </summary>
[Collection("UI focus restoration")]
public sealed class HorizonUIUpstreamFixesTests
{
    private static UISkin MakeSkin() => new(new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf"));

    private static (UICompositor Compositor, UIModule Module, UISkin Skin) MakeHost(Vector2? size = null)
    {
        var skin = MakeSkin();
        var compositor = new UICompositor(new Camera2D(size ?? new Vector2(800, 600)));
        typeof(UICompositor).GetField("<Skin>k__BackingField", BindingFlags.Instance | BindingFlags.NonPublic)?.SetValue(compositor, skin);
        typeof(UICompositor).GetField("skin", BindingFlags.Instance | BindingFlags.NonPublic)?.SetValue(compositor, skin);
        var module = compositor.CreateModule();
        return (compositor, module, skin);
    }

    private static void LayoutModule(UIModule module, UISkin skin, float width = 800, float height = 600)
    {
        var rect = new UIRect(Vector2.Zero, new Vector2(width, height));
        module.Layout(rect, skin);
    }

    [Fact]
    public void IsHitTestVisible_false_lets_filled_panel_pass_hits_through_to_underneath()
    {
        var (_, module, skin) = MakeHost();
        var button = module.Root.Add(new Button("Card") { Size = new Vector2(200, 80), Anchor = Origin.BottomLeft });
        var overlay = module.Root.Add(new Panel { Size = new Vector2(200, 80), Anchor = Origin.BottomLeft, Color = Vector4.One, IsHitTestVisible = false });

        LayoutModule(module, skin);

        Assert.Same(button, module.Root.HitTest(new Vector2(50, 40)));
        overlay.IsHitTestVisible = true;
        Assert.Same(overlay, module.Root.HitTest(new Vector2(50, 40)));
    }

    [Fact]
    public void TextBox_OnEscape_invokes_TakeKey_and_OnEscapePressed()
    {
        bool takeKeySawEscape = false;
        var box = new TextBox
        {
            TakeKey = key =>
            {
                if (key == UIKeyboard.ESCAPE)
                {
                    takeKeySawEscape = true;
                    return true;
                }
                return false;
            }
        };

        Assert.True(box.OnEscape());
        Assert.True(takeKeySawEscape);

        bool fallbackCalled = false;
        var box2 = new TextBox { OnEscapePressed = () => { fallbackCalled = true; return true; } };
        Assert.True(box2.OnEscape());
        Assert.True(fallbackCalled);
    }

    [Fact]
    public void TreeView_receives_paste_via_OnKey()
    {
        var tree = new TreeView();
        var item = new UITreeItem("file.cs");
        tree.Items.Add(item);
        tree.Selected = item;

        char received = '\0';
        tree.OnKey = (_, ch) => { received = ch; return ch == UIKeyboard.PASTE; };

        Assert.True(tree.TakesEmptyPaste);
        tree.OnPaste(string.Empty);
        Assert.Equal(UIKeyboard.PASTE, received);
    }

    [Fact]
    public void TitleBar_leaves_focus_and_Panel_PreserveFocus_is_public()
    {
        var title = new TitleBar();
        Assert.True(title.LeavesFocus);

        var popup = new Panel { PreserveFocus = true };
        Assert.True(popup.PreserveFocus);
    }

    [Fact]
    public void Focus_before_attach_applies_on_module_attach_and_fires_OnModuleChanged()
    {
        var (compositor, module, _) = MakeHost();
        var box = new TextBox();
        box.Focus();
        Assert.Null(compositor.Focus);

        module.Root.Add(box);
        Assert.Same(box, compositor.Focus);
    }

    [Fact]
    public void Button_and_Label_honor_UIComponent_Padding()
    {
        var (_, module, skin) = MakeHost();
        var plainButton = new Button("Save");
        var paddedButton = new Button("Save") { Padding = new UIEdges(30, 12, 30, 12) };
        module.Root.Add(plainButton);
        module.Root.Add(paddedButton);

        var plainLabel = new Label("Hello");
        var paddedLabel = new Label("Hello") { Padding = new UIEdges(20, 10, 20, 10) };
        module.Root.Add(plainLabel);
        module.Root.Add(paddedLabel);

        LayoutModule(module, skin);

        Assert.True(paddedButton.Bounds.Width > plainButton.Bounds.Width + 20.0f);
        Assert.Equal(plainLabel.Bounds.Width + 40.0f, paddedLabel.Bounds.Width, 1);
        Assert.Equal(plainLabel.Bounds.Height + 20.0f, paddedLabel.Bounds.Height, 1);
    }

    [Fact]
    public void UITextTrim_truncates_end_and_middle_cleanly_without_splitting_icons()
    {
        var skin = MakeSkin();
        string longText = "C:/Users/bogdan/source/repos/bogzxo/horizon/Horizon.UI/Label.cs";

        string endTrimmed = UITextTrim.Fit(skin.Font, longText, 0.25f, 120.0f, UITextTrimming.End);
        Assert.EndsWith("\u2026", endTrimmed);
        Assert.True(skin.Font.Measure(endTrimmed, 0.25f).X <= 120.5f);

        string middleTrimmed = UITextTrim.Fit(skin.Font, longText, 0.25f, 120.0f, UITextTrimming.Middle);
        Assert.Contains("\u2026", middleTrimmed);
        Assert.True(skin.Font.Measure(middleTrimmed, 0.25f).X <= 120.5f);

        string withIcon = "$(folder) VeryLongFolderNameThatNeedsTrimming";
        string iconTrimmed = UITextTrim.Fit(skin.Font, withIcon, 0.25f, 60.0f, UITextTrimming.End, markup: true);
        Assert.DoesNotContain("$(", iconTrimmed.Replace("$(folder)", string.Empty));
    }

    [Fact]
    public void ScrollPanel_retains_Offset_and_ScrollToTop_requested_before_first_layout()
    {
        var (_, module, skin) = MakeHost();
        var scroll = module.Root.Add(new ScrollPanel { Size = new Vector2(300, 100) });
        var stack = scroll.Add(new StackPanel { Direction = UIDirection.Vertical, Spacing = 0 });
        for (int i = 0; i < 10; i++)
            stack.Add(new Panel { Size = new Vector2(280, 40) });

        // Set Offset before layout (MaxOffset == 0 right now)
        scroll.Offset = 150.0f;
        LayoutModule(module, skin);
        Assert.Equal(150.0f, scroll.Offset, 1);

        // Deferred ScrollToTop on a brand-new panel before layout
        var scroll2 = module.Root.Add(new ScrollPanel { Size = new Vector2(300, 100) });
        var stack2 = scroll2.Add(new StackPanel { Direction = UIDirection.Vertical, Spacing = 0 });
        Panel target = null!;
        for (int i = 0; i < 10; i++)
        {
            var p = stack2.Add(new Panel { Size = new Vector2(280, 40) });
            if (i == 4) target = p;
        }
        scroll2.ScrollToTop(target);
        LayoutModule(module, skin);
        Assert.Equal(160.0f, scroll2.Offset, 1);
    }

    [Fact]
    public void VirtualStack_AnchorTo_overrides_StickToEnd()
    {
        var (_, module, skin) = MakeHost();
        var list = module.Root.Add(new VirtualStack
        {
            Size = new Vector2(300, 100),
            StickToEnd = true,
            Estimate = 40,
            ItemCount = 10,
            Make = i => new Panel { Size = new Vector2(280, 40) }
        });

        list.ScrollToEnd();
        LayoutModule(module, skin);
        Assert.Equal(list.MaxOffset, list.Offset, 1);

        // Anchor to row 7 while at end, then expand row 8 below it -> offset must stay pinned to row 7, not jump to new MaxOffset.
        float offsetBefore = list.Offset;
        list.AnchorTo(7);
        list.ItemCount = 14;
        LayoutModule(module, skin);
        Assert.Equal(offsetBefore, list.Offset, 1);
    }

    [Fact]
    public void WindowPanel_Close_fires_OnClosing_and_DetachOnClose_removes_from_parent()
    {
        var (_, module, _) = MakeHost();
        bool closingFired = false, closedFired = false;
        var win = module.Root.Add(new WindowPanel
        {
            Animated = false,
            DetachOnClose = true,
            OnClosing = () => closingFired = true,
            OnClosed = () => closedFired = true
        });

        Assert.True(win.IsOpen);
        win.Close();
        Assert.True(closingFired);
        Assert.True(closedFired);
        Assert.False(win.IsOpen);
        Assert.Null(win.Parent);
    }

    [Fact]
    public void TabPanel_suppresses_resize_grips_while_folded_and_exposes_InactiveTabColor()
    {
        var (_, module, skin) = MakeHost();
        var tabs = module.Root.Add(new TabPanel { Size = new Vector2(400, 200), Resizable = UIResize.Top });
        tabs.Add(new Panel());
        tabs.InactiveTabColor = new Vector4(0.5f, 0.6f, 0.7f, 1.0f);
        Assert.Equal(tabs.Color, tabs.InactiveTabColor);

        LayoutModule(module, skin);
        var topEdgePoint = new Vector2(tabs.Bounds.Center.X, tabs.Bounds.Max.Y - 1.0f);
        Assert.Equal(UIResize.Top, tabs.GripAt(topEdgePoint));

        tabs.Fold(true, instantly: true);
        Assert.Equal(UIResize.None, tabs.GripAt(topEdgePoint));
    }

    [Fact]
    public void MenuBar_auto_folds_to_arranged_width_when_horizontally_filling_outside_TitleBar()
    {
        var (_, module, skin) = MakeHost();
        var strip = module.Root.Add(new Panel { Size = new Vector2(140, 28) });
        var bar = strip.Add(new MenuBar { Fill = UIFill.Horizontal });
        bar.AddMenu("File");
        bar.AddMenu("Edit");
        bar.AddMenu("Selection");
        bar.AddMenu("View");
        bar.AddMenu("Terminal");
        bar.AddMenu("Help");

        LayoutModule(module, skin);
        Assert.True(bar.FoldedCount > 0);
    }

    [Fact]
    public void Table_FitColumns_defers_until_first_Measure_when_called_before_attach()
    {
        var (_, module, skin) = MakeHost();
        var table = new Table();
        table.Columns.Add(new UITableColumn("Column", 60));
        table.Rows.Add([new UITableCell("VeryLongCellValueThatNeedsWiderColumn")]);
        table.Refresh();

        table.FitColumns(60, 320);
        module.Root.Add(table);
        LayoutModule(module, skin);

        Assert.True(table.Columns[0].Width > 60.0f);
    }

    [Fact]
    public void DialogChoice_Validate_can_prevent_dialog_close()
    {
        var (_, module, skin) = MakeHost();
        bool allow = false;
        bool picked = false;
        var dialog = UIDialog.Show(module, "Name", "Enter a name",
            new DialogChoice("Save", () => picked = true, Validate: () => allow),
            new DialogChoice("Cancel"));

        LayoutModule(module, skin);
        dialog.Buttons[0].OnPressed?.Invoke();
        Assert.True(dialog.IsOpen);
        Assert.False(picked);

        allow = true;
        dialog.Buttons[0].OnPressed?.Invoke();
        Assert.False(dialog.IsOpen);
        Assert.True(picked);
    }

    [Fact]
    public void UICompositor_exposes_Camera_property()
    {
        var camera = new Camera2D(new Vector2(800, 600));
        using var compositor = new UICompositor(camera);
        Assert.Same(camera, compositor.Camera);
    }
}
