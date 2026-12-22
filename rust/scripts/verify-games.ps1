# Native, process-local workflow checks. Run from PowerShell on Windows.
[CmdletBinding()]
param(
    [string] $Evidence = (Join-Path $env:LOCALAPPDATA ("HorizonGames\" + (Get-Date -Format yyyyMMdd-HHmmss))),
    [string] $Target = (Join-Path $env:LOCALAPPDATA 'HorizonNativePhase1'),
    [ValidateSet('verify','scenarios','pickup','hello_game','gameplay2d','three_body')]
    [string[]] $Cases = @('verify','scenarios','pickup','hello_game','gameplay2d','three_body'),
    [int] $TimeoutSeconds = 100
)
$ErrorActionPreference = 'Stop'
if (Test-Path -LiteralPath $Evidence) { throw "Choose a new evidence directory: $Evidence" }
$Evidence = (New-Item -ItemType Directory -Path $Evidence).FullName
Write-Output "Evidence $Evidence"
if (-not ('GamesWindow' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System;
using System.Drawing;
using System.Runtime.InteropServices;
public static class GamesWindow {
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int w, int ht, uint flags);
    public static bool Resize(IntPtr h, uint id, bool compact) {
        uint pid;
        return h != IntPtr.Zero && GetWindowThreadProcessId(h, out pid)!=0 && pid==id &&
            SetWindowPos(h,IntPtr.Zero,0,0,compact ? 776 : 1040,compact ? 559 : 712,0x4016); // asynchronous, no move, z-order or activation
    }
    public static double[] Read(string file, string previous) {
        using (var a = new Bitmap(file))
        using (var b = previous==null || previous=="" ? null : new Bitmap(previous)) {
            int w=a.Width,h=a.Height;
            long count=0, bright=0, delta=0, top=0, changed=0, edges=0, blue=0, sx=0, sy=0;
            int low=255,high=0;
            bool same=b!=null && w==b.Width && h==b.Height;
            for(int y=0;y<h;y+=3) for(int x=0;x<w;x+=3) {
                var p=a.GetPixel(x,y);
                int v=Math.Max(p.R,Math.Max(p.G,p.B));
                if(y<h/5 && v>125) top++;
                if(y<h/5 || y>=h*9/10 || x<w/6 || x>=w*5/6) continue;
                if(x+3<w) {
                    var r=a.GetPixel(x+3,y);
                    if(Math.Abs(p.R-r.R)+Math.Abs(p.G-r.G)+Math.Abs(p.B-r.B)>15) edges++;
                }
                if(p.B>200 && p.R<90) {blue++;sx+=x;sy+=y;}
                count++;
                low=Math.Min(low,v); high=Math.Max(high,v);
                if(v>64) bright++;
                if(same) {
                    var q=b.GetPixel(x,y);
                    int d=Math.Abs(p.R-q.R)+Math.Abs(p.G-q.G)+Math.Abs(p.B-q.B);
                    delta+=d;
                    if(d>18) changed++;
                }
            }
            return new double[] {w,h,high-low,bright,top,same?changed:-1,same?(double)delta/count:-1,edges,
                blue>0?(double)sx/blue:-1,blue>0?(double)sy/blue:-1};
        }
    }
}
"@
}
$plans = @{
    # Leave a capture-free interval around the two holds and the pickup.
    pickup = @('1.0 hold key:D 0.53','1.85 hold key:W 0.30')
    hello_game = @('1.2 hold key:D 0.53','2.2 hold key:W 0.34','4.2 tap key:F','6.2 tap key:F','8.8 hold key:A 1.5')
    gameplay2d = @('1.2 hold key:D 1.5','3.2 tap key:L','4.2 tap key:L','4.8 tap key:Space','5.2 tap key:F','6.2 tap key:F','8.8 hold key:W 1.5','9.7 tap key:Space')
    scenarios = @('0.2 tap key:Space','1.3 tap key:S','2.3 tap key:2','3.3 tap key:L','4.3 tap key:5','5.3 tap key:3','6.3 tap key:P','8.5 tap key:R','9.6 tap key:P')
    three_body = @('2.2 tap key:Space','4.2 tap key:G','4.4 tap key:V','4.6 tap key:I','5.2 tap key:Space','6.2 tap key:H','7.2 tap key:3','8.2 tap key:O','9.2 tap key:F')
}
$failed = @()
foreach ($case in $Cases) {
    $dir = (New-Item -ItemType Directory -Path (Join-Path $Evidence $case)).FullName
    $app = if ($case -in 'verify','scenarios') {'three_body'} elseif ($case -eq 'pickup') {'hello_game'} else {$case}
    $exe = Join-Path $Target "debug\examples\$app.exe"
    $resizeAfter = if ($case -eq 'pickup') {2} else {8}
    $p = $null
    $desktop = [Threading.Mutex]::new($false, 'Local\HorizonPhase1LiveDesktop')
    $acquired = $false
    try {
        $start = New-Object Diagnostics.ProcessStartInfo
        $start.FileName = $exe
        $start.WorkingDirectory = $dir
        $start.UseShellExecute = $false
        $start.CreateNoWindow = $true
        $start.RedirectStandardOutput = $true
        $start.RedirectStandardError = $true
        foreach ($key in 'HORIZON_INPUT_SCRIPT','HORIZON_SCREENSHOT','HORIZON_QUIT_AFTER','HORIZON_LOG_LOOPS','HORIZON_EDITOR_BRIDGE') { $start.EnvironmentVariables.Remove($key) }
        if ($case -eq 'verify') { $start.Arguments = '--verify' }
        else {
            if ($case -in 'three_body','scenarios') { $start.Arguments = '--select A' }
            if ($case -eq 'scenarios') {
                [void](New-Item -ItemType Directory "$dir\Scenarios")
                'let scenario = { bodies: [] };' | Set-Content "$dir\Scenarios\zz-damaged.hor" -Encoding ascii
            }
            # Defer actions and captures equally so shader creation and initial
            # window focus do not swallow the first short key holds.
            $culture = [Globalization.CultureInfo]::InvariantCulture
            $quit = if ($case -eq 'pickup') {'8.5 quit'} else {'11.5 quit'}
            $steps = foreach ($step in ($plans[$case] + $quit)) {
                $at,$action = $step -split ' ',2
                ([double]::Parse($at,$culture) + 4).ToString($culture) + ' ' + $action
            }
            $steps | Set-Content "$dir\input.txt" -Encoding ascii
            $start.EnvironmentVariables['HORIZON_GAME_TRACE'] = '1'
            $start.EnvironmentVariables['HORIZON_INPUT_SCRIPT'] = "$dir\input.txt"
            $start.EnvironmentVariables['HORIZON_SCREENSHOT'] = if ($case -eq 'pickup') {"$dir\frame.png@3+3x4"} else {"$dir\frame.png@5+11x1"}
            $start.EnvironmentVariables['HORIZON_QUIT_AFTER'] = '19'
        }
        if ($case -ne 'verify') {
            try { $acquired = $desktop.WaitOne(90000) }
            catch [Threading.AbandonedMutexException] { $acquired = $true }
            if (!$acquired) { throw 'Desktop occupied by another verification run' }
        }
        $p = [Diagnostics.Process]::Start($start)
        $stdout = $p.StandardOutput.ReadToEndAsync()
        $stderr = $p.StandardError.ReadToEndAsync()
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $requested = $false
        while (!$p.WaitForExit(80)) {
            if ($clock.Elapsed.TotalSeconds -gt $TimeoutSeconds) { throw "Timed out $case" }
            if (!$requested -and $case -ne 'verify' -and @(Get-ChildItem $dir -Filter 'frame_*.png').Count -ge $resizeAfter) {
                $p.Refresh()
                $requested = [GamesWindow]::Resize($p.MainWindowHandle,$p.Id,($case -eq 'scenarios'))
                if ($requested) {
                    "Resize requested after $resizeAfter captures at $([DateTime]::UtcNow.ToString('o'))" | Set-Content "$dir\resize.log"
                }
            }
        }
        $stdout.Result | Set-Content "$dir\out.log"
        $stderr.Result | Set-Content "$dir\err.log"
        if ($p.ExitCode -ne 0 -or $stderr.Result -match '(?i)panicked|validation error|device lost|failed to (parse|load)|could not be spawned|unknown types|gameplay2d: |\[Input\]') {throw "Process or runtime error, exit $($p.ExitCode)"}
        if ($case -eq 'verify') {
            if ($stdout.Result -notmatch 'All checks passed\.') {throw 'Missing self-check result'}
            Write-Output 'ThreeBody --verify passed'
            continue
        }
        $prev = ''
        $rows = @(foreach ($file in Get-ChildItem $dir -Filter 'frame_*.png' | Sort-Object Name) {
            $m = [GamesWindow]::Read($file.FullName,$prev)
            $prev = $file.FullName
            [pscustomobject]@{File=$file.Name;SavedUtc=$file.LastWriteTimeUtc.ToString('o');Width=$m[0];Height=$m[1];Range=$m[2];WorldBright=$m[3];TopBright=$m[4];Changed=$m[5];Delta=$m[6];Edges=$m[7];BlueX=$m[8];BlueY=$m[9]}
        })
        $rows | Export-Csv "$dir\frames.csv" -NoTypeInformation
        if ($case -eq 'pickup') {
            if ($rows.Count -ne 3 -or !$requested -or $rows[0].Width -ne $rows[1].Width -or
                $rows[1].Width -eq $rows[2].Width -or $rows[1].Height -eq $rows[2].Height) { throw 'Missing pickup or resize frames' }
            if (@($rows | Where-Object {$_.BlueX -lt 0 -or $_.TopBright -eq 0}).Count -or
                $rows[1].BlueX -le $rows[0].BlueX -or $rows[1].BlueY -ge $rows[0].BlueY) { throw 'Player did not approach the pickup' }
            $points = @(foreach ($line in ($stderr.Result -split '\r?\n')) {
                if ($line.StartsWith('[HelloGame] ')) {
                    $v = $line -split ' '
                    [pscustomobject]@{Time=[double]$v[1]; Score=[int]$v[5]}
                }
            })
            if (!$points.Count -or $points[0].Score -ne 0 -or $points[-1].Score -ne 1 -or
                !($points | Where-Object {$_.Score -eq 1 -and $_.Time -lt 7}) -or $points[-1].Time -lt 11) { throw 'Pickup did not persist' }
            # Compare the first score digit in the actual 16px desktop HUD.
            # Both client widths use the wide layout with a 24px inset.
            $digits = foreach ($row in $rows) {
                $bmp = [Drawing.Bitmap]::new((Join-Path $dir $row.File))
                try {
                    $pixels = foreach ($y in 22..52) {foreach ($x in 74..90) {
                        if ($bmp.GetPixel($x,$y).R -gt 80) {'1'} else {'0'}
                    }}
                    $pixels -join ''
                } finally { $bmp.Dispose() }
            }
            if ($digits[0] -notmatch '1' -or $digits[1] -notmatch '1' -or $digits[0] -eq $digits[1] -or
                $digits[1] -ne $digits[2]) { throw 'Rendered score digit did not change and persist across resize' }
            Write-Output "HelloGame picked up the target and retained score 1 after resize in $dir."
            continue
        }
        if ($rows.Count -ne 11) { throw "Expected 11 captures, got $($rows.Count)" }
        if (!$requested -or $rows[0].Width -eq $rows[10].Width -or $rows[0].Height -eq $rows[10].Height) {throw 'Resize not observed'}
        if (@($rows | Where-Object {$_.Range -lt 12 -or $_.WorldBright -eq 0 -or $_.TopBright -eq 0}).Count) {throw 'World or HUD may be missing'}
        if ($case -eq 'scenarios') {
            $saved = Get-Content -LiteralPath "$dir\Scenarios\saved-001.hor" -Raw
            if ($saved -notmatch 'name: "saved-001"' -or $saved -notmatch 'name: "A"') { throw 'Incomplete save' }
            $log=$stderr.Result
            foreach ($expected in 'Figure-eight .*selected A .*Saved saved-001',"Lagrange's triangle .*Could not read zz-damaged",'saved-001 .*Loaded saved-001','saved-001 .*Requested capture screenshots/threebody-002.png') {
                if ($log -notmatch $expected) { throw "Missing scenario observation $expected" }
            }
            foreach ($i in 1,2) {
                $image=[GamesWindow]::Read("$dir\screenshots\threebody-00$i.png",'')
                $reference=if ($i -eq 1) {$rows[0]} else {$rows[-1]}
                if ($image[0] -ne $reference.Width -or $image[1] -ne $reference.Height -or $image[3] -lt 1 -or $image[4] -lt 1) {
                    throw "Invalid ThreeBody P capture $i"
                }
            }
            Write-Output "Scenario save, corrupt load, reload, reset and both P captures verified in $dir."
            continue
        }
        if ($rows[1].Changed -le 0 -or $rows[9].Changed -le 0) {throw 'No motion before or after resize'}
        if ($case -eq 'hello_game') {
            if (@($rows | Where-Object {$_.BlueX -lt 0}).Count -or
                $rows[1].BlueX -le $rows[0].BlueX -or $rows[2].BlueY -ge $rows[1].BlueY -or
                $rows[10].BlueX -ge $rows[8].BlueX) {throw 'Blue player did not travel right, up and back left'}
            if ($rows[4].Changed -eq 0 -or $rows[6].Changed -eq 0) { throw 'No visible lighting switch' }
        }
        if ($case -eq 'gameplay2d') {
            # Read the controller's physics body and the actual rendered camera.
            # Animation alone can change thousands of pixels on an idle map.
            $trace = @(foreach ($line in ($stderr.Result -split '\r?\n')) {
                if (!$line.StartsWith('[Dungeon] ')) { continue }
                $v = $line -split ' '
                if ($v.Count -ne 14) { throw "Invalid dungeon observation $line" }
                [pscustomobject]@{
                    Time=[double]$v[1]; X=[double]$v[2]; Y=[double]$v[3]
                    VX=[double]$v[4]; VY=[double]$v[5]; CameraX=[double]$v[6]; CameraY=[double]$v[7]
                    Zoom=[double]$v[8]; Lamp=$v[9]; Lit=$v[10]; Sparks=[int]$v[11]
                    Right=[double]$v[12]; Up=[double]$v[13]
                }
            })
            $trace | Export-Csv "$dir\dungeon.csv" -NoTypeInformation
            if (!$trace.Count -or @($trace | Where-Object {[Math]::Abs($_.Zoom - 1/3) -gt 0.0001}).Count) { throw 'Missing 3x camera' }
            # Scene2DApp::update samples position before the fixed steps apply
            # this frame's steering. A one-update hold first moves on the next
            # observation, which can already carry the release edge.
            $right = $up = $follow = $false
            for ($i=1; $i -lt $trace.Count; $i++) {
                $before = $trace[$i-1]
                $after = $trace[$i]
                if ($before.Right -gt 0 -and $after.VX -gt 0 -and $after.X -gt $before.X) { $right=$true }
                if ($before.Up -gt 0 -and $after.VY -gt 0 -and $after.Y -gt $before.Y) {
                    $up=$true
                    if ($after.CameraY -gt $before.CameraY -and $after.CameraY -gt $trace[0].CameraY+1) { $follow=$true }
                }
            }
            if (!$right -or !$up) { throw 'Controller failed to move the physics body right and up' }
            if (!$follow) { throw 'Camera failed to track player ascent' }
            foreach ($field in 'Lamp','Lit') {
                if ($trace[0].$field -ne 'true' -or $trace[-1].$field -ne 'true' -or !($trace | Where-Object {$_.$field -eq 'false'})) { throw "$field did not switch off and back on" }
            }
            if (!($trace | Where-Object {$_.Sparks -gt 0 -and $_.Time -lt 12}) -or
                !($trace | Where-Object {$_.Sparks -gt 0 -and $_.Time -gt 13})) { throw 'Expected sparks before and after resize' }
            if (@($rows | Where-Object {$_.Edges -lt 100}).Count) { throw 'Missing dungeon tile detail' }
            if ($rows[3].Changed -eq 0 -or $rows[5].Changed -eq 0) { throw 'Lantern or lighting transition missing' }
        }
        if ($case -eq 'three_body' -and ($rows[3].Changed -ge $rows[1].Changed -or $rows[5].Changed -le $rows[3].Changed)) {throw 'Pause/resume not observed'}
        Write-Output "$case captured, resized and changed. Review HUD and world in $dir."
    } catch {
        $failed += $case
        Write-Warning "$case $($_.Exception.Message)"
    } finally {
        try {
            if ($p) {
                if (!$p.HasExited) { $p.Kill(); [void]$p.WaitForExit(5000) }
                $p.Dispose()
            }
        } finally {
            if ($acquired) { $desktop.ReleaseMutex() }
            $desktop.Dispose()
        }
    }
}
if ($failed.Count) {throw "Failed workflows: $($failed -join ', ')"}
