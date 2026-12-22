# Scenario catalog for the desktop sample checks (dot-sourced by verify-desktop.ps1).
#
# A plan is one process run of one sample. Step times are seconds after the first readback of the
# run. -Pace is the settle and hold of a click in ms: the bank and the dashboard draw about a frame a second in this debug
# build, so a click needs a frame between the pointer arriving and the button going down and up. Click positions are fractions of the window's client area, read off a readback of that same
# sample, so they hold at other sizes as long as the layout is proportional; the notes name the
# control each one is on. Every check compares real readbacks of this run (see runner.ps1).

function New-Step {
    param([double]$At, [string]$Kind, [string]$Name, [hashtable]$With = @{})
    $s = @{ At = $At; Kind = $Kind; Name = $Name; X = 0.0; Y = 0.0; Right = $false; Text = ''; Key = ''; Chord = ''; Width = 0; Height = 0 }
    foreach ($k in $With.Keys) { $s[$k] = $With[$k] }
    return [pscustomobject]$s
}

function New-Check {
    param([string]$Type, [string]$Name, [hashtable]$With = @{})
    $c = @{ Type = $Type; Name = $Name; At = ''; Before = ''; After = ''; Region = @(0, 0, 1, 1); MinShare = $null; MaxShare = $null; MinEdges = 0; MinPixels = 0; Path = ''; Contains = $null; Width = 0; Height = 0 }
    foreach ($k in $With.Keys) { $c[$k] = $With[$k] }
    return [pscustomobject]$c
}

function New-Plan {
    param([string]$Name, [string]$Sample, [string]$Title, [object[]]$Steps, [object[]]$Checks,
          [string[]]$ExtraArgs = @(), [double]$Tail = 2.0, [switch]$NoShots, [double]$LogLoops = 0, [string]$Reference = '', [int]$Pace = 60)
    return [pscustomobject]@{
        Name = $Name; Sample = $Sample; Title = $Title; Steps = @($Steps); Checks = @($Checks)
        Args = @($ExtraArgs); Tail = $Tail; NoShots = [bool]$NoShots; LogLoops = $LogLoops; Reference = $Reference; Pace = $Pace
    }
}

function Get-DesktopScenarios {
    $plans = @()

    # First frames: every sample draws a real, non-blank window at its own size, with no failure on stderr.
    $plans += New-Plan 'hello-first-frame' 'hello_desktop_app' 'Hello Horizon.UI' -Reference 'csharp-hello-desktop-app-960x640.png' -Steps @(New-Step 0.5 'mark' 'start') -Checks @(
            New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
            New-Check 'content' 'centered window title is visible' @{ At = 'start'; Region = @(0.42,0.005,0.16,0.029); MinEdges = 85 }
            New-Check 'stderrclean' 'stderr is clean' @{}
    )
    $plans += New-Plan 'bank-first-frame' 'acrylic_bank' 'Meridian Private Bank' -ExtraArgs @('--backdrop', 'none') -Reference 'csharp-acrylic-bank-1360x860.png' -Steps @(New-Step 0.5 'mark' 'start') -Checks @(
            New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
            New-Check 'content' 'centered window title is visible' @{ At = 'start'; Region = @(0.42,0.005,0.16,0.029); MinEdges = 85 }
            New-Check 'content' 'balance badge ink' @{ At = 'start'; Region = @(0.249,0.135,0.076,0.027); MinEdges = 55 }
            New-Check 'content' 'rightmost transfer panel is visible' @{ At = 'start'; Region = @(0.755,0.22,0.23,0.22); MinEdges = 260 }
            New-Check 'stderrclean' 'stderr is clean' @{}
    )
    $plans += New-Plan 'sales-first-frame' 'sales_dashboard' 'Northstar Revenue Ops' -ExtraArgs @('--backdrop', 'none') -Reference 'csharp-sales-dashboard-1440x900.png' -Steps @(New-Step 0.5 'mark' 'start') -Checks @(
            New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
            New-Check 'content' 'centered window title is visible' @{ At = 'start'; Region = @(0.42,0.005,0.16,0.029); MinEdges = 85 }
            New-Check 'content' 'revenue badge ink' @{ At = 'start'; Region = @(0.077,0.238,0.086,0.028); MinEdges = 45 }
            New-Check 'content' 'cycle badge ink' @{ At = 'start'; Region = @(0.823,0.238,0.089,0.028); MinEdges = 45 }
            New-Check 'content' 'closing dates fit in the right column' @{ At = 'start'; Region = @(0.76,0.628,0.219,0.205); MinEdges = 240 }
            New-Check 'stderrclean' 'stderr is clean' @{}
    )
    $plans += New-Plan 'monitor-first-frame' 'system_monitor' 'Pulse System Monitor' -Reference 'csharp-system-monitor-1180x760.png' -Steps @(New-Step 0.5 'mark' 'start') -Checks @(
            New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
            New-Check 'content' 'centered window title is visible' @{ At = 'start'; Region = @(0.42,0.005,0.16,0.029); MinEdges = 85 }
            New-Check 'content' 'Subsystems heading sits beside the metric cards' @{ At = 'start'; Region = @(0.019,0.15,0.114,0.052); MinEdges = 90 }
            New-Check 'content' 'rightmost processor card is visible' @{ At = 'start'; Region = @(0.755,0.14,0.216,0.115); MinEdges = 100 }
            New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # Notes: add by Enter and by the Add button, select a row, run the background job, save with Ctrl+S,
    # clear with Ctrl+Shift+Delete, resize. Layout read off a 960x640 readback.
    $plans += New-Plan 'hello-notes' 'hello_desktop_app' 'Hello Horizon.UI' -Tail 2.5 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.0 'click' 'focus-input' @{ X = 0.24; Y = 0.214 }
        New-Step 2.0 'text' 'type-first' @{ Text = 'buy milk' }
        New-Step 3.5 'key' 'enter' @{ Key = 'Enter' }
        New-Step 5.5 'click' 'focus-input-2' @{ X = 0.24; Y = 0.214 }
        New-Step 6.5 'text' 'type-second' @{ Text = 'call ana' }
        New-Step 8.5 'click' 'add-button' @{ X = 0.503; Y = 0.214 }
        New-Step 10.5 'click' 'select-row' @{ X = 0.30; Y = 0.282 }
        New-Step 12.5 'click' 'run-job' @{ X = 0.631; Y = 0.214 }
        New-Step 15.0 'chord' 'save' @{ Chord = 'Ctrl+S' }
        New-Step 17.0 'key' 'dismiss-save' @{ Key = 'Enter' }
        New-Step 19.0 'chord' 'clear' @{ Chord = 'Ctrl+Shift+Delete' }
        New-Step 21.5 'resize' 'smaller' @{ Width = 720; Height = 480 }
        New-Step 23.5 'mark' 'end'
    ) -Checks @(
        New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
        New-Check 'textheight' 'list text is legible' @{ At = 'start'; Region = @(0.027, 0.267, 0.76, 0.115); MinPixels = 8 }
        New-Check 'changed' 'Enter adds a row to the list' @{ Before = 'enter'; After = 'enter'; Region = @(0.026, 0.397, 0.09, 0.032); MinShare = 0.05 }
        New-Check 'changed' 'status bar reports the add' @{ Before = 'enter'; After = 'enter'; Region = @(0, 0.95, 1, 0.05); MinShare = 0.002 }
        New-Check 'changed' 'Add button adds a second row' @{ Before = 'add-button'; After = 'add-button'; Region = @(0.026, 0.441, 0.09, 0.032); MinShare = 0.05 }
        New-Check 'changed' 'task count follows the add' @{ Before = 'add-button'; After = 'add-button'; Region = @(0.85, 0.95, 0.15, 0.05); MinShare = 0.01 }
        New-Check 'changed' 'selecting a row moves the highlight' @{ Before = 'select-row'; After = 'select-row'; Region = @(0.02, 0.2, 0.96, 0.25); MinShare = 0.002 }
        New-Check 'changed' 'background job reports back by itself' @{ Before = 'run-job'; After = 'run-job'; Region = @(0, 0.95, 1, 0.05); MinShare = 0.002 }
        New-Check 'changed' 'Ctrl+S opens the saved dialog' @{ Before = 'save'; After = 'save'; Region = @(0.25, 0.35, 0.5, 0.3); MinShare = 0.05 }
        New-Check 'changed' 'Enter closes the dialog' @{ Before = 'dismiss-save'; After = 'dismiss-save'; Region = @(0.25, 0.35, 0.5, 0.3); MinShare = 0.05 }
        New-Check 'file' 'Ctrl+S wrote the tasks file' @{ Path = 'Local\HelloDesktopApp\tasks.txt'; Contains = 'buy milk' }
        New-Check 'file' 'Ctrl+S saved the second row exactly' @{ Path = 'Local\HelloDesktopApp\tasks.txt'; Contains = 'call ana' }
        New-Check 'changed' 'Ctrl+Shift+Delete clears the list' @{ Before = 'clear'; After = 'clear'; Region = @(0.02, 0.2, 0.96, 0.4); MinShare = 0.002 }
        New-Check 'shotsize' 'resize reaches the surface' @{ At = 'smaller'; Width = 720; Height = 480 }
        New-Check 'drawn' 'frame after resize is drawn' @{ At = 'end' }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # Keyboard focus: Tab walks the focus ring through the toolbar, Shift+Tab (an engine chord, since a
    # posted message cannot carry the hardware Shift state) walks it back.
    $plans += New-Plan 'hello-keyboard-focus' 'hello_desktop_app' 'Hello Horizon.UI' -Tail 2.0 -Steps @(
        New-Step 0.2 'click' 'focus-input' @{ X = 0.24; Y = 0.214 }
        New-Step 1.0 'key' 'tab-1' @{ Key = 'Tab' }
        New-Step 3.0 'key' 'tab-2' @{ Key = 'Tab' }
        New-Step 5.0 'key' 'tab-3' @{ Key = 'Tab' }
        New-Step 7.0 'chord' 'shift-tab' @{ Chord = 'Shift+Tab' }
        New-Step 9.0 'mark' 'end'
    ) -Checks @(
        New-Check 'changed' 'first Tab moves the focus' @{ Before = 'tab-1'; After = 'tab-1'; Region = @(0, 0, 1, 0.27); MinShare = 0.0005 }
        New-Check 'changed' 'second Tab moves it on' @{ Before = 'tab-2'; After = 'tab-2'; Region = @(0, 0, 1, 0.27); MinShare = 0.0005 }
        New-Check 'changed' 'third Tab moves it on' @{ Before = 'tab-3'; After = 'tab-3'; Region = @(0, 0, 1, 0.27); MinShare = 0.0005 }
        New-Check 'changed' 'Shift+Tab moves it back' @{ Before = 'shift-tab'; After = 'shift-tab'; Region = @(0, 0, 1, 0.27); MinShare = 0.0005 }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # Idle wake: no readback schedule runs, so nothing but the process's own wake can draw the result of the
    # background job. The two pictures are the compositor's view of the window (PrintWindow).
    $plans += New-Plan 'hello-idle-wake' 'hello_desktop_app' 'Hello Horizon.UI' -NoShots -Tail 1.0 -Steps @(
        New-Step 3.0 'print' 'before'
        New-Step 3.5 'click' 'run-job' @{ X = 0.631; Y = 0.214 }
        New-Step 3.8 'print' 'running'
        New-Step 7.0 'print' 'after'
        New-Step 8.0 'mark' 'end'
    ) -Checks @(
        New-Check 'printchanged' 'job result is drawn with no input after the click' @{ Before = 'running'; After = 'after'; Region = @(0, 0.2, 1, 0.8); MinShare = 0.0005 }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # An idle, event-driven window still answers a close request (nothing forces a frame in this run).
    $plans += New-Plan 'hello-idle-close' 'hello_desktop_app' 'Hello Horizon.UI' -NoShots -Tail 1.0 -Steps @(
        New-Step 3.0 'mark' 'idle'
    ) -Checks @(
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # Bank: ledger filters, row selection, receipt dialog by Enter on the selected row, context popup by right click,
    # navigation and backdrop buttons, resize. Positions read off a 1360x860 readback taken after the layout fix; each click lands
    # on a control that is wide enough to be hit at the same fraction in the shell's rail and ledger.
    $table = @(0.20, 0.27, 0.53, 0.62)
    $plans += New-Plan 'bank-transactions' 'acrylic_bank' 'Meridian Private Bank' -Tail 3.0 -Pace 1100 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'click' 'credits' @{ X = 0.424; Y = 0.244 }
        New-Step 5.5 'click' 'debits' @{ X = 0.484; Y = 0.244 }
        New-Step 9.5 'click' 'pending' @{ X = 0.546; Y = 0.244 }
        New-Step 13.5 'click' 'all' @{ X = 0.365; Y = 0.244 }
        New-Step 17.5 'click' 'select-row' @{ X = 0.40; Y = 0.399 }
        New-Step 21.5 'key' 'receipt' @{ Key = 'Enter' }
        New-Step 24.5 'key' 'close-receipt' @{ Key = 'Escape' }
        New-Step 27.5 'click' 'context' @{ X = 0.40; Y = 0.364; Right = $true }
        New-Step 31.5 'key' 'close-context' @{ Key = 'Escape' }
        New-Step 34.5 'click' 'nav-accounts' @{ X = 0.096; Y = 0.214 }
        New-Step 38.5 'click' 'acrylic-menu' @{ X = 0.118; Y = 0.022 }
        New-Step 42.5 'key' 'acrylic-dismiss' @{ Key = 'Escape' }
        New-Step 45.5 'click' 'mica' @{ X = 0.096; Y = 0.508 }
        New-Step 49.5 'resize' 'smaller' @{ Width = 1100; Height = 700 }
        New-Step 53.0 'mark' 'end'
    ) -Checks @(
        New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
        New-Check 'textheight' 'ledger rows are legible' @{ At = 'start'; Region = $table; MinPixels = 8 }
        New-Check 'changed' 'Credits filters the ledger' @{ Before = 'credits'; After = 'credits'; Region = $table; MinShare = 0.01 }
        New-Check 'changed' 'Debits filters it again' @{ Before = 'debits'; After = 'debits'; Region = $table; MinShare = 0.01 }
        New-Check 'changed' 'Pending leaves the pending wire' @{ Before = 'pending'; After = 'pending'; Region = $table; MinShare = 0.01 }
        New-Check 'changed' 'All brings the whole ledger back' @{ Before = 'all'; After = 'all'; Region = $table; MinShare = 0.01 }
        New-Check 'changed' 'a click selects a row' @{ Before = 'select-row'; After = 'select-row'; Region = $table; MinShare = 0.002 }
        New-Check 'changed' 'Enter on the selected row opens the receipt dialog' @{ Before = 'receipt'; After = 'receipt'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.05 }
        New-Check 'changed' 'Escape closes the receipt' @{ Before = 'close-receipt'; After = 'close-receipt'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.05 }
        New-Check 'changed' 'right click opens the context popup' @{ Before = 'context'; After = 'context'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.01 }
        New-Check 'changed' 'Escape closes the popup' @{ Before = 'close-context'; After = 'close-context'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.01 }
        New-Check 'changed' 'a nav button takes the highlight' @{ Before = 'nav-accounts'; After = 'nav-accounts'; Region = @(0.0, 0.1, 0.2, 0.3); MinShare = 0.005 }
        # Keep the live animated backdrop. Verify both covered cards separately
        # from the moving bloom between x=245 and 258 at 1360 by 860.
        New-Check 'changed' 'Acrylic backdrop menu opens' @{ Before = 'acrylic-menu'; After = 'acrylic-menu'; Region = @(0.099,0.052,0.125,0.098); MinShare = 0.04 }
        New-Check 'changed' 'Escape dismisses the acrylic menu' @{ Before = 'acrylic-dismiss'; After = 'acrylic-dismiss'; Region = @(0.099,0.052,0.125,0.098); MinShare = 0.04 }
        New-Check 'same' 'Acrylic navigation card restored' @{ Before = 'acrylic-menu'; After = 'acrylic-dismiss'; Region = @(0.099,0.052,0.081,0.098); MaxShare = 0.001 }
        New-Check 'same' 'Acrylic balance card restored' @{ Before = 'acrylic-menu'; After = 'acrylic-dismiss'; Region = @(0.191,0.052,0.033,0.098); MaxShare = 0.001 }
        New-Check 'changed' 'the backdrop button changes the status bar' @{ Before = 'mica'; After = 'mica'; Region = @(0, 0.97, 0.4, 0.03); MinShare = 0.005 }
        New-Check 'shotsize' 'resize reaches the surface' @{ At = 'smaller'; Width = 1100; Height = 700 }
        New-Check 'drawn' 'frame after resize is drawn' @{ At = 'end' }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # Sales: filter box, deal inspection by Enter on the selected deal, live-feed toggle, the three tabs, resize.
    $pipe = @(0.02, 0.58, 0.96, 0.3)
    $plans += New-Plan 'sales-deals' 'sales_dashboard' 'Northstar Revenue Ops' -Tail 3.0 -Pace 1100 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'click' 'search' @{ X = 0.153; Y = 0.564 }
        New-Step 5.5 'text' 'filter' @{ Text = 'kestrel' }
        New-Step 9.0 'click' 'select-deal' @{ X = 0.15; Y = 0.639 }
        New-Step 13.0 'key' 'inspect' @{ Key = 'Enter' }
        New-Step 16.0 'key' 'close-inspect' @{ Key = 'Escape' }
        New-Step 19.0 'click' 'live-feed' @{ X = 0.729; Y = 0.129 }
        New-Step 23.0 'click' 'tab-pipeline' @{ X = 0.18; Y = 0.068 }
        New-Step 27.0 'click' 'tab-regional' @{ X = 0.28; Y = 0.068 }
        New-Step 31.0 'click' 'tab-overview' @{ X = 0.06; Y = 0.068 }
        New-Step 35.0 'resize' 'smaller' @{ Width = 1100; Height = 700 }
        New-Step 38.5 'mark' 'end'
    ) -Checks @(
        New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
        New-Check 'textheight' 'pipeline rows are legible' @{ At = 'start'; Region = $pipe; MinPixels = 8 }
        New-Check 'changed' 'typing in the box filters the pipeline' @{ Before = 'filter'; After = 'filter'; Region = $pipe; MinShare = 0.01 }
        New-Check 'changed' 'Enter on the selected deal inspects it in a dialog' @{ Before = 'inspect'; After = 'inspect'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.05 }
        New-Check 'changed' 'Escape closes the dialog' @{ Before = 'close-inspect'; After = 'close-inspect'; Region = @(0.25, 0.2, 0.5, 0.6); MinShare = 0.05 }
        New-Check 'changed' 'the live-feed toggle reports in the status bar' @{ Before = 'live-feed'; After = 'live-feed'; Region = @(0.6, 0.97, 0.4, 0.03); MinShare = 0.005 }
        New-Check 'changed' 'the Pipeline tab swaps the page' @{ Before = 'tab-pipeline'; After = 'tab-pipeline'; Region = @(0, 0.1, 1, 0.8); MinShare = 0.05 }
        New-Check 'changed' 'the Regional tab swaps it again' @{ Before = 'tab-regional'; After = 'tab-regional'; Region = @(0, 0.1, 1, 0.8); MinShare = 0.05 }
        New-Check 'changed' 'the Overview tab comes back' @{ Before = 'tab-overview'; After = 'tab-overview'; Region = @(0, 0.1, 1, 0.8); MinShare = 0.05 }
        New-Check 'shotsize' 'resize reaches the surface' @{ At = 'smaller'; Width = 1100; Height = 700 }
        New-Check 'drawn' 'frame after resize is drawn' @{ At = 'end' }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # System monitor: the engine's performance overlay faces on F3 (engine chord), the backdrop and theme
    # buttons, clear history, resize. Positions read off a 1180x760 readback taken after the layout fix.
    $plans += New-Plan 'monitor-faces' 'system_monitor' 'Pulse System Monitor' -Tail 2.5 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'chord' 'f3-first' @{ Chord = 'F3' }
        New-Step 4.0 'chord' 'f3-second' @{ Chord = 'F3' }
        New-Step 6.5 'chord' 'f3-third' @{ Chord = 'F3' }
        New-Step 9.0 'click' 'mica' @{ X = 0.418; Y = 0.089 }
        New-Step 11.0 'click' 'solid' @{ X = 0.492; Y = 0.089 }
        New-Step 13.0 'click' 'theme-next' @{ X = 0.723; Y = 0.089 }
        New-Step 15.0 'click' 'clear-history' @{ X = 0.777; Y = 0.089 }
        New-Step 17.0 'resize' 'smaller' @{ Width = 900; Height = 600 }
        New-Step 19.0 'mark' 'end'
    ) -Checks @(
        New-Check 'drawn' 'first frame is drawn' @{ At = 'start' }
        New-Check 'changed' 'F3 shows the first overlay face' @{ Before = 'f3-first'; After = 'f3-first'; Region = @(0.70, 0.80, 0.29, 0.16); MinShare = 0.002 }
        New-Check 'changed' 'F3 again shows the next face' @{ Before = 'f3-second'; After = 'f3-second'; Region = @(0.70, 0.80, 0.29, 0.16); MinShare = 0.002 }
        New-Check 'changed' 'F3 a third time moves the face on' @{ Before = 'f3-third'; After = 'f3-third'; Region = @(0.70, 0.80, 0.29, 0.16); MinShare = 0.002 }
        New-Check 'changed' 'the Mica button changes the status bar' @{ Before = 'mica'; After = 'mica'; Region = @(0, 0.96, 0.5, 0.04); MinShare = 0.005 }
        New-Check 'changed' 'the Solid button changes the status bar' @{ Before = 'solid'; After = 'solid'; Region = @(0, 0.96, 0.5, 0.04); MinShare = 0.005 }
        New-Check 'changed' 'the theme selector restyles the window' @{ Before = 'theme-next'; After = 'theme-next'; Region = @(0, 0, 1, 1); MinShare = 0.05 }
        New-Check 'content' 'Resized subsystem tree remains beside the metrics' @{ At = 'end'; Region = @(0.024,0.19,0.19,0.115); MinEdges = 100 }
        New-Check 'content' 'Resized backdrop diagnostics contain text above the status bar' @{ At = 'end'; Region = @(0.29,0.858,0.57,0.073); MinEdges = 200 }
        New-Check 'changed' 'Clear History empties the chart' @{ Before = 'clear-history'; After = 'clear-history'; Region = @(0.28, 0.3, 0.7, 0.35); MinShare = 0.002 }
        New-Check 'shotsize' 'resize reaches the surface' @{ At = 'smaller'; Width = 900; Height = 600 }
        New-Check 'drawn' 'frame after resize is drawn' @{ At = 'end' }
        New-Check 'stderrclean' 'stderr is clean' @{}
    )

    # The same filter click with the solid surface requested at launch, to tell a window with no OS backdrop from the acrylic one.
    $plans += New-Plan 'bank-solid-filters' 'acrylic_bank' 'Meridian Private Bank' -ExtraArgs @('--backdrop', 'solid') -Tail 3.0 -Pace 300 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'click' 'credits' @{ X = 0.424; Y = 0.244 }
        New-Step 4.5 'click' 'pending' @{ X = 0.546; Y = 0.244 }
        New-Step 7.5 'mark' 'end'
    ) -Checks @(
        New-Check 'changed' 'Credits filters the ledger' @{ Before = 'credits'; After = 'credits'; Region = @(0.20, 0.27, 0.53, 0.62); MinShare = 0.01 }
        New-Check 'changed' 'Pending filters it again' @{ Before = 'pending'; After = 'pending'; Region = @(0.20, 0.27, 0.53, 0.62); MinShare = 0.01 }
    )
    # Prove the edit via the saved task, in addition to the input's pixels.
    $plans += New-Plan 'hello-delete-undo' 'hello_desktop_app' 'Hello Horizon.UI' -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.0 'click' 'focus' @{ X = 0.24; Y = 0.214 }
        New-Step 2.0 'text' 'enter-text' @{ Text = 'restore this task' }
        New-Step 4.0 'chord' 'select' @{ Chord = 'Ctrl+A' }
        New-Step 5.5 'key' 'delete' @{ Key = 'Delete' }
        New-Step 7.5 'chord' 'undo' @{ Chord = 'Ctrl+Z' }
        New-Step 9.5 'key' 'add' @{ Key = 'Enter' }
        New-Step 11.5 'chord' 'save' @{ Chord = 'Ctrl+S' }
        New-Step 13.5 'key' 'close' @{ Key = 'Enter' }
    ) -Checks @(
        New-Check 'changed' 'Delete removes the selected input' @{ Before = 'delete'; After = 'delete'; Region = @(0.02, 0.187, 0.40, 0.055); MinShare = 0.01 }
        New-Check 'changed' 'Ctrl+Z restores text' @{ Before = 'undo'; After = 'undo'; Region = @(0.02, 0.187, 0.40, 0.055); MinShare = 0.005 }
        New-Check 'file' 'Saved task contains the restored text' @{ Path = 'Local\HelloDesktopApp\tasks.txt'; Contains = 'restore this task' }
        New-Check 'stderrclean' 'stderr is clean'
    )
    # The demo keeps its accounts and settlement queue entirely in memory.
    $plans += New-Plan 'bank-settlement' 'acrylic_bank' 'Meridian Private Bank' -ExtraArgs @('--backdrop','solid') -Pace 300 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'click' 'send' @{ X = 0.866; Y = 0.601 }
        New-Step 4.0 'mark' 'settled'
        New-Step 6.0 'click' 'select' @{ X = 0.40; Y = 0.329 }
        New-Step 8.0 'key' 'receipt' @{ Key = 'Enter' }
        New-Step 10.5 'key' 'close' @{ Key = 'Escape' }
    ) -Checks @(
        New-Check 'changed' 'Settlement inserts a new first ledger entry' @{ Before = 'send'; After = 'settled'; Region = @(0.203,0.313,0.52,0.031); MinShare = 0.04 }
        New-Check 'changed' 'Treasury balance reflects the credit' @{ Before = 'send'; After = 'settled'; Region = @(0.402,0.109,0.091,0.028); MinShare = 0.01 }
        New-Check 'same' 'Internal transfer preserves total balance' @{ Before = 'send'; After = 'settled'; Region = @(0.202,0.099,0.168,0.036); MaxShare = 0.0005 }
        New-Check 'changed' 'New transaction opens a receipt' @{ Before = 'receipt'; After = 'receipt'; Region = @(0.25,0.2,0.5,0.6); MinShare = 0.05 }
        New-Check 'changed' 'Escape closes the new receipt' @{ Before = 'close'; After = 'close'; Region = @(0.25,0.2,0.5,0.6); MinShare = 0.05 }
        New-Check 'stderrclean' 'stderr is clean'
    )
    # Compare body ink below the header to exclude a change of arrow alone.
    $plans += New-Plan 'bank-sort' 'acrylic_bank' 'Meridian Private Bank' -ExtraArgs @('--backdrop','solid') -Pace 300 -Steps @(
        New-Step 0.5 'mark' 'start'
        New-Step 1.5 'click' 'debits' @{ X = 0.484; Y = 0.244 }
        New-Step 4.5 'click' 'ascending' @{ X = 0.38; Y = 0.286 }
        New-Step 7.5 'click' 'descending' @{ X = 0.38; Y = 0.286 }
        New-Step 10.5 'click' 'context' @{ X = 0.40; Y = 0.364; Right = $true }
        New-Step 13.5 'key' 'dismiss' @{ Key = 'Escape' }
    ) -Checks @(
        New-Check 'changed' 'Sorting counterparties reorders debit rows' @{ Before = 'ascending'; After = 'ascending'; Region = @(0.22, 0.31, 0.48, 0.16); MinShare = 0.01 }
        New-Check 'changed' 'Reversing the sort changes the same rows' @{ Before = 'descending'; After = 'descending'; Region = @(0.22, 0.31, 0.48, 0.16); MinShare = 0.01 }
        New-Check 'changed' 'Right-click after sorting opens a popup' @{ Before = 'context'; After = 'context'; Region = @(0.32, 0.30, 0.45, 0.30); MinShare = 0.02 }
        New-Check 'stderrclean' 'stderr is clean'
    )
    # Compare under each menu, excluding the title bar and pointer hover.
    # Escape must remove the actual popup and restore the covered content.
    foreach ($case in @(
        @{ Name = 'hello-file'; Sample = 'hello_desktop_app'; Title = 'Hello Horizon.UI'; X = 0.057; Y = 0.024; Area = @(0.052,0.065,0.188,0.095) }
        @{ Name = 'bank-backdrop'; Sample = 'acrylic_bank'; Title = 'Meridian Private Bank'; X = 0.118; Y = 0.022; Area = @(0.099,0.052,0.125,0.098) }
        @{ Name = 'sales-dashboard'; Sample = 'sales_dashboard'; Title = 'Northstar Revenue Ops'; X = 0.057; Y = 0.021; Area = @(0.038,0.052,0.127,0.050) }
        @{ Name = 'monitor-menu'; Sample = 'system_monitor'; Title = 'Pulse System Monitor'; X = 0.060; Y = 0.024; Area = @(0.045,0.057,0.13,0.088) }
    )) {
        # A pixel restoration check requires a stationary background across the
        # whole popup. The bank's acrylic canvas continuously moves its blooms
        # in the gap between the navigation and balance cards (theme.rs).
        $menuArgs = @()
        if ($case.Name -eq 'bank-backdrop') { $menuArgs = @('--backdrop','solid') }
        $plans += New-Plan $case.Name $case.Sample $case.Title -ExtraArgs $menuArgs -Pace 250 -Steps @(
            New-Step 0.5 'mark' 'start'
            New-Step 1.5 'click' 'open' @{ X = $case.X; Y = $case.Y }
            New-Step 4.0 'key' 'dismiss' @{ Key = 'Escape' }
        ) -Checks @(
            New-Check 'changed' 'Opening the menu covers content beneath the bar' @{ Before = 'open'; After = 'open'; Region = $case.Area; MinShare = 0.04 }
            New-Check 'changed' 'Escape dismisses the menu' @{ Before = 'dismiss'; After = 'dismiss'; Region = $case.Area; MinShare = 0.04 }
            New-Check 'same' 'Covered content returns intact' @{ Before = 'open'; After = 'dismiss'; Region = $case.Area; MaxShare = 0.001 }
            New-Check 'stderrclean' 'stderr is clean'
        )
    }
    foreach ($plan in $plans) {
        if ($plan.Steps.Name -contains 'smaller') {
            $plan.Checks += New-Check 'content' 'Resized title remains legible between menu and caption controls' @{ At = 'end'; Region = @(0.412,0.005,0.18,0.038); MinEdges = 85 }
        }
    }
    return $plans
}
