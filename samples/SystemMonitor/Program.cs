using System.Globalization;

using Horizon.Core;
using Horizon.Engine;
using Horizon.Platform;

using SystemMonitor;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
Horizon.Platform.Desktop.DesktopPlatform.Install();

string theme = "aero_utility";
WindowsBackdrop.Kind backdrop = WindowsBackdrop.Kind.None;
float quitAfter = 0.0f;

for (int i = 0; i < args.Length; i++)
{
    if (args[i] == "--theme" && i + 1 < args.Length)
        theme = args[++i];
    else if (args[i] == "--backdrop" && i + 1 < args.Length)
        backdrop = args[++i].ToLowerInvariant() switch
        {
            "acrylic" => WindowsBackdrop.Kind.Acrylic,
            "mica" => WindowsBackdrop.Kind.Mica,
            "mica_alt" => WindowsBackdrop.Kind.MicaAlt,
            _ => WindowsBackdrop.Kind.None
        };
    else if (args[i] == "--quit-after" && i + 1 < args.Length
             && float.TryParse(args[++i], CultureInfo.InvariantCulture, out float sec))
        quitAfter = sec;
}

var config = new GameEngineConfiguration
{
    Gamepads = false,
    WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
    {
        WindowTitle = "Pulse System Monitor",
        WindowSize = new(1180, 760),
        Mode = quitAfter > 0.0f ? RunMode.Game : RunMode.Application,
        CustomFrame = true,
        ScaleToDisplay = true,
        VSync = true
    }
};

using var engine = new GameEngine(config);
engine.Run(new MonitorScene(theme, backdrop, quitAfter));
