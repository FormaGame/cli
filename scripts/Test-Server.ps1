# Run from a standard user shell. The smoke test retains isolated evidence.
[CmdletBinding(DefaultParameterSetName='Native')]
param(
    [Parameter(Mandatory)][string]$Cli,
    [string]$Workspace = [Environment]::GetFolderPath('LocalApplicationData'),
    [Parameter(Mandatory,ParameterSetName='Profile')][switch]$ProfileOnly,
    [Parameter(Mandatory,ParameterSetName='Native')][string]$Artifact,
    [Parameter(Mandatory,ParameterSetName='Native')][string]$PublicKey,
    [Parameter(Mandatory,ParameterSetName='Native')][ValidatePattern('^[a-f0-9]{64}$')][string]$ManifestSha256,
    [ValidateRange(1,65535)][int]$Port = 17777
)
$ErrorActionPreference = 'Stop'
$Cli = (Resolve-Path -LiteralPath $Cli).Path
if (!$ProfileOnly) { $Artifact = (Resolve-Path -LiteralPath $Artifact).Path }
$old = $env:FORMA_DATA_DIR
$folder = Join-Path (Resolve-Path -LiteralPath $Workspace).Path ("Forma smoke " + [char]235 + " " + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $folder | Out-Null
Write-Host "Evidence directory $folder"
function Invoke-FormaServer([string[]]$Arguments) {
    $raw = & $Cli server --json @Arguments
    if ($LASTEXITCODE -ne 0) { throw "CLI failed $raw" }
    $result = $raw | ConvertFrom-Json
    if (!$result.ok) { throw "Missing success result $raw" }
    return $result
}
$process = $null
Push-Location -LiteralPath $folder
try {
    $env:FORMA_DATA_DIR = Join-Path $folder 'store'
    if (!$ProfileOnly) {
        $source = @('--artifact',$Artifact,'--public-key',$PublicKey,'--manifest-sha256',$ManifestSha256)
        Invoke-FormaServer (@('update','--check') + $source)
        Invoke-FormaServer (@('install') + $source)
    }
    Invoke-FormaServer @('new','local','--port',"$Port")
    $validation = Invoke-FormaServer @('validate','--profile','local')
    if (!$validation.valid -or $validation.fingerprint -ne '564489a17cad90f1f59978e1a40e1c1a15e5aead4dee22193f558353aa549565') { throw 'Wrong SDK or profile' }
    $listing = Invoke-FormaServer @('list')
    if ($listing.profiles -notcontains 'local') { throw 'Profile not registered' }
    Set-Location -LiteralPath (Join-Path $folder 'local')
    $initial = Invoke-FormaServer @('status')
    if ($initial.supervisor -ne 'inactive') { throw 'Profile already active' }
    if ($ProfileOnly) { Write-Host 'Profile checks passed. Native server not exercised.'; return }
    $out = Join-Path $folder 'events.jsonl'
    $process = Start-Process -FilePath $Cli -ArgumentList 'server start --json --timeout 120' -WorkingDirectory $pwd.Path -RedirectStandardOutput $out -RedirectStandardError (Join-Path $folder 'stderr.log') -PassThru
    $deadline = [DateTime]::UtcNow.AddSeconds(180)
    do {
        if ($process.HasExited) { throw "Startup failed. Inspect $out" }
        if ([DateTime]::UtcNow -gt $deadline) { throw 'Startup timeout' }
        Start-Sleep -Milliseconds 500
    } until (Select-String -LiteralPath $out -SimpleMatch '"ready":true' -Quiet)
    $status = Invoke-FormaServer @('status')
    if ($status.state -ne 'ready') { throw 'Native status not ready' }
    Invoke-FormaServer @('logs')
    Invoke-FormaServer @('resources','list')
    $restart = Invoke-FormaServer @('restart')
    if (!$restart.ready) { throw 'Replacement not ready' }
    Invoke-FormaServer @('stop')
    if (!$process.WaitForExit(40000) -or $process.ExitCode -ne 0) { throw 'Foreground supervisor did not exit cleanly' }
    $last = Invoke-FormaServer @('status')
    if ($last.supervisor -ne 'inactive') { throw 'Supervisor record remained after stop' }
    Write-Host 'Dedicated server smoke passed'
} finally {
    if ($process -and !$process.HasExited) {
        & $Cli server stop --profile local
        if (!$process.WaitForExit(40000)) { Write-Warning "Inspect $folder before retrying. No forced termination attempted." }
    }
    Pop-Location
    $env:FORMA_DATA_DIR = $old
}
