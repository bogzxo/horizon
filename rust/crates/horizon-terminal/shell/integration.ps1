# Shell integration for PowerShell, run by the terminal as the shell starts and never written into anybody's profile.
# It says where the prompt starts and ends, where a command's output starts and how the command ended (FinalTerm's
# OSC 133, A B C D) and which folder the shell is in (OSC 7), round whatever prompt the profile already has. The
# terminal makes blocks of commands out of it, and knows where the typed line is to colour it.

if ($Global:__HorizonIntegrated) { return }
$Global:__HorizonIntegrated = $true
$Global:__HorizonRan = $false
$Global:__HorizonPrompt = $function:prompt

function Global:prompt {
    $succeeded = $?
    # A profile may be strict about variables that nobody has set yet, such as LASTEXITCODE before the first program
    Set-StrictMode -Off
    $code = if ($succeeded) { 0 } elseif ($LASTEXITCODE) { $LASTEXITCODE } else { 1 }
    $e = [char]27
    $bell = [char]7

    $said = ''
    if ($Global:__HorizonRan) { $said += "$e]133;D;$code$bell" }
    $Global:__HorizonRan = $false

    $folder = $ExecutionContext.SessionState.Path.CurrentLocation
    if ($folder.Provider.Name -eq 'FileSystem') {
        $path = $folder.ProviderPath -replace '\\', '/' -replace '%', '%25'
        if ($path[0] -ne '/') { $path = "/$path" }
        $said += "$e]7;file://$([Environment]::MachineName)$path$bell"
    }

    $said += "$e]133;A$bell"
    # A prompt may show whether the command worked, so it is asked with the same answer in $?
    if (-not $succeeded) { Write-Error 'failed' -ErrorAction Ignore }
    $said += & $Global:__HorizonPrompt
    $said += "$e]133;B$bell"
    return $said
}

# The line read by PSReadLine, and the output's start said the moment it is handed over to run
if (Get-Command PSConsoleHostReadLine -ErrorAction SilentlyContinue) {
    $Global:__HorizonReadLine = $function:PSConsoleHostReadLine
    function Global:PSConsoleHostReadLine {
        $line = & $Global:__HorizonReadLine
        $Global:__HorizonRan = $true
        [Console]::Write("$([char]27)]133;C$([char]7)")
        return $line
    }
}

# What commands the shell has, every alias, function and cmdlet, written once a day when it is first idle, so that the
# prompt isn't kept waiting, for the terminal to colour the first word of a line
if ($env:HORIZON_COMMANDS_FILE) {
    $null = Register-EngineEvent -SourceIdentifier PowerShell.OnIdle -MaxTriggerCount 1 -Action {
        try {
            $file = $env:HORIZON_COMMANDS_FILE
            $there = Get-Item -LiteralPath $file -ErrorAction SilentlyContinue
            if ($there -and $there.Length -gt 0 -and ([DateTime]::UtcNow - $there.LastWriteTimeUtc).TotalHours -lt 24) { return }
            $folder = Split-Path -Parent $file
            if (-not (Test-Path -LiteralPath $folder)) { $null = New-Item -ItemType Directory -Path $folder -Force }
            $fresh = "$file.$PID"
            Get-Command -CommandType Alias, Function, Cmdlet, Filter -ErrorAction SilentlyContinue |
                ForEach-Object Name | Set-Content -LiteralPath $fresh -Encoding utf8
            Move-Item -LiteralPath $fresh -Destination $file -Force
        } catch { }
    }
}
