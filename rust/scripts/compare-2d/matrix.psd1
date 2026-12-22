@{
    # Data for scripts/compare-2d.ps1. Plain PowerShell data (Import-PowerShellDataFile): no code runs from here.
    # Everything below is a claim read from source on 2026-12-20, not a measurement. Re-read before relying on it.
    Version = 1

    # Gallery pairs are not listed. They are the ids that BOTH Horizon.Testing/Host/TestCatalog.cs and
    # rust/examples/gallery2d/catalog.rs define outside the Checks level, read from those two files each run.
    # These are removed from that set whatever the catalogs say: 3D and ray tracing are out of scope.
    GalleryExclude = @('meshes', 'pathtraced')

    # Shared ids whose work is known to differ or is not yet confirmed equal. They still run and capture, but never
    # enter a paired ratio. Each reason says what source reading found on 2026-12-20; nothing here was run. Take an id
    # out only after the paired captures and the scene controls have been compared by a person.
    GalleryIncomparable = @{
        'tilemap'   = 'Closer: Rust now loads examples/world/town.tmx by default (B and F edit, M switches to the check fixture), the file C# TileMapExample names. Not confirmed: the scene controls, camera start and animation timing on each side, and that C# loads the same file at run time.'
        'fluid'     = 'Closer: Rust builds the three basins as PhysicsWorld fluid groups with the same 7000 hose limit and 300 a second rain. Still different: the rain is CPU in Rust and GPU-simulated (PhysicsParticleSimulator2D) in C#. Rates for the water and sand sources are not confirmed equal.'
        'particles' = 'Closer: both have 65,536 slots a side, CPU left and GPU right, 4000-particle 350-speed paired bursts every 1.5 s with autobomb, 8000 and 500 for a click. Still different: autobomb is off at start on both, so an unscripted run draws nothing (press F on both with -InputScript); the Rust GPU side is fed from a CPU staging simulator; the sign of gravity follows each side coordinate convention.'
        'terminal'  = 'Both sides spawn a real shell in a pty; the child process cost and shell start-up are not controlled.'
        'gamepads'  = 'Both sides run a virtual pad, but the pad scene reads physical pads when present; host pad state is not controlled.'
    }

    # Paired native samples: a C# project and a Rust example of the same program.
    #   Mode      the engine run mode both sides use by default. 'application' is event driven (a frame only when
    #             something asks), so Render turns per second there is idle redraw demand, not throughput.
    #   Window    the size each side opens at (C# WindowSize, Rust EngineConfig::new), not read back at run time.
    #   *QuitFlag whether the program has its own --quit-after. Where it does, it also switches Mode to game, so
    #             the default bound is the input script, which both engines read.
    Samples = @(
        @{
            Id = 'hello-game'; Project = 'samples\HelloGame\HelloGame.csproj'; CSharpExe = 'HelloGame'; RustExample = 'hello_game'
            Window = '1600x900'; Mode = 'game'; Args = @(); CSharpQuitFlag = $false; RustQuitFlag = $false
            Comparable = 'candidate'; Notes = 'Both open 1600x900 in game mode. Equal work is unverified.'
        }
        @{
            Id = 'hello-desktop-app'; Project = 'samples\HelloDesktopApp\HelloDesktopApp.csproj'; CSharpExe = 'HelloDesktopApp'; RustExample = 'hello_desktop_app'
            Window = '960x640'; Mode = 'application'; Args = @(); CSharpQuitFlag = $false; RustQuitFlag = $true
            Comparable = 'candidate'; Notes = 'Event driven; Render turns per second is idle redraw demand. Rust takes --quit-after through CaptureOptions (read from source 2026-12-20, not run); C# has none.'
        }
        @{
            Id = 'acrylic-bank'; Project = 'samples\AcrylicBank\AcrylicBank.csproj'; CSharpExe = 'AcrylicBank'; RustExample = 'acrylic_bank'
            Window = '1360x860'; Mode = 'application'; Args = @('--backdrop', 'none'); CSharpQuitFlag = $true; RustQuitFlag = $true
            Comparable = 'candidate'; Notes = 'Backdrop none on both so the desktop compositor is not part of the picture. Rust takes --quit-after through CaptureOptions (read from source 2026-12-20, not run).'
        }
        @{
            Id = 'sales-dashboard'; Project = 'samples\SalesDashboard\SalesDashboard.csproj'; CSharpExe = 'SalesDashboard'; RustExample = 'sales_dashboard'
            Window = '1440x900'; Mode = 'application'; Args = @('--backdrop', 'none'); CSharpQuitFlag = $true; RustQuitFlag = $true
            Comparable = 'candidate'; Notes = 'Rust takes --quit-after through CaptureOptions (read from source 2026-12-20, not run). Responsive resize is part of the Rust header; C# behaviour unverified.'
        }
        @{
            Id = 'system-monitor'; Project = 'samples\SystemMonitor\SystemMonitor.csproj'; CSharpExe = 'SystemMonitor'; RustExample = 'system_monitor'
            Window = '1180x760'; Mode = 'application'; Args = @('--backdrop', 'none'); CSharpQuitFlag = $true; RustQuitFlag = $true
            Comparable = 'candidate'; Notes = 'Both read --quit-after, which switches both to game mode (continuous frames).'
        }
    )

    # The two Rust checks that read allocation counters, from examples/gallery2d/checks. Without the
    # allocation-counts feature they report a skip, which is "unavailable", never a pass.
    RustAllocationChecks = @('check-ui-apple', 'check-ui-parts')

    # The C# check scenes the runner may run, by id, from Horizon.Testing/Host/TestCatalog.cs (Level Checks). Horizon.Testing
    # --checks queues every check including two 3D scenes and cannot be filtered, and a check started by id is never
    # judged or reported, so the runner builds the overlay in checks2d\ (original sources, linked) and passes this list to it.
    # The harness refuses an id that is unknown, not a check, on its own 3D denylist or whose Shows list names 3D.
    # A Checks-level id that is in neither list is printed in the plan, so a new scene is noticed and not run by accident.
    CSharpChecks2D = @(
        'check-tilemap', 'check-physics', 'check-ui', 'check-ui-layout', 'check-ui-controls', 'check-ui-navigation'
        'check-ui-skins', 'check-ui-parts', 'check-ui-text', 'check-ui-apple', 'check-surface'
        'check-render-scale', 'check-render-scale-quality', 'check-crt-resolution'
    )
    CSharpChecks2DExcluded = @{
        'check-geometry-visibility' = '3D geometry visibility (Mesh3D, Renderer3D)'
        'check-environment-probe'   = '3D environment probe (Mesh3D, EnvironmentProbe)'
        'check-render-pipeline-2d'  = 'its Shows list names PathTracedLighting2D; left out because path tracing is out of scope. Add it to CSharpChecks2D to run it'
    }

    # Words that mark a test as 3D, ray tracing or physics 3D. A discovered test name matching one fails the discovery gate.
    TestNames3D = 'Mesh3D|Renderer3D|Voxel|RayTrac|PathTrac|Dlss|Fsr|Xess|Streamline|Bepu|Physics3D|Foliage|Weather|Gltf'

    # The C# Horizon.Tests selection. Which CLASSES are in is decided by review, class by class, and kept in
    # tests-reviewed.csv beside this file (class, test count, include or exclude or methods, area, reason): the whole
    # list of the test project, so a class nobody has reviewed is reported by discovery instead of being left out or
    # let in by accident. The filter is built from the "include" rows as FullyQualifiedName~<class>. entries.
    CSharpTestClassesFile = 'tests-reviewed.csv'

    # RenderPipeline2DTests is taken by method (decision "methods" in the file), not as a class: one of its methods builds
    # a Renderer3D. These eight are the headless, no GPU tests of what check-render-pipeline-2d checks apart from the
    # tracer: pipeline per renderer, which path Fast and Fancy take (DirectForward, OffscreenFast, OffscreenFancy,
    # DeferredFancy), what each path allocates and runs, and that a Fast renderer bypasses the deferred lighting even
    # with PathTraced asked for. Matched as FullyQualifiedName~<entry>.
    CSharpTestMethods = @(
        'Horizon.Tests.RenderPipeline2DTests.Renderers_default_to_fancy_and_do_not_force_optional_effects'
        'Horizon.Tests.RenderPipeline2DTests.Pipeline_setting_is_per_renderer_instance_with_no_global_state'
        'Horizon.Tests.RenderPipeline2DTests.Choose_selects_expected_real_rendering_path'
        'Horizon.Tests.RenderPipeline2DTests.Path_capabilities_match_buffers_and_passes'
        'Horizon.Tests.RenderPipeline2DTests.ShouldPreallocateOffscreen_skips_upfront_gpu_allocation_for_fast_2d_only'
        'Horizon.Tests.RenderPipeline2DTests.MatchesOutputSize_clamps_degenerate_extents_safely'
        'Horizon.Tests.RenderPipeline2DTests.Fast_2d_initialize_and_resize_allocate_no_offscreen_framebuffer_or_technique'
        'Horizon.Tests.RenderPipeline2DTests.Fast_deferred_renderer_bypasses_BeforeResolve_and_still_captures_children'
    )

    # Child processes a test run may have without being a finding: the test host and its tools.
    TestHostProcessNames = @('dotnet', 'testhost', 'conhost', 'vstest.console', 'VBCSCompiler', 'MSBuild')

    # Local helper programs a reviewed test may start on purpose. They are not a failure; the run records each one with its command
    # line and the reason here. Any other child process (git, gh, npm, cmd, powershell, a shell, a real program) still fails the run.
    # python:  the language-server tests write a small fake server script to the temp folder (hex-*.py, horizon-edit-rpc-*\server.py,
    #          horizon-fake-language-server.py) and start it with the real LanguageServer class; one test runs python -c to make a
    #          failing runtime fixture. The scripts only talk JSON-RPC over the pipes the test gives them.
    # wsl:     the terminal profile list asks wsl.exe -l -q (read-only, starts no distribution) in the background when it
    #          discovers profiles; it appears only when the timing lets that background call run inside the test run.
    TestHelperProcesses = @{
        python = 'language-server tests start a temp fake server script and a python -c runtime fixture'
        wsl    = 'terminal profile discovery lists WSL distributions with wsl.exe -l -q'
    }

    # Reasons for what is left out are in the "reason" column of tests-reviewed.csv.
}
