using Horizon.Core;
using Horizon.Engine;

using HelloGame;

// Horizon loads shaders, fonts, and skins relative to the executable directory.
// `dotnet run` defaults to the project directory, so switch first.
Directory.SetCurrentDirectory(AppContext.BaseDirectory);

// Register the desktop platform (window, input, audio) before creating GameEngine.
Horizon.Platform.Desktop.DesktopPlatform.Install();

using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with
{
    WindowTitle = "Hello Horizon"
});

engine.Run<MainScene>();
