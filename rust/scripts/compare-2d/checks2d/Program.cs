/*
 * Entry point of the 2D-only check harness used by scripts/compare-2d.ps1.
 *
 * Horizon.Testing --checks queues every check scene of the catalog, the two 3D ones included, and a check started by
 * id (Horizon.Testing check-ui) runs as an ordinary example: nothing judges it and nothing is reported. So neither
 * route gives a trustworthy per-scene result for 2D alone. This file does what the original Program.Main does for
 * "--checks", with one difference: the TestHost is given only the check scenes named on the command line, after
 * each one has been checked against a 2D-only guard. Everything else is the original code: the same TestCatalog
 * entries and scenes, the same TestHost.RunChecks and JudgeCheck, the same "[Checks] ..." lines, the same exit code
 * (the number of checks that did not hold) and the same CheckReport, which this entry point only writes to files.
 *
 *   Horizon.Testing.Checks2D --allow check-ui,check-ui-layout [--report <file>] [--report-json <file>]
 *
 * Differences from the original run of --checks, all of them listed in docs/coverage/comparisons.md:
 *   - only the allowed scenes run, so the totals cover only them;
 *   - the report is written to the two files when given (the desktop original has no subscriber for it);
 *   - without --allow, or with an id that is unknown, not a check, 3D or on the denylist, nothing starts and the exit
 *     code is 2.
 * The window is the original 1600x900, vsync off, 240 updates a second, no check timeout.
 */

using Horizon.Core;
using Horizon.Engine;

namespace Horizon.Testing.Checks2DHarness;

internal static class Program
{
    // Never allowed, whatever the command line says. The guard below also refuses any scene whose Shows list names 3D.
    private static readonly string[] Denied = ["check-geometry-visibility", "check-environment-probe"];
    private static readonly string[] Markers3D = ["Mesh3D", "Renderer3D", "Frustum", "EnvironmentProbe", "Voxel", "Gltf", "Foliage", "Weather", "Physics3D", "Camera3D"];

    public static void Main(string[] args)
    {
        // The shaders, the skins and Assets/examples are next to the exe
        Directory.SetCurrentDirectory(AppContext.BaseDirectory);

        string? allow = null, reportText = null, reportJson = null;
        for (int i = 0; i < args.Length; i++)
        {
            if (args[i] == "--allow" && i + 1 < args.Length) allow = args[++i];
            else if (args[i] == "--report" && i + 1 < args.Length) reportText = args[++i];
            else if (args[i] == "--report-json" && i + 1 < args.Length) reportJson = args[++i];
            else
            {
                Console.WriteLine($"[Checks2D] Unknown argument '{args[i]}'. Nothing was started.");
                Environment.ExitCode = 2;
                return;
            }
        }

        string[] ids = (allow ?? "").Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
        if (ids.Length == 0)
        {
            Console.WriteLine("[Checks2D] --allow needs at least one check id. Nothing was started.");
            Environment.ExitCode = 2;
            return;
        }

        var selected = new List<TestDefinition>();
        foreach (string id in ids)
        {
            TestDefinition? test = TestCatalog.Tests.FirstOrDefault(t => t.Id == id);
            string? why = null;
            if (test is null) why = "no such scene in the catalog";
            else if (test.Level != TestLevel.Checks) why = "not a check scene";
            else if (Denied.Contains(id)) why = "on the denylist (3D)";
            else if (test.Shows.Any(s => Markers3D.Contains(s))) why = "its Shows list names 3D";
            else if (selected.Any(t => t.Id == id)) why = "named twice";
            if (why is not null)
            {
                Console.WriteLine($"[Checks2D] Refusing '{id}': {why}. Nothing was started.");
                Environment.ExitCode = 2;
                return;
            }
            selected.Add(test!);
        }

        // The examples run in a desktop window, the platform is said before the engine is made
        Horizon.Platform.Desktop.DesktopPlatform.Install();

        // The same window as the original, a run of the checks gets twice as many updates a second
        using var engine = new GameEngine(WindowManagerConfiguration.Default1600x900 with
        {
            WindowTitle = "Horizon examples",
            VSync = false,
            UpdatesPerSecond = 240.0
        });

        var host = engine.AddEntity(new TestHost(selected));
        engine.AddEntity(new Horizon.UI.PerformanceOverlay { Corner = Horizon.Rendering.Origin.BottomRight });

        if (reportText is not null || reportJson is not null)
        {
            host.ChecksDone += report =>
            {
                try
                {
                    if (reportText is not null) File.WriteAllText(reportText, report.ToText());
                    if (reportJson is not null)
                    {
                        using var stream = File.Create(reportJson);
                        report.WriteJson(stream);
                    }
                }
                catch (Exception e)
                {
                    Console.WriteLine($"[Checks2D] The report could not be written. {e.Message}");
                }
            };
        }

        host.RunChecks();
        engine.Run();
    }
}
