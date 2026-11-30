using System.Runtime.Versioning;
using System.Xml.Linq;

using Horizon.Platform;
using Horizon.Platform.Desktop;

namespace Horizon.Tests.Platform;

[SupportedOSPlatform("windows")]
public sealed class Win32ShellTests
{
    [Fact]
    public void Toast_xml_keeps_text_and_actions_and_removes_invalid_controls()
    {
        var request = new PlatformNotificationRequest("job & 漢", "<Build>", "\"Build & test\"", "Done 😀\u0001",
            PrimaryActionTitle: "Open & show", SecondaryActionTitle: "Dismiss", Group: "project",
            Urgency: NotificationUrgency.TimeSensitive, Sound: false);

        XElement toast = XElement.Parse(Win32Toast.BuildXml(request, supportsUrgent: true, forceSilent: false));
        Assert.Equal("urgent", (string?)toast.Attribute("scenario"));
        Assert.Equal(new[] { "<Build>", "\"Build & test\"", "Done 😀" }, toast.Descendants("text").Select(element => element.Value));
        XElement[] actions = toast.Descendants("action").ToArray();
        Assert.Equal(new[] { "Open & show", "Dismiss" }, actions.Select(action => (string?)action.Attribute("content")));
        Assert.Equal(new PlatformNotificationAction(request.Id, "primary"),
            Win32Toast.DecodeAction((string)actions[0].Attribute("arguments")!));
        Assert.Equal(new PlatformNotificationAction(request.Id, "secondary"),
            Win32Toast.DecodeAction((string)actions[1].Attribute("arguments")!));
        Assert.Equal(new PlatformNotificationAction(request.Id, "default"),
            Win32Toast.DecodeAction((string)toast.Attribute("launch")!));
        Assert.Equal("true", (string?)toast.Element("audio")?.Attribute("silent"));
    }

    [Fact]
    public void Toast_xml_downgrades_urgency_and_silences_audio_in_quiet_mode()
    {
        var request = new PlatformNotificationRequest("job", "Build", "", "", TimeSensitive: true);
        XElement toast = XElement.Parse(Win32Toast.BuildXml(request, supportsUrgent: false, forceSilent: true));
        Assert.Null(toast.Attribute("scenario"));
        Assert.Null(toast.Element("actions"));
        Assert.Equal("true", (string?)toast.Element("audio")?.Attribute("silent"));
    }

    [Theory]
    [InlineData("primary", "workspace:#123?x=%20&path=東京")]
    [InlineData("secondary", "another id")]
    [InlineData("default", "x:y")]
    public void Toast_action_arguments_round_trip(string action, string id)
    {
        Assert.Equal(new PlatformNotificationAction(id, action), Win32Toast.DecodeAction(Win32Toast.EncodeAction(id, action)));
        Assert.Null(Win32Toast.DecodeAction("unknown:" + id));
    }

    [Fact]
    public void Toast_tags_and_groups_fit_the_shell_limit()
    {
        Assert.Equal("w3-tests", Win32Toast.ShellKey("w3-tests"));
        const string workspace = "C:\\a workspace with a long location";
        Assert.Equal(16, Win32Toast.ShellKey(workspace).Length);
        Assert.Equal(Win32Toast.ShellKey(workspace), Win32Toast.ShellKey(workspace));
        Assert.NotEqual(Win32Toast.ShellKey(workspace), Win32Toast.ShellKey(workspace + "2"));
    }

    [Theory]
    [InlineData(AttentionProgress.None, 0, 0)]
    [InlineData(AttentionProgress.Indeterminate, 1, 0)]
    [InlineData(AttentionProgress.Normal, 2, 6500)]
    [InlineData(AttentionProgress.Error, 4, 6500)]
    [InlineData(AttentionProgress.Paused, 8, 6500)]
    public void Taskbar_progress_maps_to_the_shell_flags_and_units(AttentionProgress state, uint flags, ulong value)
    {
        Assert.Equal(flags, Win32Taskbar.ProgressFlag(state));
        Assert.Equal(value, Win32Taskbar.ProgressValue(state, 0.65));
    }

    [Fact]
    public void Taskbar_badge_has_clear_corners_and_opaque_number()
    {
        uint[] badge = Win32Taskbar.BadgePixels("12");
        Assert.Equal(16 * 16, badge.Length);
        Assert.Equal(0u, badge[0]);
        Assert.Equal(0u, badge[^1]);
        Assert.Contains(0xFFFFFFFF, badge);
        Assert.Contains(0xFFAC2638, badge);
        Assert.All(badge, pixel => Assert.True(pixel is 0 or 0xFFFFFFFF or 0xFFAC2638));
    }
}
