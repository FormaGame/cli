# Exercise the actual profile entry point and its helper in the same child shell.
param(
    [Parameter(Mandatory)][string]$Cli,
    [Parameter(Mandatory)][string]$Workspace,
    [Parameter(Mandatory)][string]$SdkRoot
)
$ErrorActionPreference = 'Stop'
if ($env:OS -eq 'Windows_NT') {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = [Security.Principal.WindowsPrincipal]::new($identity)
    if ($principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'Run the profile test as a standard user'
    }
}
$hasModules = ($env:PSModulePath -split [IO.Path]::PathSeparator) -contains (Join-Path $PSHOME 'Modules')
$utility = @(Get-Module -ListAvailable -Name Microsoft.PowerShell.Utility)
Write-Host "PowerShell $($PSVersionTable.PSVersion) native module path=$hasModules Utility modules=$($utility.Count)"

. (Join-Path $PSScriptRoot '../scripts/Test-Server.ps1') -Cli $Cli -Workspace $Workspace -SdkRoot $SdkRoot -ProfileOnly

# Rebuild the disposable SDK profile through the actual local package commands.
$experience = Join-Path $target 'experience'
$lockPath = Join-Path $experience 'forma.lock'
$experienceFile = Join-Path $experience 'experience.toml'
$originalConfig = [IO.File]::ReadAllText($cfg)
$originalPin = (Get-ServerSha256 $lockPath).ToLowerInvariant()
$env:FORMA_DATA_DIR = Join-Path $folder 'store'
Push-Location -LiteralPath $experience
try {
    Rename-Item -LiteralPath 'packages/echo' -NewName 'echo source'
    $paths = @('./packages/echo source','packages/echo source')
    if ($env:OS -eq 'Windows_NT') { $paths += '.\packages\echo source' }
    $canonical = $null
    foreach ($path in $paths) {
        & $Cli add $path
        if ($LASTEXITCODE -ne 0) { throw "Cannot add $path" }
        $pin = (Get-ServerSha256 $lockPath).ToLowerInvariant()
        if ($canonical -and $pin -ne $canonical) { throw 'Equivalent paths changed lock bytes' }
        $canonical = $pin
        foreach ($file in $experienceFile,$lockPath) {
            if (![IO.File]::ReadAllText($file).Contains('"packages/echo source"')) { throw 'Noncanonical source' }
        }
        & $Cli install --frozen
        if ($LASTEXITCODE -ne 0) { throw 'Frozen install failed' }
        [IO.File]::WriteAllText($cfg,$originalConfig.Replace($originalPin,$pin),$utf8)
        $null = Invoke-FormaServer @('validate','--profile','two-player')
    }
    foreach ($file in $experienceFile,$lockPath) {
        [IO.File]::WriteAllText($file,[IO.File]::ReadAllText($file).Replace('"packages/','"./packages/'),$utf8)
    }
    $legacy = (Get-ServerSha256 $lockPath).ToLowerInvariant()
    [IO.File]::WriteAllText($cfg,$originalConfig.Replace($originalPin,$legacy),$utf8)
    & $Cli install --frozen
    if ($LASTEXITCODE -ne 0) { throw 'Legacy frozen install failed' }
    $null = Invoke-FormaServer @('validate','--profile','two-player')
    if ((Get-ServerSha256 $lockPath).ToLowerInvariant() -ne $legacy) { throw 'Legacy lock rewritten' }
    Write-Host 'Server package path checks passed'
} finally {
    Pop-Location
    $env:FORMA_DATA_DIR = $old
}

$sample = Join-Path $Workspace ("hash " + [char]235 + " [literal] " + [guid]::NewGuid().ToString('N'))
try {
    [IO.File]::WriteAllBytes($sample, [byte[]]@())
    if ((Get-ServerSha256 $sample) -cne 'E3B0C44298FC1C149AFBF4C8996FB92427AE41E4649B934CA495991B7852B855') {
        throw 'Empty input hash or hexadecimal casing mismatch'
    }
    [IO.File]::WriteAllBytes($sample, [Text.Encoding]::ASCII.GetBytes('abc'))
    $digest = Get-ServerSha256 $sample
    if ($digest.ToLowerInvariant() -cne 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad') {
        throw 'Configuration digest mismatch'
    }
    # Exclusive access proves the previous read did not leak a handle.
    $exclusive = [IO.File]::Open($sample, 'Open', 'ReadWrite', 'None')
    $exclusive.Dispose()
} finally {
    [IO.File]::Delete($sample)
}
$missing = $false
try { $null = Get-ServerSha256 $sample }
catch [IO.FileNotFoundException] { $missing = $true }
if (!$missing) { throw 'Missing file was accepted' }
Write-Host 'SHA-256 regression checks passed'

# Use a fresh -File invocation, since dot sourcing can hide 5.1 binding bugs.
$kit = Join-Path $Workspace ("test kit " + [char]235 + " " + [guid]::NewGuid().ToString("N"))
$kitSdk = Join-Path $kit 'sdk/1.0.0'
$null = [IO.Directory]::CreateDirectory((Join-Path $kit 'sdk'))
Copy-Item -LiteralPath $Cli -Destination (Join-Path $kit 'forma.exe')
Copy-Item -LiteralPath $SdkRoot -Destination $kitSdk -Recurse
$entry = Join-Path $kit 'Test-Server.ps1'
Copy-Item -LiteralPath (Join-Path $PSScriptRoot '../scripts/Test-Server.ps1') -Destination $entry
$shellPath = [Diagnostics.Process]::GetCurrentProcess().MainModule.FileName
& $shellPath -NoProfile -NonInteractive -File $entry -Workspace $Workspace -ProfileOnly
if ($LASTEXITCODE -ne 0) { throw 'Default CLI or SDK path failed in a fresh PowerShell process' }
Write-Host 'Default path checks passed'
