using Horizon.Core;
using Horizon.Engine;

using ThreeBody;
using ThreeBody.Simulation;

// The physics checked against what is known, no window: dotnet run -- --verify
if (args.Contains("--verify")) return SelfCheck.Run();

Options.Parse(args);

// The engine's skins and shaders are next to the exe, and dotnet run starts it in the project's folder
Directory.SetCurrentDirectory(AppContext.BaseDirectory);

// A desktop window, said before the engine is made
Horizon.Platform.Desktop.DesktopPlatform.Install();

using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with { WindowTitle = "Three Body" });
engine.Run<MainScene>();
return 0;

namespace ThreeBody
{
    /// <summary>
    /// What the command line asked for, for starting straight into a view and for pictures taken unattended:
    /// <c>--preset 7 --turning --speed 32 --shot trojans.png --after 20</c>.
    /// </summary>
    public static class Options
    {
        /// <summary>The preset to start in, by its key or its name.</summary>
        public static Preset? Preset;
        public static double? Speed;
        /// <summary>Start in the frame that turns with the two heaviest bodies.</summary>
        public static bool Turning;
        /// <summary>The name of a body to ride along with.</summary>
        public static string? Follow;
        /// <summary>The name of a body to select.</summary>
        public static string? Select;
        /// <summary>How much of the world the height of the window shows, in its units, instead of fitting everything.</summary>
        public static float? Span;
        /// <summary>A file to save a picture to after <see cref="After"/> seconds, and leave.</summary>
        public static string? Shot;
        public static float After = 5.0f;
        public static bool Merge;

        public static void Parse(string[] args)
        {
            var inv = System.Globalization.CultureInfo.InvariantCulture;
            for (int i = 0; i < args.Length; i++)
            {
                string? Next() => i + 1 < args.Length ? args[++i] : null;
                switch (args[i])
                {
                    case "--preset":
                        string? name = Next();
                        foreach (var info in Presets.All)
                            if (info.Key == name || string.Equals(info.Preset.ToString(), name, StringComparison.OrdinalIgnoreCase)) Preset = info.Preset;
                        break;
                    case "--speed": if (double.TryParse(Next(), inv, out double speed)) Speed = speed; break;
                    case "--span": if (float.TryParse(Next(), inv, out float span)) Span = span; break;
                    case "--after": if (float.TryParse(Next(), inv, out float after)) After = after; break;
                    case "--follow": Follow = Next(); break;
                    case "--select": Select = Next(); break;
                    case "--shot": Shot = Next() is { } path ? Path.GetFullPath(path) : null; break;
                    case "--turning": Turning = true; break;
                    case "--merge": Merge = true; break;
                }
            }
        }
    }
}
