# Run only prebuilt packages. Keep captures and child state away from the checkout.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Output,
    [string[]]$Routes = @(),
    [switch]$Visibility,
    [switch]$DesignView,
    [ValidateRange(1,1800)][int]$WaitSeconds = 600
)
$ErrorActionPreference = 'Stop'
$node = (Get-Command node.exe).Source
$scriptFile = Join-Path $PSScriptRoot 'verify-browser.cjs'
$root = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR)
$Output = [IO.Path]::GetFullPath($Output)
if (!$Output.StartsWith(($root.TrimEnd('\') + '\'), [StringComparison]::OrdinalIgnoreCase) -or
    $Output.StartsWith((Join-Path $root 'web\'), [StringComparison]::OrdinalIgnoreCase) -or
    (Test-Path -LiteralPath $Output)) { throw 'Supply a new evidence folder under CARGO_TARGET_DIR outside web.' }
$Routes = @($Routes | ForEach-Object { $_ -split ',' })
if ($Visibility) { $Routes = @('web_canvas') }
$profileRoot = Join-Path $Output 'session'
[void][IO.Directory]::CreateDirectory($profileRoot)
$names = @('HOME','USERPROFILE','APPDATA','LOCALAPPDATA','TEMP','TMP','HORIZON_CHECK_TABS','HORIZON_BROWSER_CHANNEL','HORIZON_DESIGN_VIEW')
$original = @{}
foreach ($name in $names) { $original[$name] = [Environment]::GetEnvironmentVariable($name,'Process') }
$slot = [Threading.Mutex]::new($false,'Local\HorizonPhase1LiveDesktop')
$held = $false
Push-Location $profileRoot
try {
    foreach ($name in 'HOME','USERPROFILE','APPDATA','LOCALAPPDATA','TEMP','TMP') {
        $dir = switch ($name) {
            'LOCALAPPDATA' { Join-Path $profileRoot 'AppData\Local' }
            'APPDATA' { Join-Path $profileRoot 'AppData\Roaming' }
            'TEMP' { Join-Path $profileRoot 'Temp' }
            'TMP' { Join-Path $profileRoot 'Temp' }
            default { $profileRoot }
        }
        [void][IO.Directory]::CreateDirectory($dir)
        [Environment]::SetEnvironmentVariable($name,$dir,'Process')
    }
    $env:HORIZON_BROWSER_CHANNEL = 'msedge'
    $env:HORIZON_DESIGN_VIEW = if ($DesignView) { '1' } else { '0' }
    $env:HORIZON_CHECK_TABS = if ($Visibility) { '1' } else { '0' }
    try { $held = $slot.WaitOne([TimeSpan]::FromSeconds($WaitSeconds)) }
    catch [Threading.AbandonedMutexException] { $held = $true }
    if (!$held) { throw 'Desktop mutex timed out. No browser launched.' }
    Write-Output "Acquired desktop mutex. Evidence $Output"
    & $node $scriptFile --local $Output @Routes
    $status = $LASTEXITCODE
} finally {
    if ($held) { $slot.ReleaseMutex() }
    $slot.Dispose()
    foreach ($name in $names) { [Environment]::SetEnvironmentVariable($name,$original[$name],'Process') }
    Pop-Location
    Get-ChildItem -LiteralPath $Output -File | Sort-Object Name | ForEach-Object {
        "$((Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash)  $($_.Name)"
    } | Set-Content -LiteralPath "$Output.sha256" -Encoding ASCII
}
exit $status
