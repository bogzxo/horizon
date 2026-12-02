using System.Drawing;

using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

public sealed class MaximisedBoundsTests
{
    // Two screens side by side as one machine has them, in physical pixels: a 4K one at 150% on the left of the main one,
    // a 1080p at 100%, each with its taskbar's room taken off the bottom, and a third above the main one
    private static readonly (Rectangle Monitor, Rectangle Work)[] Screens =
    [
        (Rectangle.FromLTRB(-3840, -248, 0, 1912), Rectangle.FromLTRB(-3840, -248, 0, 1840)),
        (Rectangle.FromLTRB(0, 0, 1920, 1080), Rectangle.FromLTRB(0, 0, 1920, 1032)),
        (Rectangle.FromLTRB(0, -1440, 2560, 0), Rectangle.FromLTRB(0, -1440, 2560, 0))
    ];

    [Theory]
    // What Windows makes a window maximised on each: its work area grown by the sizing frame, 12 px at 150%, 8 at 100%
    [InlineData(-3852, -260, 12, 1852, 0)]
    [InlineData(-8, -8, 1928, 1040, 1)]
    [InlineData(-8, -1448, 2568, 8, 2)]
    public void A_maximised_window_shows_its_screens_work_area_and_nothing_on_the_next(int left, int top, int right, int bottom, int screen)
    {
        Rectangle window = Rectangle.FromLTRB(left, top, right, bottom);
        Rectangle work = DesktopWindow.WorkAreaFor(window, Screens);
        Assert.Equal(Screens[screen].Work, work);

        Rectangle region = DesktopWindow.MaximisedRegion(window, work);
        Assert.False(region.IsEmpty);
        Rectangle shown = region with { X = region.X + window.Left, Y = region.Y + window.Top };
        Assert.Equal(Screens[screen].Work, shown);

        // Not a pixel of what's shown on any other screen
        for (int i = 0; i < Screens.Length; i++)
        {
            // Touching along an edge is no overlap, Intersect hands that back as a rectangle with no width or height
            if (i != screen && Rectangle.Intersect(shown, Screens[i].Monitor) is var overlap)
                Assert.True(overlap.Width <= 0 || overlap.Height <= 0, $"overlaps screen {i}");
        }
    }

    [Fact]
    public void No_region_for_a_window_already_inside_its_work_area_or_off_it()
    {
        Assert.True(DesktopWindow.MaximisedRegion(Rectangle.FromLTRB(0, 0, 1920, 1032), Screens[1].Work).IsEmpty);
        Assert.True(DesktopWindow.MaximisedRegion(Rectangle.FromLTRB(5000, 0, 6000, 500), Screens[1].Work).IsEmpty);
    }

    [Fact]
    public void The_screen_is_the_one_with_most_of_the_window_or_the_nearest_with_none()
    {
        Assert.Equal(Screens[1].Work, DesktopWindow.WorkAreaFor(Rectangle.FromLTRB(-100, 100, 900, 700), Screens));
        // Just below the main screen, off all of them: the main one is nearest (the 4K one reaches lower, but far to the left)
        Assert.Equal(Screens[1].Work, DesktopWindow.WorkAreaFor(Rectangle.FromLTRB(500, 1100, 800, 1200), Screens));
    }
}
