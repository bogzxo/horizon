[CmdletBinding()]
param(
    [Parameter(Position = 0)]
    [string]$Example = "web_canvas",
    [string]$OutDir = "",
    [string]$HtmlPath = "",
    [switch]$AllowMinimalProbe
)

$ErrorActionPreference = "Stop"

if ($Example -notmatch "^[A-Za-z0-9_-]+$") {
    throw "Invalid example name '$Example'."
}

$webDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$rustRoot = (Resolve-Path (Join-Path $webDir "..")).Path
$targetRoot = if ($env:CARGO_TARGET_DIR) {
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($env:CARGO_TARGET_DIR)
} else { Join-Path $rustRoot "target" }
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $targetRoot "web\$Example"
}
if ([string]::IsNullOrWhiteSpace($HtmlPath)) {
    $packageIndex = Join-Path (Split-Path -Parent $OutDir) "index.html"
    $HtmlPath = if (Test-Path $packageIndex) { $packageIndex } else { Join-Path $webDir "index.html" }
}

$jsPath = Join-Path $OutDir "$Example.js"
$wasmPath = Join-Path $OutDir "${Example}_bg.wasm"
$dtsPath = Join-Path $OutDir "$Example.d.ts"
$wasmDtsPath = Join-Path $OutDir "${Example}_bg.wasm.d.ts"

foreach ($required in @($jsPath, $wasmPath, $dtsPath, $wasmDtsPath, $HtmlPath)) {
    if (-not (Test-Path $required)) {
        throw "Missing expected browser bundle artifact: $required"
    }
    if ((Get-Item $required).Length -le 0) {
        throw "Bundle artifact is empty: $required"
    }
}

$html = [System.IO.File]::ReadAllText($HtmlPath)
if ($html -notmatch 'id="horizon-canvas"') {
    throw "HTML entry '$HtmlPath' must define <canvas id=""horizon-canvas"">."
}
if ($html -notmatch 'tabindex="0"') {
    throw "HTML entry '$HtmlPath' must set tabindex=""0"" for keyboard focus."
}
if ($html -notmatch 'id="webgpu-error"' -or $html -notmatch 'navigator\.gpu' -or $html -notmatch 'requestAdapter' -or $html -notmatch 'isSecureContext') {
    throw "HTML entry '$HtmlPath' must include the missing-WebGPU diagnostic error page."
}
if ($html -match 'getContext\s*\(\s*["''](?:webgl|webgl2|experimental-webgl|2d)["'']') {
    throw "HTML entry '$HtmlPath' must not implement a WebGL or 2D canvas fallback."
}
if ($html -notmatch 'params\.get\(\s*"example"\s*\)' -or $html -notmatch '"web_canvas"') {
    throw "HTML entry '$HtmlPath' must support selectable ?example= with default web_canvas."
}

function Read-VarUint {
    param(
        [byte[]]$Bytes,
        [ref]$Offset
    )
    $result = 0
    $shift = 0
    while ($true) {
        if ($Offset.Value -ge $Bytes.Length) {
            throw "Unexpected EOF while decoding Wasm LEB128."
        }
        $b = $Bytes[$Offset.Value]
        $Offset.Value++
        $result = $result -bor (($b -band 0x7F) -shl $shift)
        if (($b -band 0x80) -eq 0) {
            return $result
        }
        $shift += 7
        if ($shift -gt 35) {
            throw "Invalid Wasm LEB128 varuint."
        }
    }
}

function Read-WasmName {
    param(
        [byte[]]$Bytes,
        [ref]$Offset
    )
    $len = Read-VarUint -Bytes $Bytes -Offset $Offset
    if (($Offset.Value + $len) -gt $Bytes.Length) {
        throw "Unexpected EOF while decoding Wasm UTF-8 name."
    }
    $text = [System.Text.Encoding]::UTF8.GetString($Bytes, $Offset.Value, $len)
    $Offset.Value += $len
    return $text
}

function Skip-WasmLimits {
    param(
        [byte[]]$Bytes,
        [ref]$Offset
    )
    $flags = Read-VarUint -Bytes $Bytes -Offset $Offset
    $null = Read-VarUint -Bytes $Bytes -Offset $Offset
    if (($flags -band 0x01) -ne 0) {
        $null = Read-VarUint -Bytes $Bytes -Offset $Offset
    }
}

[byte[]]$wasm = [System.IO.File]::ReadAllBytes($wasmPath)
if ($wasm.Length -lt 8) {
    throw "Wasm asset '$wasmPath' is too small ($($wasm.Length) bytes)."
}
if ($wasm[0] -ne 0x00 -or $wasm[1] -ne 0x61 -or $wasm[2] -ne 0x73 -or $wasm[3] -ne 0x6D -or
    $wasm[4] -ne 0x01 -or $wasm[5] -ne 0x00 -or $wasm[6] -ne 0x00 -or $wasm[7] -ne 0x00) {
    throw "Invalid WebAssembly binary magic/version in '$wasmPath'."
}

$imports = New-Object System.Collections.Generic.List[object]
$exports = New-Object System.Collections.Generic.List[string]
$offset = 8
while ($offset -lt $wasm.Length) {
    $secId = $wasm[$offset]
    $offset++
    $secLen = Read-VarUint -Bytes $wasm -Offset ([ref]$offset)
    $secEnd = $offset + $secLen
    if ($secEnd -gt $wasm.Length) {
        throw "Truncated Wasm section id=$secId in '$wasmPath'."
    }
    if ($secId -eq 2) {
        $count = Read-VarUint -Bytes $wasm -Offset ([ref]$offset)
        for ($i = 0; $i -lt $count; $i++) {
            $modName = Read-WasmName -Bytes $wasm -Offset ([ref]$offset)
            $fieldName = Read-WasmName -Bytes $wasm -Offset ([ref]$offset)
            $kind = $wasm[$offset]
            $offset++
            switch ($kind) {
                0 { $null = Read-VarUint -Bytes $wasm -Offset ([ref]$offset) }
                1 {
                    $offset++
                    Skip-WasmLimits -Bytes $wasm -Offset ([ref]$offset)
                }
                2 { Skip-WasmLimits -Bytes $wasm -Offset ([ref]$offset) }
                3 { $offset += 2 }
                4 { $null = Read-VarUint -Bytes $wasm -Offset ([ref]$offset) }
                default { throw "Unknown Wasm import kind $kind for $modName::$fieldName." }
            }
            $imports.Add([pscustomobject]@{ Module = $modName; Name = $fieldName; Kind = $kind })
        }
        if ($offset -ne $secEnd) {
            throw "Wasm import section length mismatch in '$wasmPath'."
        }
    } elseif ($secId -eq 7) {
        $count = Read-VarUint -Bytes $wasm -Offset ([ref]$offset)
        for ($i = 0; $i -lt $count; $i++) {
            $expName = Read-WasmName -Bytes $wasm -Offset ([ref]$offset)
            $offset++
            $null = Read-VarUint -Bytes $wasm -Offset ([ref]$offset)
            $exports.Add($expName)
        }
        $offset = $secEnd
    } else {
        $offset = $secEnd
    }
}

if ($imports.Count -eq 0) {
    throw "Expected wasm-bindgen imports in '$wasmPath', found 0."
}
if (-not ($exports -contains "memory")) {
    throw "Expected exported 'memory' in '$wasmPath'."
}

$js = [System.IO.File]::ReadAllText($jsPath)
if ($js -notmatch 'export\s*\{[^}]*__wbg_init\s+as\s+default' -and $js -notmatch 'export\s+default\s+') {
    throw "Generated glue '$jsPath' does not export a default init function."
}
if ($js -notmatch '\binitSync\b') {
    throw "Generated glue '$jsPath' does not export initSync."
}
if ($js -notmatch [regex]::Escape("${Example}_bg.wasm")) {
    throw "Generated glue '$jsPath' does not reference '${Example}_bg.wasm'."
}

foreach ($imp in $imports) {
    if ($imp.Module -eq "__wbindgen_placeholder__") {
        throw "Unrewritten __wbindgen_placeholder__ import '$($imp.Name)' remains in '$wasmPath'."
    }
    # What a script of ours exports as it is, the page takes from there and not from the glue.
    if ($imp.Module.StartsWith("./snippets/")) {
        $snippet = Join-Path (Split-Path $jsPath) $imp.Module
        if (-not $js.Contains($imp.Module) -or -not (Test-Path $snippet) -or
            [System.IO.File]::ReadAllText($snippet) -notmatch "export\s+function\s+$([regex]::Escape($imp.Name))\b") {
            throw "'$snippet' doesn't export '$($imp.Name)', or '$jsPath' doesn't use it."
        }
        continue
    }
    if (-not $js.Contains($imp.Name)) {
        throw "Generated JS glue '$jsPath' is missing imported Wasm symbol '$($imp.Name)' (module '$($imp.Module)')."
    }
}

if (-not $AllowMinimalProbe) {
    $requiredGlueTokens = @(
        "requestAdapter",
        "requestDevice",
        "getCurrentTexture",
        "getContext",
        "requestAnimationFrame"
    )
    foreach ($token in $requiredGlueTokens) {
        if (-not $js.Contains($token)) {
            throw "Generated JS glue '$jsPath' is missing expected WebGPU/Canvas bindgen symbol '$token'."
        }
    }
}

if ($Example -eq "web_canvas") {
    $catalog = "canvas/manifest.txt"
    foreach ($asset in @($catalog) + @(Get-Content -LiteralPath (Join-Path $PSScriptRoot $catalog))) {
        if ($asset -notmatch '^canvas/[a-zA-Z0-9/-]+\.(hor|txt)$') { throw "Unexpected canvas path $asset" }
        $expected = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot $asset)).Hash
        if ((Get-FileHash -LiteralPath (Join-Path $OutDir $asset)).Hash -ne $expected) { throw "Staged $asset differs from its source" }
    }
    $brush = Join-Path $OutDir "brush.txt"
    if ((Get-FileHash -LiteralPath $brush).Hash -ne (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot "brush.txt")).Hash) { throw "Staged brush preset differs from its source" }
}
if ($Example -eq "gallery2d" -and ($html -notmatch 'horizon-report' -or $html -notmatch 'horizonState')) { throw "Missing gallery completion channel" }
Write-Host "Verified $Example bundle: $($wasm.Length) bytes wasm, $($imports.Count) bindgen imports matched, HTML/WebGPU checks passed."
