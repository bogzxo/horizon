using Horizon.Core.Platform;
using Horizon.UI.Components;

namespace Horizon.Tests.Core;

public sealed class TerminalIntegrationAssetTests
{
    [Fact]
    public void Shell_scripts_use_the_program_resource_folder()
    {
        Assert.Equal(Path.GetFullPath(Path.Combine(PlatformPaths.Program, "Assets", "terminal", "shell")),
            Path.GetFullPath(TerminalIntegration.Scripts));
        Assert.True(File.Exists(Path.Combine(TerminalIntegration.Scripts, "zsh", ".zshrc")));
        Assert.True(File.Exists(Path.Combine(TerminalIntegration.Scripts, "dusk.zsh")));
    }

    [Fact]
    public void Integration_availability_accounts_for_settings_profile_and_missing_scripts()
    {
        var zsh = new TerminalProfile("zsh", "/bin/zsh");
        Assert.Null(TerminalIntegration.MissingMarksReason(zsh, enabled: true));
        Assert.NotNull(TerminalIntegration.MissingMarksReason(zsh, enabled: false));
        Assert.NotNull(TerminalIntegration.MissingMarksReason(zsh, enabled: true,
            Path.Combine(TerminalIntegration.Scripts, Guid.NewGuid().ToString("N"))));
        Assert.NotNull(TerminalIntegration.MissingMarksReason(new TerminalProfile("sh", "/bin/sh"), enabled: true));
        Assert.Null(TerminalIntegration.MissingMarksReason(new TerminalProfile("cmd", "cmd.exe"), enabled: true));
    }
}
