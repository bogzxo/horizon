[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Example = "web_canvas",
    [switch]$All,
    [switch]$Release,
    [switch]$WithDefaultFeatures,
    [string]$Features = "",
    [switch]$InstallTools,
    [switch]$SkipVerify
)

$ErrorActionPreference = "Stop"

$webDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$rustRoot = (Resolve-Path (Join-Path $webDir "..")).Path
$targetRoot = if ($env:CARGO_TARGET_DIR) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
} else { Join-Path $rustRoot "target" }
$cargoManifest = Join-Path $rustRoot "Cargo.toml"
$cargoLockPath = Join-Path $rustRoot "Cargo.lock"

# Ensure Cargo/Rustup binaries are discoverable without manual PATH setup.
$candidateBins = New-Object System.Collections.Generic.List[string]
if (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
    $candidateBins.Add((Join-Path $env:CARGO_HOME "bin"))
}
if (-not [string]::IsNullOrWhiteSpace($env:USERPROFILE)) {
    $candidateBins.Add((Join-Path $env:USERPROFILE ".cargo\bin"))
}
foreach ($binDir in $candidateBins) {
    if ((Test-Path $binDir) -and ($env:PATH -notlike "*$binDir*")) {
        $env:PATH = "$binDir;$env:PATH"
    }
}

$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargoCmd) {
    throw "cargo not found on PATH, CARGO_HOME/bin, or $env:USERPROFILE\.cargo\bin."
}

$rustupCmd = Get-Command rustup -ErrorAction SilentlyContinue
if ($rustupCmd) {
    $targets = & $rustupCmd.Source target list --installed
    if ($LASTEXITCODE -eq 0 -and ($targets -notcontains "wasm32-unknown-unknown")) {
        if ($InstallTools) {
            Write-Host "==> rustup target add wasm32-unknown-unknown"
            & $rustupCmd.Source target add wasm32-unknown-unknown
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        } else {
            throw "Rust target 'wasm32-unknown-unknown' is not installed. Run 'rustup target add wasm32-unknown-unknown' or pass -InstallTools."
        }
    }
}

function Get-RequiredBindgenVersion {
    if (Test-Path $cargoLockPath) {
        $lockMatch = Select-String -Path $cargoLockPath -Pattern '^name = "wasm-bindgen"$' -Context 0, 1 | Select-Object -First 1
        if ($lockMatch -and $lockMatch.Context.PostContext[0] -match '^version = "([^"]+)"') {
            return $Matches[1]
        }
    }
    $pkgId = (& $cargoCmd.Source pkgid --manifest-path $cargoManifest wasm-bindgen 2>$null)
    if ($LASTEXITCODE -eq 0 -and $pkgId -match '@([0-9]+\.[0-9]+\.[0-9]+)') {
        return $Matches[1]
    }
    return $null
}

$expectedVersion = Get-RequiredBindgenVersion
$localToolsRoot = Join-Path $rustRoot "target\tools"
$localBindgen = Join-Path $localToolsRoot "bin\wasm-bindgen.exe"

$bindgenCandidates = New-Object System.Collections.Generic.List[string]
$bindgenCandidates.Add($localBindgen)
foreach ($binDir in $candidateBins) {
    $bindgenCandidates.Add((Join-Path $binDir "wasm-bindgen.exe"))
}
$pathBindgen = Get-Command wasm-bindgen -ErrorAction SilentlyContinue
if ($pathBindgen) {
    $bindgenCandidates.Add($pathBindgen.Source)
}

$bindgenExe = $null
foreach ($candidate in $bindgenCandidates) {
    if ($candidate -and (Test-Path $candidate)) {
        $verOut = (& $candidate --version 2>$null).Trim()
        if ($LASTEXITCODE -eq 0) {
            if (-not $expectedVersion -or $verOut -match "(?<![0-9.])$([regex]::Escape($expectedVersion))(?![0-9.])") {
                $bindgenExe = $candidate
                break
            }
        }
    }
}

if (-not $bindgenExe) {
    if ($InstallTools -and $expectedVersion) {
        Write-Host "==> cargo install wasm-bindgen-cli --version $expectedVersion --locked --root $localToolsRoot"
        & $cargoCmd.Source install wasm-bindgen-cli --version $expectedVersion --locked --root $localToolsRoot
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        $bindgenExe = $localBindgen
    } else {
        $verText = if ($expectedVersion) { $expectedVersion } else { "<matching Cargo.lock>" }
        throw "wasm-bindgen CLI $verText not found under $localBindgen, CARGO_HOME/bin, or PATH. Pass -InstallTools or run: cargo install wasm-bindgen-cli --version $verText --locked --root `"$localToolsRoot`""
    }
}

$matrix = Import-Csv (Join-Path $webDir "examples.csv")
$examplesToBuild = if ($All) {
    @($matrix.example)
} else {
    @($Example)
}

$webOutRoot = Join-Path $targetRoot "web"
New-Item -ItemType Directory -Force -Path $webOutRoot | Out-Null

# Write self-contained index.html into target/web/ so the output folder can be served standalone.
$sourceHtml = [System.IO.File]::ReadAllText((Join-Path $webDir "index.html"))
$packagedHtml = $sourceHtml.Replace('content="../target/web"', 'content="."')
$packagedHtmlPath = Join-Path $webOutRoot "index.html"
[System.IO.File]::WriteAllText($packagedHtmlPath, $packagedHtml, [System.Text.UTF8Encoding]::new($false))

$verifyScript = Join-Path $webDir "verify.ps1"

foreach ($ex in $examplesToBuild) {
    if ($ex -notmatch "^[A-Za-z0-9_-]+$") {
        throw "Invalid example name '$ex'. Use letters, digits, '-' or '_'."
    }

    # The page of a published game is a program of the engine and no example.
    $isGame = $ex -eq "horizon-page"
    $exampleSource = Join-Path $rustRoot $(if ($isGame) { "src\bin\horizon_page.rs" } else { "examples\$ex.rs" })
    if (-not (Test-Path $exampleSource)) {
        throw "Example source not found: $exampleSource"
    }

    $effectiveFeatures = $Features
    if (-not $WithDefaultFeatures -and [string]::IsNullOrWhiteSpace($effectiveFeatures)) {
        $entry = $matrix | Where-Object { $_.example -eq $ex }
        if ($entry) { $effectiveFeatures = $entry.features.Replace('+', ',') }
        elseif ($isGame) { $effectiveFeatures = "nanite,scripting,network,effects,audio,gamepad" }
        elseif ($ex -eq 'web3d') { $effectiveFeatures = "nanite,scripting" }
        else { $effectiveFeatures = "gameplay,assets,tools,audio,editor,effects" }
    }

    $cargoArgs = @(
        "build", "--locked",
        "--manifest-path", $cargoManifest,
        "--target", "wasm32-unknown-unknown",
        $(if ($isGame) { "--bin" } else { "--example" }), $ex
    )
    if (-not $WithDefaultFeatures) {
        $cargoArgs += "--no-default-features"
    }
    if (-not [string]::IsNullOrWhiteSpace($effectiveFeatures)) {
        $cargoArgs += @("--features", $effectiveFeatures)
    }
    if ($Release) {
        $cargoArgs += "--release"
    }

    Write-Host "==> cargo $($cargoArgs -join ' ')"
    & $cargoCmd.Source @cargoArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $profile = if ($Release) { "release" } else { "debug" }
    $wasmInput = Join-Path $targetRoot "wasm32-unknown-unknown\$profile\$(if (-not $isGame) { "examples\" })$ex.wasm"
    if (-not (Test-Path $wasmInput)) {
        throw "Expected compiled wasm at $wasmInput"
    }

    $outDir = Join-Path $webOutRoot $ex
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null

    if ($isGame) { Copy-Item -LiteralPath (Join-Path $webDir "game.html") -Destination $outDir -Force }
    if ($ex -eq 'web_canvas') {
        Copy-Item -LiteralPath (Join-Path $webDir "brush.txt") -Destination $outDir -Force
        Copy-Item -LiteralPath (Join-Path $webDir "canvas") -Destination $outDir -Recurse -Force
    }
    if ($ex -eq 'web3d') {
        # Meshes are cooked here, because the browser has no cooker.
        & $cargoCmd.Source run --locked --manifest-path $cargoManifest --no-default-features --features $effectiveFeatures --example web3d -- meshes $outDir
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        # And a small project, whose cooked files the page fetches as it needs them.
        $project = Join-Path $targetRoot "web3d-project"
        foreach ($step in @(@("make", $project), @("pack", $project, (Join-Path $outDir "game")))) {
            & $cargoCmd.Source run --locked --manifest-path $cargoManifest --no-default-features --features $effectiveFeatures --example web3d -- @step
            if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
        }
    }
    $bindgenArgs = @(
        "--target", "web",
        "--out-dir", $outDir,
        "--out-name", $ex,
        $wasmInput
    )
    Write-Host "==> $bindgenExe $($bindgenArgs -join ' ')"
    & $bindgenExe @bindgenArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    if (-not $SkipVerify) {
        & $verifyScript -Example $ex -OutDir $outDir -HtmlPath $packagedHtmlPath
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
}

Write-Host "Packaged WebGPU output under $webOutRoot"
