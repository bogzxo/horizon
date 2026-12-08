using System.Numerics;

using Horizon.Engine;
using Horizon.UI;
using Horizon.UI.Components;
using Horizon.UI.Drawing;
using Horizon.UI.Skinning;

namespace Horizon.Tests.UI;

[Collection("UI focus restoration")]
public class TreeViewportTests
{
    [Fact]
    public void Rebuilt_selection_can_be_restored_without_revealing_it()
    {
        var tree = new TreeView { Items = [new("a"), new("b")] };
        tree.Selected = tree.Items[0];
        tree.ScrollOffset = 240;
        tree.Items = [new("a"), new("b")];
        tree.SelectMany([tree.Items[0]]);
        tree.ScrollOffset = 240;
        Assert.Equal(240, tree.ScrollOffset);
        Assert.Same(tree.Items[0], tree.Selected);
        tree.ScrollOffset = float.NaN;
        Assert.Equal(0, tree.ScrollOffset);
    }

    [Fact]
    public void Row_showing_inline_actions_re_ellipsizes_to_actions_left_instead_of_chopping_ellipsis()
    {
        var font = new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf");
        var skin = new UISkin(font);
        using var compositor = new UICompositor(new Camera2D(new Vector2(220, 120)));
        var module = compositor.CreateModule();
        var item = new UITreeItem("prefix-very-long-ANTIGRAVITY-search-result-text")
        {
            Actions = [new UITreeAction("close", "Remove", () => { }), new UITreeAction("search", "Open", () => { })]
        };
        var tree = module.AddComponent(new TreeView
        {
            Size = new Vector2(220.0f, 120.0f),
            RowHeight = 22.0f,
            TakesKeys = true,
            Items = [item]
        });

        UIRect screen = UIRect.FromCenter(Vector2.Zero, new Vector2(220.0f, 120.0f));
        void Render(int frame)
        {
            module.Layout(screen, skin);
            var draw = new UIDrawList();
            draw.Begin(skin, frame, 1.0f / 60.0f, frame / 60.0f);
            module.Paint(draw);
            draw.End();
        }

        Render(1);
        int withoutActionsCut = item.fittedCutLength;
        float withoutActionsRoom = item.fittedRoom;
        Assert.True(withoutActionsCut > 0);
        Assert.EndsWith("...", item.fitted, StringComparison.Ordinal);

        // Selecting and focusing the tree displays the row's inline actions; text must refit to ActionsLeft
        tree.Selected = item;
        tree.Focus();
        Render(2);

        Assert.True(item.fittedRoom < withoutActionsRoom);
        Assert.True(item.fittedCutLength >= 0 && item.fittedCutLength < withoutActionsCut);
        Assert.EndsWith("...", item.fitted, StringComparison.Ordinal);
        Assert.True(font.Measure(item.fitted, item.fittedScale, markup: false).X <= item.fittedRoom + 0.01f);
    }

    [Fact]
    public void Layout_overlay_dimensions_separator_falls_back_to_ascii_x_when_font_lacks_times_glyph()
    {
        string dir = Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono");
        var asciiOnly = new UIFont(dir, "cascadia_mono.ttf", characters: [(32, 126)]);
        var latin1 = new UIFont(dir, "cascadia_mono.ttf", characters: [(32, 126), (160, 255)]);

        Assert.False(asciiOnly.HasGlyph('\u00d7'));
        Assert.Equal('x', UILayoutOverlay.DimensionsSeparator(asciiOnly));

        Assert.True(latin1.HasGlyph('\u00d7'));
        Assert.Equal('\u00d7', UILayoutOverlay.DimensionsSeparator(latin1));
    }

    [Fact]
    public void TreeView_chevron_toggles_on_every_rapid_stationary_click_without_mouse_move()
    {
        var font = new UIFont(Path.Combine(AppContext.BaseDirectory, "Assets", "fonts", "cascadia_mono"), "cascadia_mono.ttf");
        var skin = new UISkin(font);
        using var compositor = new UICompositor(new Camera2D(new Vector2(280, 200)));
        typeof(UICompositor).GetField("skin", System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic)!.SetValue(compositor, skin);
        var module = compositor.CreateModule();
        var parent = new UITreeItem("MainMenuScene") { Expanded = true, Children = [new UITreeItem("Camera2D"), new UITreeItem("PhysicsWorld")] };
        int activated = 0;
        var tree = module.AddComponent(new TreeView
        {
            Size = new Vector2(280.0f, 200.0f),
            RowHeight = 22.0f,
            ToggleOnClick = false,
            Items = [parent],
            OnActivated = _ => activated++
        });

        UIRect screen = UIRect.FromCenter(Vector2.Zero, new Vector2(280.0f, 200.0f));
        module.Layout(screen, skin);

        // Top row chevron sits at Bounds.Min.X + 8 (LEFT_PAD) and vertically inside the first row near Bounds.Max.Y.
        var chevronPoint = new Vector2(tree.Bounds.Min.X + 12.0f, tree.Bounds.Max.Y - 11.0f);

        // Four rapid clicks at the exact same point with zero pointer movement and zero Update(dt) ticks:
        bool[] expected = [false, true, false, true];
        for (int i = 0; i < expected.Length; i++)
        {
            tree.OnPointerDown(chevronPoint);
            tree.OnPointerUp(chevronPoint);
            Assert.Equal(expected[i], parent.Expanded);
        }

        Assert.Equal(0, activated);
    }
}
