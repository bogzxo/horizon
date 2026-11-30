using Horizon.UI.Components;

namespace Horizon.Tests.Terminal;

public sealed class TerminalActivityTests
{
    [Fact]
    public void Offscreen_sampling_takes_the_shells_queued_command_start_and_end_in_order()
    {
        using var dawn = new TerminalView();
        using var dusk = new TerminalView();
        Assert.False(dawn.SampleForegroundJob(offscreen: true));

        dawn.Arrived("\u001b]133;A\a$ \u001b]133;B\asleep 10\r\n\u001b]133;C\a"u8.ToArray());
        dusk.Arrived("\u001b]133;A\a$ \u001b]133;B\amake\r\n\u001b]133;C\a"u8.ToArray());
        Assert.True(dawn.SampleForegroundJob(offscreen: true));
        Assert.True(dusk.SampleForegroundJob(offscreen: true));

        dawn.Arrived("\u001b]133;D;0\a"u8.ToArray());
        Assert.False(dawn.SampleForegroundJob(offscreen: true));
        Assert.True(dusk.SampleForegroundJob(offscreen: true));

        dusk.Arrived("done\r\n\u001b]133;D;0\a"u8.ToArray());
        Assert.False(dusk.SampleForegroundJob(offscreen: true));
        Assert.Contains("done", dusk.Screen.Text());
    }
}
