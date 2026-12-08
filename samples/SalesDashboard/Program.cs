using System.Globalization;

using Horizon.Core;
using Horizon.Engine;
using Horizon.Platform;

using SalesDashboard;

Directory.SetCurrentDirectory(AppContext.BaseDirectory);
Horizon.Platform.Desktop.DesktopPlatform.Install();

string theme = "acrylic_slate";
WindowsBackdrop.Kind backdrop = WindowsBackdrop.Kind.Acrylic;
float quitAfter = 0.0f;

for (int i = 0; i < args.Length; i++)
{
    if (args[i] == "--theme" && i + 1 < args.Length)
        theme = args[++i];
    else if (args[i] == "--backdrop" && i + 1 < args.Length)
        backdrop = args[++i].ToLowerInvariant() switch
        {
            "mica" => WindowsBackdrop.Kind.Mica,
            "mica_alt" => WindowsBackdrop.Kind.MicaAlt,
            "none" or "solid" => WindowsBackdrop.Kind.None,
            _ => WindowsBackdrop.Kind.Acrylic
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
        WindowTitle = "Northstar Revenue Ops",
        WindowSize = new(1440, 900),
        Mode = quitAfter > 0.0f ? RunMode.Game : RunMode.Application,
        CustomFrame = true,
        ScaleToDisplay = true,
        VSync = true
    }
};

using var engine = new GameEngine(config);
engine.Run(new DashboardScene(theme, backdrop, quitAfter));
