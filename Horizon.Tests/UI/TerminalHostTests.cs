using Horizon.HIDL.Runtime;
using Horizon.UI;
using Horizon.UI.Components;

using Key = Horizon.Input.Key;

namespace Horizon.Tests.UI;

/// <summary>The terminal host's parts that need no window, the commands and their keys files, the settings kept whole, the files.</summary>
public class TerminalHostTests
{
    private static string Temp(string name) => Path.Combine(Path.GetTempPath(), $"terminal-host-test-{Guid.NewGuid():N}-{name}");

    [Fact]
    public void A_matching_terminal_uses_the_default_or_live_editor_palette_and_saves_the_choice()
    {
        Func<string?>? previous = TerminalSettings.MatchTheme;
        string? palette = null;
        int changes = 0;
        using var host = new TerminalHost(new TerminalPanel(), new TerminalHostOptions
        {
            DeferStartup = true,
            DiscoverProfiles = false,
            SettingsChanged = () => changes++
        });
        try
        {
            TerminalSettings.MatchTheme = null;
            host.Settings.Read(TerminalSettings.ReadObject("let settings = { theme: \"match\" };"));
            host.Start();
            Assert.Equal(TerminalSettings.UsualTheme, host.Settings.Theme);
            Assert.Equal("match", Assert.IsType<StringValue>(host.Settings.Get("theme")).Value);

            palette = "midnight";
            TerminalSettings.MatchTheme = () => palette;
            TerminalSettings.MatchThemeChanged();
            Assert.Equal(2, changes);
            Assert.Equal("midnight", host.Settings.Theme);
            Assert.Equal("match", Assert.IsType<StringValue>(TerminalSettings.ReadObject(host.Settings.Write())["theme"]).Value);

            TerminalSettings.MatchThemeChanged();
            Assert.Equal(2, changes);
            host.Settings.Theme = "light";
            host.ApplySettings();
            palette = "dark";
            TerminalSettings.MatchThemeChanged();
            Assert.Equal(3, changes);
            Assert.Equal("light", host.Settings.Theme);
            Assert.Contains("match", Assert.Single(new TerminalSettingsSource(host).Settings, row => row.Key == "theme").Choices!);
        }
        finally
        {
            TerminalSettings.MatchTheme = previous;
        }
    }

    [Fact]
    public void A_keys_file_wins_over_the_key_a_command_asks_for_whenever_it_is_registered()
    {
        string file = Temp("keys.hor");
        try
        {
            File.WriteAllText(file, "let keys = { new_tab: \"Ctrl+T\", split_right: \"\" };");
            var commands = new TerminalCommands();

            commands.Register("split_right", "Split right", () => { }, "Ctrl+Shift+D");
            commands.LoadKeys(file);
            commands.Register("new_tab", "New tab", () => { }, "Ctrl+Shift+T");

            Assert.Equal("Ctrl+T", commands.KeyOf("new_tab"));
            Assert.Equal(string.Empty, commands.KeyOf("split_right"));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void A_later_keys_file_goes_over_an_earlier_one()
    {
        string first = Temp("a.hor"), second = Temp("b.hor");
        try
        {
            File.WriteAllText(first, "let keys = { palette: \"Ctrl+Shift+P\", copy: \"Ctrl+Shift+C\" };");
            File.WriteAllText(second, "let keys = { palette: \"F1\" };");
            var commands = new TerminalCommands();
            commands.Register("palette", "Palette", () => { });
            commands.Register("copy", "Copy", () => { });
            commands.LoadKeys(first, second, Temp("missing.hor"));

            Assert.Equal("F1", commands.KeyOf("palette"));
            Assert.Equal("Ctrl+Shift+C", commands.KeyOf("copy"));
        }
        finally
        {
            File.Delete(first);
            File.Delete(second);
        }
    }

    [Fact]
    public void A_press_finds_its_command_and_an_owner_takes_its_commands_away()
    {
        var commands = new TerminalCommands();
        object plugin = new();
        int ran = 0;
        commands.Register("one", "One", () => ran++, "Ctrl+Shift+1", plugin);
        commands.Register("two", "Two", () => { }, "Ctrl+Shift+2");

        Assert.Equal("one", commands.Match(TerminalHostingTests.Press(Key.Number1, true, true, false))?.Name);
        Assert.Null(commands.Match(TerminalHostingTests.Press(Key.Number1, true, false, false)));

        commands.Find("one")!.Run();
        Assert.Equal(1, ran);

        commands.Unregister(plugin);
        Assert.False(commands.Contains("one"));
        Assert.True(commands.Contains("two"));
        Assert.Null(commands.Match(TerminalHostingTests.Press(Key.Number1, true, true, false)));
    }

    [Fact]
    public void A_keys_file_is_written_so_that_it_reads_back()
    {
        string text = TerminalCommands.WriteKeys([("new_tab", "Ctrl+Shift+T"), ("quit", "")], "about\nthe file");
        Assert.Equal([("new_tab", "Ctrl+Shift+T"), ("quit", "")], TerminalCommands.ReadKeysText(text));
        Assert.StartsWith("// about\n// the file", text.ReplaceLineEndings("\n"));
    }

    [Fact]
    public void A_plus_can_be_the_key()
    {
        Assert.Equal("Ctrl+Shift+=", TerminalShortcut.Tidy("Ctrl+Shift++"));
        Assert.Contains("PgUp", TerminalShortcut.KeyNames());
    }

    [Fact]
    public void Settings_keep_what_they_dont_know_and_write_it_back()
    {
        string file = Temp("settings.hor");
        try
        {
            File.WriteAllText(file, "let settings = { theme: \"slate\", my_plugin_colour: \"teal\", count: 3 };");
            var settings = new TerminalSettings(file);
            Assert.Equal("slate", settings.Theme);
            Assert.Equal("teal", Assert.IsType<StringValue>(settings.Get("my_plugin_colour")).Value);
            Assert.Null(settings.Save());

            var again = new TerminalSettings(file);
            Assert.Equal("teal", Assert.IsType<StringValue>(again.Get("my_plugin_colour")).Value);
            Assert.Equal(3.0f, Assert.IsType<NumberValue>(again.Get("count")).Value);
            Assert.Contains("#define dusk", File.ReadAllText(file));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void Every_setting_is_described_and_every_description_is_a_setting()
    {
        var settings = new TerminalSettings(null);
        foreach (TerminalSettingInfo info in TerminalSettings.Described)
        {
            Assert.NotNull(settings.Get(info.Key));
            Assert.False(string.IsNullOrWhiteSpace(info.Help));
        }

        var written = TerminalSettings.ReadObject(settings.Write());
        Assert.Equal(TerminalSettings.Described.Where(info => !info.WindowsOnly || OperatingSystem.IsWindows()).Select(info => info.Key).Order(), written.Keys.Order());
    }

    [Fact]
    public void Non_windows_settings_omit_wsl_on_write_while_preserving_deserialization_and_mac_zoom_shortcuts()
    {
        var settings = new TerminalSettings(null);
        string nonWindows = new Horizon.HIDL.HIDLDocument().Let("terminal", settings.Own(windows: false)).Write();
        var nonWindowsKeys = TerminalSettings.ReadObject(nonWindows);
        Assert.DoesNotContain("wsl", nonWindowsKeys.Keys);
        Assert.DoesNotContain("WSL distributions", nonWindows, StringComparison.Ordinal);

        string windows = new Horizon.HIDL.HIDLDocument().Let("terminal", settings.Own(windows: true)).Write();
        var windowsKeys = TerminalSettings.ReadObject(windows);
        Assert.Contains("wsl", windowsKeys.Keys);

        // Deserializing a settings file that specifies wsl remains backward-compatible on every OS
        settings.Read(TerminalSettings.ReadObject("let settings = { wsl: true };"));
        Assert.True(settings.Wsl);
        settings.Read(TerminalSettings.ReadObject("let settings = { wsl: false };"));
        Assert.False(settings.Wsl);
        Assert.DoesNotContain("wsl", settings.Extra.Keys);

        // Zoom shortcut description uses Command/Shift symbols on macOS and canonical Ctrl+Shift+= / Ctrl+Shift+- elsewhere
        string macHelp = TerminalSettings.ZoomHelp(mac: true);
        Assert.Contains("⇧⌘=", macHelp, StringComparison.Ordinal);
        Assert.Contains("⇧⌘-", macHelp, StringComparison.Ordinal);
        Assert.DoesNotContain("Ctrl+", macHelp, StringComparison.Ordinal);

        string nonMacHelp = TerminalSettings.ZoomHelp(mac: false);
        Assert.Contains("Ctrl+Shift+=", nonMacHelp, StringComparison.Ordinal);
        Assert.Contains("Ctrl+Shift+-", nonMacHelp, StringComparison.Ordinal);
    }

    [Fact]
    public void A_settings_file_reread_takes_the_change_and_keeps_the_rest()
    {
        string file = Temp("settings.hor");
        try
        {
            var settings = new TerminalSettings(file) { Theme = "light", TextScale = 0.2f };
            settings.Save();
            File.WriteAllText(file, "let settings = { theme: \"midnight\" };");
            Assert.True(settings.Reload());
            Assert.Equal("midnight", settings.Theme);
            Assert.Equal(0.2f, settings.TextScale, 3);

            File.WriteAllText(file, "nonsense {{{");
            Assert.False(settings.Reload());
            Assert.Equal("midnight", settings.Theme);
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Theory]
    [InlineData("file://host/C:/Users/bogz/source", "C:\\Users\\bogz\\source")]
    [InlineData("file:///home/bogz/my%20folder", "/home/bogz/my folder")]
    [InlineData("file://machine/tmp", "/tmp")]
    [InlineData("http://example.com/x", null)]
    public void A_shell_says_its_folder_with_osc_7(string url, string? folder) =>
        Assert.Equal(folder, TerminalScreen.FolderOf(url));

    [Fact]
    public void The_screen_keeps_the_folder_osc_7_said()
    {
        var screen = new TerminalScreen(20, 4);
        Assert.Null(screen.WorkingDirectory);
        screen.Feed("\u001b]7;file://box/C:/work\u001b\\");
        Assert.Equal("C:\\work", screen.WorkingDirectory);
        screen.Feed("\u001b]7;not a url\u0007");
        Assert.Equal("C:\\work", screen.WorkingDirectory);
    }

    [Fact]
    public void A_terminal_file_is_known_by_its_folder_or_its_define()
    {
        string file = Temp("plugin.hor");
        try
        {
            File.WriteAllText(file, "// a plugin of mine\n#define dusk\nlet plugin = {};");
            Assert.True(TerminalFiles.IsTerminalFile(file));
            File.WriteAllText(file, "// a layout\n#define layout\nlet x = 1;");
            Assert.False(TerminalFiles.IsTerminalFile(file));
            Assert.True(TerminalFiles.IsTerminalFile(Path.Combine(TerminalFiles.UserFolder, "keys.hor"), "let keys = {};"));
        }
        finally
        {
            File.Delete(file);
        }
    }

    [Fact]
    public void A_sessions_file_reads_back_as_the_object_it_declares()
    {
        var session = TerminalSessions.Read("#define dusk\nlet session = { current: 1, tabs: [{ title: \"\", tree: { split: \"right\", ratio: 0.3, first: { profile: \"cmd\", folder: \"C:/\" }, second: { profile: \"pwsh\", folder: \"\" } } }] };");
        Assert.NotNull(session);
        var tabs = Assert.IsType<ListValue>(session!.Value.Properties["tabs"]);
        Assert.Single(tabs.Items);
        Assert.Null(TerminalSessions.Read("broken {{"));
    }

    [Fact]
    public void Session_snapshot_matches_every_persisted_tab_and_pane_field()
    {
        using var panel = new TerminalPanel { AnimationTime = 0 };
        var shell = new TerminalProfile("Shell", string.Empty, id: "shell") { Kind = TerminalProfileKind.Embedded };
        var other = new TerminalProfile("Other", string.Empty, id: "other") { Kind = TerminalProfileKind.Embedded };
        panel.OnStartProfile = (_, _) => true;
        string folder = Path.GetTempPath();
        TerminalTab first = panel.NewTab(shell, folder);
        TerminalSessions.Snapshot saved = TerminalSessions.Capture(panel);

        Assert.True(TerminalSessions.Matches(panel, saved));
        first.Renamed = "renamed";
        Assert.False(TerminalSessions.Matches(panel, saved));
        first.Renamed = null;
        saved = TerminalSessions.Capture(panel);

        TerminalView firstPane = first.FocusedView!;
        firstPane.PaneName = "named";
        Assert.False(TerminalSessions.Matches(panel, saved));
        firstPane.PaneName = null;
        firstPane.Profile = other;
        Assert.False(TerminalSessions.Matches(panel, saved));
        firstPane.Profile = shell;
        firstPane.Screen.Feed("\u001b]7;file:///tmp/session-folder\u0007");
        Assert.False(TerminalSessions.Matches(panel, saved));
        saved = TerminalSessions.Capture(panel);

        _ = panel.Split(SplitOrientation.Horizontal, shell)!;
        Assert.False(TerminalSessions.Matches(panel, saved));
        saved = TerminalSessions.Capture(panel);
        first.Tree.Root!.Ratio = 0.5004f;
        Assert.True(TerminalSessions.Matches(panel, saved)); // the writer rounds ratios to three decimals
        first.Tree.Root.Ratio = 0.501f;
        Assert.False(TerminalSessions.Matches(panel, saved));
        first.Tree.Root.Ratio = 0.5f;
        saved = TerminalSessions.Capture(panel);

        panel.NewTab(other, folder);
        Assert.False(TerminalSessions.Matches(panel, saved));
        saved = TerminalSessions.Capture(panel);
        panel.Select(0);
        Assert.False(TerminalSessions.Matches(panel, saved)); // the selected tab persists
    }

    [Fact]
    public void An_unchanged_session_comparison_allocates_nothing()
    {
        using var panel = new TerminalPanel { AnimationTime = 0 };
        var profile = new TerminalProfile("Embedded", string.Empty, id: "embedded") { Kind = TerminalProfileKind.Embedded };
        panel.OnStartProfile = (_, _) => true;
        panel.NewTab(profile);
        TerminalSessions.Snapshot saved = TerminalSessions.Capture(panel);
        bool matched = false;
        for (int i = 0; i < 10; i++) matched = TerminalSessions.Matches(panel, saved);

        long before = GC.GetAllocatedBytesForCurrentThread();
        for (int i = 0; i < 100; i++) matched = TerminalSessions.Matches(panel, saved);
        long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

        Assert.True(matched);
        Assert.Equal(0, allocated);
    }

    [Fact]
    public void Every_hook_and_every_core_function_is_described()
    {
        Assert.All(TerminalHost.CoreFunctions, function => Assert.False(string.IsNullOrWhiteSpace(function.Help)));
        Assert.Equal(TerminalHost.CoreFunctions.Count(), TerminalHost.CoreApiNames.Distinct().Count());
        Assert.Contains(TerminalPlugin.Hooks, hook => hook.Name == "on_line");
    }
}
