# Run as an ordinary Windows user. Never force-kill a PID or alter a supplied installation.
[CmdletBinding(DefaultParameterSetName='Native')]
param(
    [string]$Cli,
    [string]$SdkRoot,
    [Parameter(ParameterSetName='Native')][ValidateRange(1,100)][int]$RestartCycles = 1,
    [Parameter(ParameterSetName='Native')][switch]$Reliability,
    [string]$Workspace = [Environment]::GetFolderPath('LocalApplicationData'),
    [Parameter(Mandatory,ParameterSetName='Profile')][switch]$ProfileOnly,
    [Parameter(Mandatory,ParameterSetName='Native')][string]$Artifact,
    [Parameter(Mandatory,ParameterSetName='Native')][string]$PublicKey,
    [Parameter(Mandatory,ParameterSetName='Native')][ValidatePattern('^[a-f0-9]{64}$')][string]$ManifestSha256,
    [ValidateRange(1,65535)][int]$Port = 17777
)
$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 initializes PSScriptRoot after binding parameters.
if (!$PSBoundParameters.ContainsKey('Cli')) { $Cli = Join-Path $PSScriptRoot 'forma.exe' }
if (!$PSBoundParameters.ContainsKey('SdkRoot')) { $SdkRoot = Join-Path $PSScriptRoot 'sdk\1.0.0' }
$Cli = (Resolve-Path -LiteralPath $Cli).Path
$SdkRoot = (Resolve-Path -LiteralPath $SdkRoot).Path
if (!$ProfileOnly) { $Artifact = (Resolve-Path -LiteralPath $Artifact).Path }
$folder = Join-Path (Resolve-Path -LiteralPath $Workspace).Path ("Forma " + [char]235 + " " + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $folder | Out-Null
$evidence = Join-Path $folder 'evidence.jsonl'
$old = $env:FORMA_DATA_DIR
$oldTemp = $env:TEMP
$oldTmp = $env:TMP
$utf8 = New-Object System.Text.UTF8Encoding($false)
Write-Host "Evidence directory $folder"
function Get-ServerSha256([string]$Path) {
    $algorithm = [System.Security.Cryptography.SHA256]::Create()
    try {
        $stream = [System.IO.File]::OpenRead($Path)
        try {
            return [BitConverter]::ToString($algorithm.ComputeHash($stream)).Replace('-', '')
        } finally { $stream.Dispose() }
    } finally { $algorithm.Dispose() }
}
function Save-Evidence([string]$Step, $Result) {
    $row = @{ step=$Step; utc=[DateTime]::UtcNow.ToString('o'); result=$Result } | ConvertTo-Json -Compress -Depth 12
    [IO.File]::AppendAllText($evidence, $row + [Environment]::NewLine, $utf8)
}
function Invoke-FormaServer([string[]]$Arguments) {
    $raw = & $Cli server --json @Arguments
    $code = $LASTEXITCODE
    $result = $raw | ConvertFrom-Json
    # Exclude approval parameters, raw errors and player identifiers from shared evidence.
    $step = $Arguments[0]
    if ($step -eq 'resources') { $step += '/' + $Arguments[1] }
    if ($code -ne 0 -or !$result.ok) {
        Save-Evidence $step @{ failure=$result.code }
        throw "CLI failed $raw"
    }
    if ($step -in 'new','players') { Save-Evidence $step @{ ok=$true } }
    else { Save-Evidence $step $result }
    return $result
}
function Test-RestartQueries([string]$Directory, [int]$Cycle) {
    $output = Join-Path $folder "restart-$Cycle.json"
    $errors = Join-Path $folder "restart-$Cycle.stderr"
    $counts = @{}
    $job = Start-Process -FilePath $Cli -ArgumentList 'server --json restart' -WorkingDirectory $Directory -RedirectStandardOutput $output -RedirectStandardError $errors -PassThru
    try {
        $null = $job.Handle
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            foreach ($command in 'status','stats','health','resources list','logs') {
                $parts = $command.Split(' ')
                $raw = & $Cli server --json @parts
                $exit = $LASTEXITCODE
                $reply = $raw | ConvertFrom-Json
                if ($exit -eq 0 -and $reply.ok) { $code = 'ok' }
                elseif ($exit -eq 1 -and !$reply.ok -and $reply.code -in 'busy','unavailable') { $code = $reply.code }
                else { throw "Unexpected $command result during restart $Cycle ($exit, $($reply.code))" }
                $label = "$command/$code"
                $counts[$label] = 1 + [int]$counts[$label]
            }
            if ($timer.Elapsed.TotalSeconds -gt 240) { throw "Restart $Cycle timed out" }
        } until ($job.WaitForExit(50))
        if ($job.ExitCode -ne 0) { throw "Restart $Cycle failed. Inspect $output and $errors" }
        Save-Evidence 'restart-queries' @{ cycle=$Cycle; responses=$counts }
        return (Get-Content -LiteralPath $output -Raw | ConvertFrom-Json)
    } finally {
        # Do not replay a drain or kill a management command after admission.
        $job.Dispose()
    }
}
function Test-FollowRestart([string]$Directory, [int]$Cycle, [string]$Before) {
    $pages = Join-Path $folder "follow-$Cycle.jsonl"
    $errors = Join-Path $folder "follow-$Cycle.stderr"
    $watch = Start-Process -FilePath $Cli -ArgumentList 'server --json logs --follow' -WorkingDirectory $Directory -RedirectStandardOutput $pages -RedirectStandardError $errors -PassThru
    try {
        $null = $watch.Handle
        $timer = [Diagnostics.Stopwatch]::StartNew()
        do {
            if ($watch.HasExited -or $timer.Elapsed.TotalSeconds -ge 40) { throw "No matching log page in $pages" }
            Start-Sleep -Milliseconds 100
        } until (Select-String -LiteralPath $pages -SimpleMatch $Before -Quiet)
        if ($Reliability -and $Cycle -eq 1) {
            $watch.Refresh()
            $cpu = $watch.TotalProcessorTime
            $length = (Get-Item -LiteralPath $pages).Length
            $timer.Restart()
            Start-Sleep -Seconds 31
            if ($watch.HasExited) { throw 'Follower exited during idle sample' }
            $watch.Refresh()
            $percent = 100 * ($watch.TotalProcessorTime - $cpu).TotalSeconds / $timer.Elapsed.TotalSeconds
            $extra = (Get-Item -LiteralPath $pages).Length - $length
            Save-Evidence 'follow-cpu' @{ oneCorePercent=$percent; seconds=$timer.Elapsed.TotalSeconds; newBytes=$extra }
            Write-Host "Follower used $percent percent of one core with $extra new bytes"
        }
        $status = Invoke-FormaServer @('status')
        if ($status.state -ne 'ready') { throw 'Unexpected server state during follow' }
        $previous = @(Select-String -LiteralPath $pages -SimpleMatch 'manage.restart').Count
        $null = Invoke-FormaServer @('resources','restart','demo.echo')
        $timer.Restart()
        do {
            if ($watch.HasExited -or $timer.Elapsed.TotalSeconds -ge 40) { throw "Missing post-command restart log. Inspect $pages" }
            Start-Sleep -Milliseconds 200
        } until (@(Select-String -LiteralPath $pages -SimpleMatch 'manage.restart').Count -gt $previous)
        if ($Reliability) { $restart = Test-RestartQueries $Directory $Cycle }
        else { $restart = Invoke-FormaServer @('restart') }
        if (!$watch.WaitForExit(40000) -or $watch.ExitCode -ne 1) { throw 'Expected explicit log cursor retirement' }
        $last = Get-Content -LiteralPath $pages -Tail 1 | ConvertFrom-Json
        if ($last.code -ne 'instance_replaced') { throw "Unexpected log follow result in $pages" }
        $second = Invoke-FormaServer @('logs')
        if (!$restart.ready -or !$second.instance -or $Before -eq $second.instance) { throw 'Replacement instance not verified' }
        Save-Evidence 'follow-restart' @{ cycle=$Cycle; cursor=$last.code; ready=$true }
        return $second
    } finally {
        # Only this test's own log reader can be cancelled here.
        if (!$watch.HasExited) { $watch.Kill(); $watch.WaitForExit() }
        $watch.Dispose()
    }
}
function Test-Instance([string]$Name, [bool]$Resources) {
    $dir = Join-Path $folder $Name
    $out = Join-Path $folder "$Name-events.jsonl"
    $err = Join-Path $folder "$Name-stderr.log"
    $process = $null
    $orphan = $false
    Push-Location -LiteralPath $dir
    try {
        $config = Invoke-FormaServer @('validate','--require-install')
        if (!$config.valid) { throw 'Invalid profile' }
        $process = Start-Process -FilePath $Cli -ArgumentList 'server start --json --timeout 180' -WorkingDirectory $dir -RedirectStandardOutput $out -RedirectStandardError $err -PassThru
        $null = $process.Handle # Retain the exit code with Windows PowerShell 5.1
        $deadline = [DateTime]::UtcNow.AddSeconds(300)
        do {
            if ($process.HasExited) { throw "Startup failed. Inspect $out and $err" }
            if ([DateTime]::UtcNow -gt $deadline) { throw 'Startup timeout' }
            Start-Sleep -Milliseconds 500
        } until (Select-String -LiteralPath $out -SimpleMatch '"ready":true' -Quiet)
        $live = Invoke-FormaServer @('status')
        $ready = Invoke-FormaServer @('readiness')
        $health = Invoke-FormaServer @('health')
        if ($live.state -ne 'ready' -or !$ready.ready -or !$health.alive) { throw 'Native readiness failed' }
        $null = Invoke-FormaServer @('stats')
        $players = Invoke-FormaServer @('players')
        if (@($players.players).Count -ne 0) { throw 'Use an isolated empty test server' }
        # Exercise the denial path using a nonexistent, freshly generated pair.
        $denial = & $Cli server --json kick ([guid]::NewGuid().ToString('D')) ([guid]::NewGuid().ToString('N'))
        $exit = $LASTEXITCODE
        if ($exit -ne 1 -or ($denial | ConvertFrom-Json).code -ne 'not_found') { throw 'Expected stale connection rejection' }
        Save-Evidence 'kick' @{ rejected='not_found' }
        $first = Invoke-FormaServer @('logs')
        $hash = (Get-ServerSha256 (Join-Path $dir 'server.toml')).ToLowerInvariant()
        $null = Invoke-FormaServer @('validate-config',$hash)
        $duplicate = & $Cli server start --timeout 3 --json
        if ($LASTEXITCODE -ne 1 -or "$duplicate" -notmatch 'another server operation') { throw 'Expected supervisor exclusion' }
        Save-Evidence 'duplicate-start' @{ rejected=$true }
        $catalog = Invoke-FormaServer @('resources','list')
        if ($Resources) {
            if ($catalog.resources.resource -notcontains 'demo.echo') { throw 'Missing locked echo resource' }
            $null = Invoke-FormaServer @('resources','refresh')
            foreach ($action in 'ensure','restart','stop','start','reload') {
                $negative = & $Cli server --json resources $action demo.nobody
                if ($LASTEXITCODE -ne 1 -or ($negative | ConvertFrom-Json).code -ne 'not_found') {
                    throw "Wrong missing resource classification for $action"
                }
                Save-Evidence "missing/$action" @{ code='not_found' }
                $change = Invoke-FormaServer @('resources',$action,'demo.echo')
                $catalog = Invoke-FormaServer @('resources','list')
                $entry = $catalog.resources | Where-Object { $_.resource -eq 'demo.echo' }
                $expected = if ($action -eq 'stop') { 'stopped' } else { 'running' }
                if ($entry.state -ne $expected -or $entry.generation -ne $change.generation) { throw "Unexpected $action result" }
            }
        }
        if ($Resources) {
            for ($cycle=1; $cycle -le $RestartCycles; $cycle++) {
                $first = Test-FollowRestart $dir $cycle $first.instance
            }
        } else {
            $restart = Invoke-FormaServer @('restart')
            $second = Invoke-FormaServer @('logs')
            if (!$restart.ready -or !$second.instance -or $first.instance -eq $second.instance) { throw 'Replacement instance not verified' }
        }
        $null = Invoke-FormaServer @('stop')
        if (!$process.WaitForExit(40000) -or $process.ExitCode -ne 0) { throw 'Supervisor did not exit cleanly' }
        $last = Invoke-FormaServer @('status')
        if ($last.supervisor -ne 'inactive') { throw 'Supervisor record remained after stop' }
        if ($Resources -and $Reliability) {
            # A separate launch preserves normal shutdown coverage. Only kill
            # this test's own supervisor using its retained process handle.
            $process.Dispose()
            $process = $null
            $out = Join-Path $folder 'orphan-events.jsonl'
            $err = Join-Path $folder 'orphan-stderr.log'
            $process = Start-Process -FilePath $Cli -ArgumentList 'server start --json --timeout 180' -WorkingDirectory $dir -RedirectStandardOutput $out -RedirectStandardError $err -PassThru
            $null = $process.Handle
            $deadline = [DateTime]::UtcNow.AddSeconds(300)
            do {
                if ($process.HasExited -or [DateTime]::UtcNow -gt $deadline) { throw 'Orphan setup failed' }
                Start-Sleep -Milliseconds 250
            } until (Select-String -LiteralPath $out -SimpleMatch '"ready":true' -Quiet)
            $before = Invoke-FormaServer @('logs')
            $orphan = $true
            $process.Kill()
            if (!$process.WaitForExit(10000)) { throw 'Supervisor did not exit' }
            $survivor = Invoke-FormaServer @('logs')
            if (!$before.instance -or $survivor.instance -ne $before.instance) { throw 'Surviving instance changed' }
            $null = Invoke-FormaServer @('stop')
            $orphan = $false
            $last = Invoke-FormaServer @('status')
            if ($last.supervisor -ne 'inactive' -or (Test-Path -LiteralPath 'runtime/lease') -or (Test-Path -LiteralPath 'runtime/.supervisor.json')) {
                throw 'Offline editing still blocked after orphan stop'
            }
            Save-Evidence 'orphan-stop' @{ supervisor=$last.supervisor; lease=$false }
        }
    } finally {
        try {
            if ($process -and ($orphan -or !$process.HasExited)) {
                & $Cli server stop --profile $Name
                if (!$process.WaitForExit(40000)) { Write-Warning "Inspect $folder. No forced termination attempted." }
            }
        } finally { Pop-Location }
    }
}
Push-Location -LiteralPath $folder
try {
    $env:TEMP = $folder
    $env:TMP = $folder
    $env:FORMA_DATA_DIR = Join-Path $folder 'store'
    $manifest = Join-Path $PSScriptRoot 'checksums.sha256'
    if (Test-Path -LiteralPath $manifest) {
        foreach ($line in Get-Content -LiteralPath $manifest) {
            $expected, $name = $line -split '  ', 2
            $actual = Get-ServerSha256 (Join-Path $PSScriptRoot $name)
            if ($actual -ne $expected) { throw "Kit checksum mismatch $name" }
        }
    }
    Save-Evidence 'cli' @{ sha256=(Get-ServerSha256 $Cli) }
    & $Cli sdk install --path $SdkRoot
    if ($LASTEXITCODE -ne 0) { throw 'SDK verification failed' }
    if (!$ProfileOnly) {
        $source = @('--artifact',$Artifact,'--public-key',$PublicKey,'--manifest-sha256',$ManifestSha256)
        $null = Invoke-FormaServer (@('update','--check') + $source)
        $null = Invoke-FormaServer (@('install') + $source)
        $null = Invoke-FormaServer @('install')
    }
    $null = Invoke-FormaServer @('new','northern-lights','--port',"$Port")
    $null = Invoke-FormaServer @('new','two-player')
    $fixture = Join-Path $SdkRoot 'fixtures\server\two-player'
    $target = Join-Path $folder 'two-player'
    # Copy only the verified SDK fixture into this new disposable profile.
    foreach ($item in Get-ChildItem -LiteralPath $fixture -File -Recurse) {
        $rel = $item.FullName.Substring($fixture.Length + 1)
        $dest = Join-Path $target $rel
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest)) | Out-Null
        [IO.File]::WriteAllBytes($dest,[IO.File]::ReadAllBytes($item.FullName))
    }
    $cfg = Join-Path $target 'server.toml'
    [IO.File]::WriteAllText($cfg,[IO.File]::ReadAllText($cfg).Replace('port = 7777',"port = $Port"),$utf8)
    $listing = Invoke-FormaServer @('list')
    foreach ($name in 'northern-lights','two-player') {
        $validation = Invoke-FormaServer @('validate','--profile',$name)
        if (!$validation.valid -or $validation.fingerprint -ne '9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5') { throw 'Wrong SDK or profile' }
        if ($listing.profiles -notcontains $name) { throw 'Profile not registered' }
        $initial = Invoke-FormaServer @('status','--profile',$name)
        if ($initial.supervisor -ne 'inactive') { throw 'Profile already active' }
    }
    if ($ProfileOnly) { Write-Host 'Profile checks passed. Native server not exercised.'; return }
    Test-Instance 'northern-lights' $false
    Test-Instance 'two-player' $true
    Write-Host 'Dedicated server integration passed. No live player was kicked.'
} finally {
    Pop-Location
    $env:FORMA_DATA_DIR = $old
    $env:TEMP = $oldTemp
    $env:TMP = $oldTmp
}
