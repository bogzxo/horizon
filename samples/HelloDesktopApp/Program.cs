using Horizon.Core;
using Horizon.Engine;

using HelloDesktopApp;

// Ensure relative shader, font, skin, and Assets paths resolve under `dotnet run`.
Directory.SetCurrentDirectory(AppContext.BaseDirectory);

// Register the desktop platform before constructing GameEngine.
Horizon.Platform.Desktop.DesktopPlatform.Install();

var config = new GameEngineConfiguration
{
    // Desktop apps don't need gamepad polling; disabling it avoids slow controller driver probes.
    Gamepads = false,
    WindowConfiguration = WindowManagerConfiguration.Default1600x900 with
    {
        WindowTitle = "Hello Horizon.UI",
        WindowSize = new(960, 640),
        Mode = RunMode.Application,
        CustomFrame = true,
        ScaleToDisplay = true
    }
};

using var engine = new GameEngine(config);
engine.Run<NotesScene>();
