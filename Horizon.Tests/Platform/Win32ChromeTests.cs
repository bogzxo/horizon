using System.Drawing;
using System.Numerics;

using Horizon.Core;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

public sealed class Win32ChromeTests
{
    [Theory]
    [InlineData(1)]
    [InlineData(1.5f)]
    public void The_title_bar_reserves_controls_and_gives_empty_space_to_the_caption(float scale)
    {
        var bar = new RectangleF(0, 0, 800 * scale, 34 * scale);
        var menu = new RectangleF(28 * scale, 0, 246 * scale, 34 * scale);
        var maximize = new RectangleF(710 * scale, 0, 44 * scale, 34 * scale);
        RectangleF[] holes = [menu, maximize];

        int Hit(int x, int y, WindowEdges edge = WindowEdges.None)
        {
            var at = new Vector2(x * scale, y * scale);
            return DesktopWindow.ChromeHitTest(edge, maximize.Contains(at.X, at.Y), DesktopWindow.OnBar(bar, holes, at));
        }

        Assert.Equal(2, Hit(400, 12));
        Assert.Equal(1, Hit(60, 12));
        Assert.Equal(9, Hit(730, 12));
        Assert.Equal(1, Hit(400, 80));
        Assert.Equal(12, Hit(400, 1, WindowEdges.Top));
        Assert.Equal(9, Hit(730, 1, WindowEdges.Top));
    }

    [Theory]
    [InlineData(8)]
    [InlineData(12)]
    public void The_inset_leaves_native_resize_strips_outside_the_sides_and_bottom(int strip)
    {
        Rectangle outer = Rectangle.FromLTRB(-1400, -300, -200, 500);
        Rectangle standard = Rectangle.FromLTRB(outer.Left + strip, outer.Top + strip + 34, outer.Right - strip, outer.Bottom - strip);
        Rectangle client = DesktopWindow.InsetClient(outer, standard);
        Assert.Equal(Rectangle.FromLTRB(standard.Left, outer.Top, standard.Right, standard.Bottom), client);

        int Hit(int x, int y)
        {
            var clientPoint = new Point(x - client.X, y - client.Y);
            WindowEdges edges = DesktopWindow.InsetEdges(outer, new Point(x, y), clientPoint, client.Width, client.Height, strip);
            return DesktopWindow.ChromeHitTest(edges, false, false);
        }

        Assert.Equal(10, Hit(outer.Left, outer.Top + 100));
        Assert.Equal(12, Hit(outer.Left + 400, outer.Top + 1));
        Assert.Equal(17, Hit(outer.Right - 1, outer.Bottom - 1));
        Assert.Equal(1, Hit(client.Right - 1, client.Bottom - 1));
        Assert.Equal(1, Hit(outer.Right + 1, outer.Bottom - 1));
    }

    [Fact]
    public void A_frame_border_is_encoded_in_COLORREF_channel_order()
    {
        Assert.Equal(0x00FF8000u, DesktopWindow.EncodeBorder((-2, .5f, 2)));
    }

    [Fact]
    public void Key_menu_command_only_forwards_Alt_Space_and_leaves_F10_suppressed()
    {
        const nint SC_KEYMENU = 0xF100, VK_SPACE = 0x20, SC_MINIMIZE = 0xF020;

        Assert.True(DesktopWindow.ShouldForwardKeyMenu(SC_KEYMENU, VK_SPACE));
        Assert.True(DesktopWindow.ShouldForwardKeyMenu(SC_KEYMENU | 0x0002, VK_SPACE));
        Assert.False(DesktopWindow.ShouldForwardKeyMenu(SC_KEYMENU, 0)); // F10 and bare Alt
        Assert.False(DesktopWindow.ShouldForwardKeyMenu(SC_KEYMENU, 'f'));
        Assert.False(DesktopWindow.ShouldForwardKeyMenu(SC_MINIMIZE, VK_SPACE));
    }
}
