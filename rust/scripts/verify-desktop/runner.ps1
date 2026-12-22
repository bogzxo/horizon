# Scenario runner for the desktop sample checks (dot-sourced by verify-desktop.ps1, after driver.ps1
# and images.ps1).
#
# One scenario is one fresh process of one sample, in its own unique run folder, with its own
# user-state folders (APPDATA and LOCALAPPDATA point inside the run folder), driven only through
# its own window. The engine writes real surface readbacks on a fixed cadence for the whole run
# (HORIZON_SCREENSHOT=<file>@<first>+<count>x<every>); every step the runner takes is marked with
# the wall-clock time it was taken, and every check compares the shots just before one mark with
# the first shot after another. Nothing is compared with a stored picture or a canned value.
#
# Times in a plan are seconds after the first shot of the run appeared. Text and shortcut chords are played
# by the engine's own input script, whose clock starts with the engine; the runner converts them
# with the engine time of the first shot, so a chord is in the plan with the same clock as a click.

$script:ShotEvery = 0.5
$script:ShotFirst = 1.0

function New-RunFolder {
    param([string]$Root, [string]$Sample)
    $stamp = (Get-Date).ToUniversalTime().ToString('yyyyMMdd-HHmmss')
    $id = [guid]::NewGuid().ToString('N').Substring(0, 8)
    $dir = Join-Path $Root "$stamp-$id\$Sample"
    New-Item -ItemType Directory -Path $dir -Force | Out-Null
    foreach ($sub in 'state\Roaming', 'state\Local', 'shots') {
        New-Item -ItemType Directory -Path (Join-Path $dir $sub) -Force | Out-Null
    }
    return (Get-Item -LiteralPath $dir).FullName
}

function ConvertTo-InputScript {
    # Plan text and chords as engine input-script lines. Engine time of a plan time t is First + t + lead.
    param($Plan, [double]$Lead = 0.25)
    $lines = @()
    foreach ($step in $Plan.Steps) {
        if ($step.Kind -in 'chord','text') {
            $engine = $script:ShotFirst + $step.At + $Lead
            $argument = if ($step.Kind -eq 'text') { $step.Text } else { $step.Chord }
            $lines += [string]::Format([Globalization.CultureInfo]::InvariantCulture, '{0:0.00} {1} {2}', $engine, $step.Kind, $argument)
        }
    }
    return $lines
}

function Start-Sample {
    param($Plan, [string]$Exe, [string]$Dir, [int]$Shots)
    $shotFile = Join-Path $Dir 'shots\run.png'
    $stderr = Join-Path $Dir 'stderr.log'
    $stdout = Join-Path $Dir 'stdout.log'
    $saved = @{}
    $names = @('WGPU_BACKEND', 'HORIZON_GPU_TEST', 'USERPROFILE', 'HOME', 'TEMP', 'TMP', 'HORIZON_DESKTOP_TRACE', 'APPDATA', 'LOCALAPPDATA', 'HORIZON_SCREENSHOT', 'HORIZON_INPUT_SCRIPT', 'HORIZON_QUIT_AFTER', 'HORIZON_VSYNC', 'HORIZON_LOG_LOOPS')
    foreach ($n in $names) { $saved[$n] = [Environment]::GetEnvironmentVariable($n, 'Process') }
    try {
        [Environment]::SetEnvironmentVariable('HORIZON_DESKTOP_TRACE', '1', 'Process')
        if ($Backend -ne 'inherit') {
            $requested = if ($Backend -ne 'default') { $Backend } else { $null }
            [Environment]::SetEnvironmentVariable('WGPU_BACKEND', $requested, 'Process')
            [Environment]::SetEnvironmentVariable('HORIZON_GPU_TEST', '1', 'Process')
        }
        foreach ($name in 'USERPROFILE', 'HOME', 'TEMP', 'TMP') {
            $folder = Join-Path $Dir 'state\Profile'
            [void][IO.Directory]::CreateDirectory($folder)
            [Environment]::SetEnvironmentVariable($name, $folder, 'Process')
        }
        [Environment]::SetEnvironmentVariable('APPDATA', (Join-Path $Dir 'state\Roaming'), 'Process')
        [Environment]::SetEnvironmentVariable('LOCALAPPDATA', (Join-Path $Dir 'state\Local'), 'Process')
        foreach ($n in 'HORIZON_QUIT_AFTER', 'HORIZON_VSYNC', 'HORIZON_LOG_LOOPS', 'HORIZON_SCREENSHOT', 'HORIZON_INPUT_SCRIPT') {
            [Environment]::SetEnvironmentVariable($n, $null, 'Process')
        }
        if ($Shots -gt 0) {
            $spec = [string]::Format([Globalization.CultureInfo]::InvariantCulture, '{0}@{1}+{2}x{3}', $shotFile, $script:ShotFirst, $Shots, $script:ShotEvery)
            [Environment]::SetEnvironmentVariable('HORIZON_SCREENSHOT', $spec, 'Process')
        }
        $chords = @(ConvertTo-InputScript $Plan)
        if ($chords.Count -gt 0) {
            $path = Join-Path $Dir 'input.script'
            [IO.File]::WriteAllLines($path, [string[]]$chords, [Text.UTF8Encoding]::new($false))
            [Environment]::SetEnvironmentVariable('HORIZON_INPUT_SCRIPT', $path, 'Process')
        }
        $arguments = @($Plan.Args)
        if ($Plan.LogLoops) { $arguments += @('--log-loops', "$($Plan.LogLoops)") }
        $start = Get-Date
        if ($arguments.Count -gt 0) {
            $process = Start-Process -FilePath $Exe -ArgumentList $arguments -WorkingDirectory $Dir -PassThru `
                -RedirectStandardOutput $stdout -RedirectStandardError $stderr
        } else {
            $process = Start-Process -FilePath $Exe -WorkingDirectory $Dir -PassThru `
                -RedirectStandardOutput $stdout -RedirectStandardError $stderr
        }
        # Start-Process on Windows PowerShell can lose the exit status when
        # the last process handle is closed. Retain it before the window opens.
        $handle = $process.Handle
        return [pscustomobject]@{ Handle = $handle; CloseReason = 'No close attempted'; ExitStatus = $null; Process = $process; Started = $start; Dir = $Dir; Stderr = $stderr; Stdout = $stdout }
    } finally {
        foreach ($n in $names) { [Environment]::SetEnvironmentVariable($n, $saved[$n], 'Process') }
    }
}

function Get-ShotFiles {
    param([string]$Dir, [datetime]$NotBefore)
    $all = Get-ChildItem -LiteralPath (Join-Path $Dir 'shots') -Filter 'run_*.png' -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTime -ge $NotBefore -and $_.Length -gt 0 } | Sort-Object Name
    return @($all)
}

function Wait-FirstShot {
    param($Run, [double]$TimeoutSeconds = 40)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    while ($clock.Elapsed.TotalSeconds -lt $TimeoutSeconds) {
        if ($Run.Process.HasExited) { return $null }
        $files = @(Get-ShotFiles $Run.Dir $Run.Started.AddSeconds(-1))
        if ($files.Count -gt 0) { return $files[0] }
        Start-Sleep -Milliseconds 100
    }
    return $null
}

function Resolve-Client {
    # Client pixel for a fraction pair of the window's client area at this moment.
    param($Hwnd, [int[]]$Roots, [double]$Fx, [double]$Fy)
    $size = [HorizonDesktopDriver]::ClientSize($Hwnd, $Roots)
    return @([int][Math]::Round($Fx * $size[0]), [int][Math]::Round($Fy * $size[1]), $size[0], $size[1])
}

function Invoke-PlanSteps {
    # Runs the plan's steps against the live window. Returns the marks (name -> wall time) and a log.
    param($Plan, $Run, $Hwnd, [datetime]$Anchor)
    $roots = @($Run.Process.Id)
    $marks = @{}
    $failedSteps = @()
    $previous = $null
    # Engine-clock inputs cannot be postponed by the window driver.
    $remainingScript = @($Plan.Steps | Where-Object { $_.Kind -in 'text','chord' }).Count
    $barriers = @($Plan.Checks | Where-Object { $_.Type -in 'changed','same' } | ForEach-Object { $_.After })
    $log = New-Object System.Collections.Generic.List[string]
    foreach ($step in $Plan.Steps) {
        $due = $Anchor.AddSeconds($step.At)
        $wait = ($due - (Get-Date)).TotalMilliseconds
        if ($wait -gt 0) { Start-Sleep -Milliseconds ([int]$wait) }
        if ($Run.Process.HasExited) { $failedSteps += $step.Name; $log.Add("process exited before step '$($step.Name)'"); break }
        # A slow button release can consume the interval before the next action.
        # Preserve the same 900 ms cutoff and require an on-disk frame before advancing.
        if (!$remainingScript -and $previous -in $barriers -and $step.Kind -ne 'mark') {
            $release = $marks["released-$previous"]
            $clock = [Diagnostics.Stopwatch]::StartNew()
            do {
                $files = @(Get-ShotFiles $Run.Dir $Run.Started)
                $shot = Select-ShotAfter $files $release
                if ($shot) { break }
                Start-Sleep -Milliseconds 60
            } while (!$Run.Process.HasExited -and $clock.Elapsed.TotalSeconds -lt 5)
            if (!$shot) {
                $failedSteps += $previous
                $log.Add("No settled readback after $previous, stopping before $($step.Name)")
                break
            }
            $log.Add("settled $previous release=$($release.ToUniversalTime().ToString('o')) shot=$($shot.Name) written=$($shot.LastWriteTimeUtc.ToString('o'))")
        }
        if ($step.Kind -in 'text','chord') { $remainingScript-- }
        $marks[$step.Name] = Get-Date
        $log.Add(("step {0} kind={1} utc={2}" -f $step.Name, $step.Kind, $marks[$step.Name].ToUniversalTime().ToString('o')))
        if ($previous -and $step.Kind -ne 'mark') {
            $marks["next-$previous"] = $marks[$step.Name]
        }
        if ($step.Kind -ne 'mark') { $previous = $step.Name }
        $ok = $true
        switch ($step.Kind) {
            'mark' { }
            'chord' { }   # played by the engine's input script, the mark is when it was due
            'click' {
                $p = Resolve-Client $Hwnd $roots $step.X $step.Y
                $ok = [HorizonDesktopDriver]::Click($Hwnd, $roots, $p[0], $p[1], [bool]$step.Right, $Plan.Pace, $Plan.Pace)
                $log.Add(("click '{0}' at {1},{2} of {3}x{4}: {5}" -f $step.Name, $p[0], $p[1], $p[2], $p[3], $ok))
            }
            'dblclick' {
                $p = Resolve-Client $Hwnd $roots $step.X $step.Y
                $ok = [HorizonDesktopDriver]::Click($Hwnd, $roots, $p[0], $p[1], $false, 30, 30)
                Start-Sleep -Milliseconds 120
                $ok = $ok -and [HorizonDesktopDriver]::Click($Hwnd, $roots, $p[0], $p[1], $false, 30, 30)
                $log.Add(("doubleclick '{0}' at {1},{2} of {3}x{4}: {5}" -f $step.Name, $p[0], $p[1], $p[2], $p[3], $ok))
            }
            'text' { $log.Add(("engine text '{0}' ({1} chars)" -f $step.Name, $step.Text.Length)) }
            'key' {
                $vk = [HorizonDesktopDriver]::MapKey($step.Key)
                $ok = ($vk -ne 0) -and [HorizonDesktopDriver]::Key($Hwnd, $roots, $vk, [HorizonDesktopDriver]::IsExtended($step.Key))
                $log.Add(("key '{0}' {1}: {2}" -f $step.Name, $step.Key, $ok))
            }
            'resize' {
                $ok = [HorizonDesktopDriver]::Resize($Hwnd, $roots, [int]$step.Width, [int]$step.Height)
                $log.Add(("resize '{0}' to {1}x{2}: {3}" -f $step.Name, $step.Width, $step.Height, $ok))
            }
            'print' {
                $path = Join-Path $Run.Dir ("print_{0}.png" -f $step.Name)
                $ok = [HorizonDesktopDriver]::Print($Hwnd, $roots, $path)
                $log.Add(("print '{0}': {1}" -f $step.Name, $ok))
            }
            default { throw "unknown step kind $($step.Kind)" }
        }
        if (-not $ok) { $failedSteps += $step.Name }
        # A slow click can still be hovering at the original mark + 0.9 s.
        # Compare from before pointer motion to after the actual button release.
        $marks["released-$($step.Name)"] = Get-Date
    }
    return [pscustomobject]@{ Marks = $marks; Log = $log; FailedSteps = $failedSteps }
}

function Select-ShotBefore {
    param($Files, [datetime]$Mark)
    $pick = $null
    foreach ($f in $Files) { if ($f.LastWriteTime -le $Mark) { $pick = $f } }
    return $pick
}

function Select-ShotAfter {
    param($Files, [datetime]$Mark, [double]$Settle = 0.9)
    $cut = $Mark.AddSeconds($Settle)
    foreach ($f in $Files) { if ($f.LastWriteTime -ge $cut) { return $f } }
    return $null
}

# Match whole UTF-8 tasks. A substring test misses duplicate final keystrokes.
function Read-TaskRows {
    param([string]$Path)
    $bytes = [IO.File]::ReadAllBytes($Path)
    $utf8 = [Text.UTF8Encoding]::new($false, $true)
    $offset = [Array]::IndexOf($bytes, [byte]10) + 1
    if ($offset -lt 1 -or $utf8.GetString($bytes, 0, $offset - 1) -cne 'Horizon tasks 1') { throw 'bad task header' }
    while ($offset -lt $bytes.Length) {
        $end = [Array]::IndexOf($bytes, [byte]10, $offset)
        if ($end -le $offset) { throw 'missing task byte length' }
        $size = $utf8.GetString($bytes, $offset, $end - $offset)
        if ($size -notmatch '^[0-9]+$') { throw 'invalid task byte length' }
        $offset = $end + 1
        $utf8.GetString($bytes, $offset, [int]$size)
        $offset += [int]$size
    }
}

function Test-Checks {
    # Evaluates a plan's checks. Each result is a PSCustomObject (Name, Passed, Detail).
    param($Plan, $Run, $Files, $Marks, $Hwnd)
    $results = New-Object System.Collections.Generic.List[object]
    $cache = @{}
    $load = { param($f) if (-not $cache.ContainsKey($f.FullName)) { $cache[$f.FullName] = Read-Shot $f.FullName }; $cache[$f.FullName] }
    foreach ($c in $Plan.Checks) {
        $ok = $false; $detail = ''
        try {
            switch ($c.Type) {
                'drawn' {
                    $f = Select-ShotAfter $Files $Marks[$c.At] 0.6
                    if (-not $f) { $detail = "no shot after '$($c.At)'" }
                    else {
                        $problems = @(Test-ShotLooksDrawn (& $load $f))
                        $ok = $problems.Count -eq 0
                        $detail = if ($ok) { "$($f.Name) drawn" } else { "$($f.Name): " + ($problems -join '; ') }
                    }
                }
                'changed' {
                    $b = Select-ShotBefore $Files $Marks[$c.Before]
                    $a = Select-ShotAfter $Files $Marks["released-$($c.After)"]
                    $next = $Marks["next-$($c.After)"]
                    if ($a -and $next -and $a.LastWriteTime -ge $next) { throw "No settled frame before the next action after $($c.After)" }
                    if (-not $b -or -not $a) { $detail = "missing shot (before=$($b.Name) after=$($a.Name))" }
                    else {
                        $d = Get-ShotDiff (& $load $b) (& $load $a) $c.Region
                        $min = if ($c.MinShare) { $c.MinShare } else { 0.002 }
                        $ok = $d.Share -ge $min
                        $detail = ('{0} -> {1}: {2:P2} of the region changed (needs {3:P2})' -f $b.Name, $a.Name, $d.Share, $min)
                    }
                }
                'same' {
                    $b = Select-ShotBefore $Files $Marks[$c.Before]
                    $a = Select-ShotAfter $Files $Marks["released-$($c.After)"]
                    $next = $Marks["next-$($c.After)"]
                    if ($a -and $next -and $a.LastWriteTime -ge $next) { throw "No settled frame before the next action after $($c.After)" }
                    if (-not $b -or -not $a) { $detail = "missing shot (before=$($b.Name) after=$($a.Name))" }
                    else {
                        $d = Get-ShotDiff (& $load $b) (& $load $a) $c.Region
                        $max = if ($null -ne $c.MaxShare) { $c.MaxShare } else { 0.0005 }
                        $ok = $d.Share -le $max
                        $detail = ('{0} -> {1}: {2:P3} of the region changed (allows {3:P3})' -f $b.Name, $a.Name, $d.Share, $max)
                    }
                }
                'content' {
                    $f = Select-ShotAfter $Files $Marks[$c.At] 0.6
                    if (-not $f) { $detail = "no shot after '$($c.At)'" }
                    else {
                        $n = Get-ShotEdges (& $load $f) $c.Region
                        $ok = $n -ge $c.MinEdges
                        $detail = ("{0}: {1} edge steps in the region (needs {2})" -f $f.Name, $n, $c.MinEdges)
                    }
                }
                'textheight' {
                    # The smallest line of text in a region must be tall enough to read.
                    $f = Select-ShotAfter $Files $Marks[$c.At] 0.6
                    if (-not $f) { $detail = "no shot after '$($c.At)'" }
                    else {
                        $r = Get-ShotTextRuns (& $load $f) $c.Region
                        $ok = $r.Runs -gt 0 -and $r.MinRun -ge $c.MinPixels
                        $detail = ("{0}: {1} text lines, shortest {2} px, tallest {3} px (needs >= {4} px)" -f $f.Name, $r.Runs, $r.MinRun, $r.MaxRun, $c.MinPixels)
                    }
                }
                'printchanged' {
                    # Two compositor views of the window taken by 'print' steps, with no readback schedule running.
                    $pa = Join-Path $Run.Dir ('print_{0}.png' -f $c.Before)
                    $pb = Join-Path $Run.Dir ('print_{0}.png' -f $c.After)
                    if (-not (Test-Path -LiteralPath $pa) -or -not (Test-Path -LiteralPath $pb)) { $detail = 'a print step produced no picture' }
                    else {
                        $sa = Read-Shot $pa; $sb = Read-Shot $pb
                        $drawn = @(Test-ShotLooksDrawn $sb)
                        $d = Get-ShotDiff $sa $sb $c.Region
                        $min = if ($c.MinShare) { $c.MinShare } else { 0.002 }
                        $ok = ($d.Share -ge $min) -and ($drawn.Count -eq 0)
                        $detail = ('{0:P2} of the region changed (needs {1:P2}); second picture drawn: {2}' -f $d.Share, $min, ($drawn.Count -eq 0))
                    }
                }
                'file' {
                    $path = Join-Path (Join-Path $Run.Dir 'state') $c.Path
                    if (-not (Test-Path -LiteralPath $path)) { $detail = "missing $($c.Path)" }
                    else {
                        $item = Get-Item -LiteralPath $path
                        $rows = @(Read-TaskRows $path)
                        $fresh = $item.LastWriteTime -ge $Run.Started
                        $has = ($null -eq $c.Contains) -or ($rows -ccontains $c.Contains)
                        $ok = $fresh -and $has
                        $detail = "$($c.Path): written during this run=$fresh, contains '$($c.Contains)'=$has"
                    }
                }
                'size' {
                    $size = [HorizonDesktopDriver]::ClientSize($Hwnd, @($Run.Process.Id))
                    $ok = ($size[0] -eq $c.Width -and $size[1] -eq $c.Height)
                    $detail = "client $($size[0])x$($size[1]), expected $($c.Width)x$($c.Height)"
                }
                'shotsize' {
                    # The first readback of the new size can come a second or more after the request, while the
                    # window re-lays out, so look at what the next six seconds wrote.
                    $limit = $Marks[$c.At].AddSeconds(6)
                    $sizes = @()
                    $found = $null
                    foreach ($f in $Files) {
                        if ($f.LastWriteTime -lt $Marks[$c.At] -or $f.LastWriteTime -gt $limit) { continue }
                        $s = Get-ShotStats (& $load $f)
                        $sizes += "$($s.Width)x$($s.Height)"
                        if ($s.Width -eq $c.Width -and $s.Height -eq $c.Height -and -not $found) { $found = $f }
                    }
                    $ok = [bool]$found
                    $detail = if ($found) { "$($found.Name) is $($c.Width)x$($c.Height)" } else { "no readback of $($c.Width)x$($c.Height) in 6 s; sizes seen: " + (($sizes | Select-Object -Unique) -join ', ') }
                }
                'stderrclean' {
                    $text = if (Test-Path -LiteralPath $Run.Stderr) { Get-Content -LiteralPath $Run.Stderr -Raw } else { '' }
                    $bad = @()
                    foreach ($pattern in 'panicked', 'fallback', 'Fallback', 'failed to', 'not supported') {
                        if ($text -and $text.Contains($pattern)) { $bad += $pattern }
                    }
                    $ok = $bad.Count -eq 0
                    $detail = if ($ok) { 'no panic, fallback or failure line on stderr' } else { 'stderr mentions: ' + ($bad -join ', ') }
                }
                default { throw "unknown check type $($c.Type)" }
            }
        } catch {
            $ok = $false
            $detail = "check threw: $($_.Exception.Message)"
        }
        $results.Add([pscustomobject]@{ Name = $c.Name; Passed = $ok; Detail = $detail })
    }
    return $results
}

function Stop-Sample {
    param($Run, $Hwnd)
    $roots = @($Run.Process.Id)
    $posted = $false
    $graceful = $false
    $forced = $false
    if ($Run.Process.HasExited) {
        $Run.CloseReason = 'Process exited before WM_CLOSE'
    } elseif (-not $Hwnd) {
        $Run.CloseReason = 'No owned window for WM_CLOSE'
    } else {
        $posted = [HorizonDesktopDriver]::Close($Hwnd, $roots)
        if (-not $posted) { $Run.CloseReason = 'WM_CLOSE was rejected' }
        elseif (-not $Run.Process.WaitForExit(10000)) { $Run.CloseReason = 'WM_CLOSE timed out after 10 seconds' }
        else { $graceful = $true; $Run.CloseReason = 'Exited after WM_CLOSE' }
    }
    if (-not $Run.Process.HasExited) {
        # Kill only through the original child object so PID reuse cannot
        # redirect cleanup to an unrelated process.
        $forced = $true
        try { $Run.Process.Kill() } catch {
            if (-not $Run.Process.HasExited) { $Run.CloseReason += "; cleanup error $($_.Exception.Message)" }
        }
        if (-not $Run.Process.WaitForExit(4000)) {
            $Run.CloseReason += '; child still active'
            return $false
        }
        $Run.CloseReason += '; forced cleanup'
    }
    $code = [uint32]0
    if (-not [HorizonDesktopDriver]::GetExitCodeProcess($Run.Handle, [ref]$code)) {
        $Run.CloseReason += '; GetExitCodeProcess failed'
        return $false
    }
    $Run.ExitStatus = $code
    return ($graceful -and -not $forced -and $code -eq 0)
}

function Invoke-Scenario {
    # Runs one plan end to end. Returns an object with Name, Passed, Results, Notes.
    param($Plan, [string]$Exe, [string]$Root, [string]$ReferenceDir = '')
    $dir = New-RunFolder $Root $Plan.Name
    $last = ($Plan.Steps | Measure-Object -Property At -Maximum).Maximum
    $shots = if ($Plan.NoShots) { 0 } else { [int][Math]::Ceiling(($last + $Plan.Tail + 2) / $script:ShotEvery) }
    $notes = New-Object System.Collections.Generic.List[string]
    $results = New-Object System.Collections.Generic.List[object]
    $posted = @()
    $run = Start-Sample $Plan $Exe $dir $shots
    $hwnd = $null
    try {
        $hwnd = Wait-OwnedWindow @($run.Process.Id) 40
        if (-not $hwnd) {
            $results.Add([pscustomobject]@{ Name = 'window appears'; Passed = $false; Detail = 'no visible window of the started process' })
            return [pscustomobject]@{ Name = $Plan.Name; Passed = $false; Results = $results; Notes = $notes; Dir = $dir }
        }
        $title = [HorizonDesktopDriver]::Title($hwnd)
        $results.Add([pscustomobject]@{ Name = 'window appears'; Passed = ($title -eq $Plan.Title); Detail = "title '$title', expected '$($Plan.Title)'" })

        $anchor = Get-Date
        if ($shots -gt 0) {
            $first = Wait-FirstShot $run 40
            if (-not $first) {
                $results.Add([pscustomobject]@{ Name = 'first frame captured'; Passed = $false; Detail = 'no readback file appeared' })
                return [pscustomobject]@{ Name = $Plan.Name; Passed = $false; Results = $results; Notes = $notes; Dir = $dir }
            }
            $anchor = $first.LastWriteTime
            $notes.Add("anchor: first readback $($first.Name)")
        }
        $played = Invoke-PlanSteps $Plan $run $hwnd $anchor
        $results.Add([pscustomobject]@{
            Name = 'All window operations accepted'
            Passed = $played.FailedSteps.Count -eq 0
            Detail = if ($played.FailedSteps.Count) { 'Failed steps ' + ($played.FailedSteps -join ', ') } else { 'No failed window operations' }
        })
        foreach ($l in $played.Log) {
            $notes.Add($l)
            if ($l -match "^click '.*' at (\d+),(\d+) of ") { $posted += "$($Matches[1]),$($Matches[2])" }
        }
        $tail = $anchor.AddSeconds($last + $Plan.Tail)
        $wait = ($tail - (Get-Date)).TotalMilliseconds
        if ($wait -gt 0) { Start-Sleep -Milliseconds ([int]$wait) }
        $files = @(Get-ShotFiles $dir $run.Started.AddSeconds(-1))
        $notes.Add("readbacks written: $($files.Count)")
        foreach ($r in (Test-Checks $Plan $run $files $played.Marks $hwnd)) { $results.Add($r) }
        if ($Plan.Reference -and $ReferenceDir) {
            $ref = Join-Path $ReferenceDir $Plan.Reference
            $mine = Select-ShotAfter $files $played.Marks['start'] 0.6
            if (-not (Test-Path -LiteralPath $ref) -or -not $mine) {
                $results.Add([pscustomobject]@{ Name = 'text size against the C# capture'; Passed = $false; Detail = "missing reference $ref or readback" })
            } else {
                $a = Get-ShotTextSummary (Read-Shot $ref)
                $b = Get-ShotTextSummary (Read-Shot $mine.FullName)
                $side = Join-Path $dir 'side-by-side.png'
                Save-SideBySide $ref $mine.FullName $side
                $same = ((Read-Shot $ref).Width -eq (Read-Shot $mine.FullName).Width) -and ((Read-Shot $ref).Height -eq (Read-Shot $mine.FullName).Height)
                $okText = ($b.Under9 -le $a.Under9 + 2) -and ($b.Median -ge $a.Median - 1)
                $results.Add([pscustomobject]@{
                    Name = 'text size against the C# capture'; Passed = ($okText -and $same)
                    Detail = ("same size as the reference: {0}; C# lines {1}, shortest {2} px, median {3}, under 9 px {4}; Rust lines {5}, shortest {6} px, median {7}, under 9 px {8}; picture {9}" -f $same, $a.Lines, $a.Shortest, $a.Median, $a.Under9, $b.Lines, $b.Shortest, $b.Median, $b.Under9, $side)
                })
            }
        }
    } catch {
        $results.Add([pscustomobject]@{ Name = 'scenario completed'; Passed = $false; Detail = "$($_.Exception.Message) at $($_.InvocationInfo.PositionMessage)" })
    } finally {
        $clean = Stop-Sample $run $hwnd
        if (-not $clean) { $notes.Add($run.CloseReason) }
        $closeResult = [pscustomobject]@{ Name = 'window closes on a close request'; Passed = [bool]$clean; Detail = "$($run.CloseReason), exit code $($run.ExitStatus)" }
        $results.Add($closeResult)
        $notes.Add("pid=$($run.Process.Id) backend request=$Backend")
        $run.Process.Dispose()
        if ($Backend -ne 'inherit') {
            $devices = @(Get-Content -LiteralPath $run.Stderr -Encoding UTF8 | Where-Object { $_ -match '^HORIZON_GPU_DEVICE .* backend=\w+ type=' })
            $wrong = @($devices | Where-Object { $_ -notmatch " backend=$Backend type=" })
            $results.Add([pscustomobject]@{
                Name = 'adapter announced for requested backend'
                Passed = $devices.Count -gt 0 -and ($Backend -eq 'default' -or !$wrong.Count)
                Detail = if ($devices.Count) { $devices -join ', ' } else { "No adapter announcement for $Backend" }
            })
        }
        # Read only after the child exits. Posted messages can succeed even
        # when the host never delivers a matching event to the scene.
        $expectedClicks = @($Plan.Steps | Where-Object { $_.Kind -eq 'click' }).Count
        $expectedText = @($Plan.Steps | Where-Object { $_.Kind -eq 'text' })
        if ($expectedClicks -or $expectedText.Count) {
            $trace = @(Get-Content -LiteralPath $run.Stderr -Encoding UTF8)
            $downs = @($trace | Where-Object { $_ -match '^desktop pointer Down (Left|Right) ' }).Count
            $ups = @($trace | Where-Object { $_ -match '^desktop pointer Up (Left|Right) ' }).Count
            # Counts alone can hide a cursor move between a press and its release.
            $endpoints = @($trace | ForEach-Object {
                if ($_ -match '^desktop pointer (Down|Up) (Left|Right) at=Vec2\((-?\d+)(?:\.0+)?, (-?\d+)(?:\.0+)?\)') {
                    "$($Matches[1]) $($Matches[3]),$($Matches[4])"
                }
            })
            $expected = @($posted | ForEach-Object { "Down $_"; "Up $_" })
            $results.Add([pscustomobject]@{
                Name = 'Posted click endpoints match scene coordinates'
                Passed = $posted.Count -eq $expectedClicks -and ($endpoints -join '|') -ceq ($expected -join '|')
                Detail = "expected [$($expected -join ' / ')], observed [$($endpoints -join ' / ')]"
            })
            $payloads = @($trace | Where-Object { $_ -match '^desktop text bytes=' } | ForEach-Object {
                if ($_ -match '^desktop text bytes=([0-9]+) ') { [int]$Matches[1] }
            })
            $wanted = @($expectedText | ForEach-Object { [Text.Encoding]::UTF8.GetByteCount($_.Text) })
            $results.Add([pscustomobject]@{
                Name = 'Posted clicks reached the scene and text arrived once per scripted entry'
                Passed = $downs -eq $expectedClicks -and $ups -eq $expectedClicks -and ($payloads -join ',') -eq ($wanted -join ',')
                Detail = "expected $expectedClicks clicks, observed $downs down and $ups up, text byte lengths [$($payloads -join ',')] expected [$($wanted -join ',')] in $($run.Stderr)"
            })
        }
    }
    $passed = -not ($results | Where-Object { -not $_.Passed })
    return [pscustomobject]@{ Name = $Plan.Name; Passed = [bool]$passed; Results = $results; Notes = $notes; Dir = $dir }
}
