# Local dedicated servers

## Managed server

An installer can register a combined engineering bundle once per operator. See the [09G distribution handoff](../09G-receipt.md) for the required approvals. Keep the verified directory in place. Once registered, run these commands from a writable parent outside any project.

```sh
forma server create my-server --preview
forma server create my-server
cd my-server
forma server doctor
forma server start
```

With a registered bundle, start checks Manager ownership and launches the verified component if needed. Use `server manage` to run it in the foreground. Neither command opens a browser. `start --headless` and `start --unattended` retain Manager supervision. Use `start --provider` only where the provider already runs Manager. Keep the server terminal open. Use `server status`, `server restart` and `server stop` from another terminal in the profile directory.

### Import an existing profile

Stop the server and its supervisor. Inside the private profile, run `forma server import --preview --json`. Check the path, packages and fingerprint. Run `forma server import --expected PROFILE_SHA256` with the returned `profileSha256`. You can also pass the folder as an argument. Registration keeps the folder in place and materializes missing resources from verified local sources. Keep the original folder. Registration refuses a conflicting name.

### Packages and settings

Use `forma server create poll --recipe forma.voting --packs PATH_TO_PACKS --prepare-only` to prepare an offline profile without a server build. Use the reviewed Packs root, or omit `--packs` for a registered bundle or a catalog beside the executable. Available recipes are `forma.base`, `forma.empty` and `forma.voting`.

`server packages --json` reads the offline inventory. `server resources list` queries a running instance. To replace the complete package set and its operator policies, stop the instance, back up custom changes and run

```sh
forma server deploy --recipe forma.voting --preview --json
forma server deploy --recipe forma.voting --expected PROFILE_SHA256
```

Use the digest from `current.profileSha256`. Pass the same optional `--settings settings.json` on both commands for overrides such as `{"demo.voting":{"voting.question":"Next map?"}}`. Review permissions and files before applying. Redeployment replaces the whole experience and operator directory, including local changes. Choosing Base clears gameplay packages. Start the server again after deployment. If interrupted, stop all launchers and run `forma server recover` from the profile. Keep the private backups.

For an ordinary configuration edit use `forma server edit changes.json --expected PROFILE_SHA256` with the digest from `server packages --json`. A patch such as `{"port":7778}` preserves other settings. To migrate a legacy moderation ledger, stop the server, back up the profile and run `forma server import-bans` with the approved 09F runtime active. Verify the new ledger and timestamped original in `data`. Only use `--none` for an absent ledger after independently confirming there have never been bans. Restore missing history from backups.

## Standalone server

You can prepare a server now with just the CLI. In a folder outside any game project, run

```sh
forma server new my-server
cd my-server
forma server validate
```

This creates a private Greybox world on your computer. It needs no extra gameplay packages. An empty installation field means the profile is valid and you still need a compatible server. Keep the whole folder when backing it up. To create a second server use a different name and port, for example `forma server new second --port 7778` from the parent folder.

There is no approved public download yet. The unsigned 08D package and earlier 08C builds require a rebuild against the current SDK. Once an operator has installed an approved engineering build, run `forma server start` in the profile folder. Leave the terminal open. Wait for **ready** before connecting. Press Ctrl+C to request a graceful stop.

## Installing an engineering build

Obtain a directory containing `artifact.json`, detached `artifact.sig` and `server.zip`. Get the base64 Ed25519 **public** key and lowercase manifest SHA-256 from an independent trusted build handoff. Never copy trust values from the archive. Run as the ordinary local operator.

```sh
forma server install --artifact "$BUILD" --public-key "$KEY" --manifest-sha256 "$SHA"
forma server validate --profile my-server --require-install
forma server start --profile my-server --timeout 120
```

All server commands are local. Bare `install` and `update` verify the current selection and report a missing build when none is available. No release feed is configured. For a replacement, use the same three options with `update --check` to fully stage and verify without activation. Repeat with `update` to switch future launches. Running instances keep the prior build until a successful restart. To roll back, install the previous approved bundle again with its original pins. Gameplay updates use separate resource commands.

The manifest pin covers the source revision, build ID, configuration, source engine identity, platform, architecture, requirements, entrypoint and complete file table. Server signing is independent of SDK distribution and content signing. SDK fixture and release keys are rejected. Require Framework 1.0.0, the exact 09D fingerprint, control 1, the canonical OS family (Windows 11 workstation on Win64), native architecture and a self-contained build. No external dependency inventory is attested yet. The signed ZIP must use regular stored or deflated files with exact paths, lengths and hashes. Explicit directory entries, links, duplicates, case collisions and unknown files fail verification. Target recognition alone makes no platform support claim.

The default operator store is under the [Forma data directory](runtime-integration.md) in `framework-1/servers`. Set an absolute `FORMA_DATA_DIR` outside projects for an isolated store. Only the installation pointer changes atomically after complete verification. Interrupted staging directories under `installs/.incoming-*` are ignored. Retry with the same trusted bundle. Keep previous builds while any server may reference them. If a final directory has been modified, verify that no instance uses it and move it aside for investigation before reinstalling.

## Profiles and commands

Use a unique lowercase slug beginning with a letter. The folder and `server.toml` profile must agree. Selection uses the current directory or an ancestor with a single unambiguous profile. Use `--profile NAME` to select a registered profile from elsewhere. Named selection uses a private index of absolute paths, so a moved folder should be used directly. Nested profiles and profiles inside packages are rejected.

| Command after `forma server` | Behavior |
| --- | --- |
| `list` | Show registered names |
| `validate` | Verify configuration, policy, lock, storage and the active installation if present |
| `start` | Launch a foreground supervisor holding only the supervisor lock across launches |
| `status` | Show capacity, players, maintenance and native state or local supervisor condition |
| `health`, `readiness`, `stats` | Query liveness, startup state and runtime counters |
| `players`, `kick PLAYER CONNECTION` | Query players and remove an exact connection |
| `validate-config SHA256` | Check the exact staged or current server.toml digest on the native host |
| `logs --after 0 --follow` | Poll the native event ring using an exclusive cursor. Check dropped counts. Start a new cursor after restart |
| `stop` | Request drain and wait for exit within the configured grace period |
| `restart` | Request drain and wait for the original supervisor to verify clean exit, revalidate and obtain fresh readiness |
| `resources list` | Read ordered resource pages including generation and state |
| `resources refresh` | Ask native to validate the catalog without activating code |
| `resources start ID`, `ensure ID`, `stop ID`, `restart ID`, `reload ID` | Read the current generation and request the authorized native operation |

Add `--json` for one schema-1 JSON object per result or progress event. Exit 0 means command completion, 1 means an operational failure and 2 means invalid arguments. For a running foreground command inspect `ready: true` on the readiness event. A successful status query can report an inactive profile. Native errors retain their approved code. After a timeout inspect status and resource generations before any retry. A timeout gives no rollback guarantee.

## Configuration and recovery

Edit `server.toml` while stopped. Keep the private loopback bind and built-in Greybox map. Give each running profile a distinct UDP port. Set maxPlayers from 1 to 128, adjust queue, maintenance and logging, then validate. Reserved seats need priority IDs. In whitelist mode include those IDs in the whitelist. Availability of identity, script admission, storage and other runtime services still needs native validation. UTC restart entries use unique HH:MM times with no catch-up at launch. Use the profile's data, cache, logs and backups directories separately. Keep runtime private. Use mode 700 for directories on Unix or operator-only access on Windows.

The Greybox default uses `experience = "none"`, no roots and no lock. Empty-byte SHA-256 pins denote absent operator files. Do not add empty JSON files. For custom content use `experience/experience.toml`, explicit locked path sources beneath `experience/packages/`, and `experience/forma.lock`. Pin the exact lock bytes in resources.lockSha256 and start only declared roots. The offline checker rejects unsupported registry pins. For each optional `operator/access.json`, `network.json` or `security.json`, review the SDK policy and pin the exact file digest in the operator table. Keep credentials outside these files. Preserve line endings. Pin every additional file relative to operator/ under [operator.files], including selection.json and config layers. Include explicit allow, deny and roles arrays for everyone and each player. Run `forma install --frozen` in experience before launch. Installed resources and any retained sources must match the lock. The SDK two-player fixture demonstrates the complete layout. Migrate legacy server.json manually into a fresh profile, checking player limits, admission, maintenance, name and port before retiring the old configuration.

- **Port busy** — stop the other listener or change the port and revalidate.
- **Stale** — a recorded process exited. A new launch checks for a matching exited instance before cleaning up. For unknown or mismatched discovery, independently verify exit and move stale records aside. Never kill a process by PID alone.
- **No discovery or readiness** — verify the 09D build, operator permissions and socket path length. Use a short profile path on Unix. Check native logs locally. A bound port or a startup log line cannot establish readiness.
- **Drain timed out** — inspect the still-running instance before intervention. No recorded PID is force-killed. A crash prevents automatic restart.
- **Unauthorized or unsupported** — check the native build and operator grants. A reload that returns restart_required needs a drained restart.

## Rust and native handoff

08E can use `forma::server::Manager::open` or `Manager::at` with a private absolute store. Use `create`, `list`, `profile`, `Profile::validate`, `install`, `active`, `supervise` and `request`. The blocking supervisor takes a cancellation callback and event sink. Keep it on a worker thread. Requests take an Operation, including Manage(Action, id). Downcast native denials to Rejection for code and method. Keep endpoint metadata, process identity and all trust inputs in Rust. Authorize and project views before exposing them to a dashboard.

Native owns `runtime/lease`. Hold `runtime/supervisor.lock` across restarts and use `runtime/control.guard` for each command, releasing it before waiting for exit or replacement. Launch the signed `Forma/Binaries/Win64/FormaServer-Win64-Shipping-Cmd.exe` from the profile folder with exactly `-FormaProfile="<absolute profile directory>" -unattended`. The profile supplies the map and all settings.

Read private `runtime/<profile>.json`. Check the approved build, process image and creation time, pipe server PID, operator, instance and protocol. Connect to `\\.\pipe\forma-<endpoint>` on Windows. Protocol 1 uses a four-byte little-endian length and at most 65536 UTF-8 JSON bytes. Send hello first and keep one request outstanding. A fresh ready response is required after replacement. For direct launches or a lost supervisor, use status then stop and start under supervision. Never relaunch on a lost response. A resource restart cycles running code. Reload asks the host to accept new files and may require a full restart if players are connected or policy, capabilities or client files changed.

### Package paths and recovery

Run `forma add ./packages/echo` or `forma add packages/echo` inside the experience. Both write `packages/echo` into the manifest and lock. Windows also accepts `.\packages\echo`. Use portable relative names beneath packages/ even if the parent workspace contains Unicode. Linked paths and parent traversal are refused. For a matching legacy pair starting with `./packages/`, CLI validation and frozen installation preserve the original bytes. For a native consumer requiring canonical origins, explicitly re-add the same reviewed source while stopped, review the manifest and lock diff, pin the new lock SHA-256 in server.toml, install frozen and validate before launch.

During restart, status may report `initializing`. Draining reads can return `busy`. After supervisor loss, use `forma server stop` on the surviving server. Following authenticated drain and confirmed exit, the CLI reacquires supervisor.lock then control.guard and retires only the matching record. A replacement, uncertain identity or damaged state requires inspection. Never delete the native lease. Wait for `inactive` and check both locks and lease absence before offline edits.

### Long-running Rust consumers

Use a worker per profile and pass a monotonic deadline and a cancellation callback to `Manager::request_until`. The existing `request` method remains available. Keep `supervise` on a separate worker with its own stop signal and forward events promptly. Never hold a UI lock or a second copy of control.guard across these calls. The CLI serializes each full transaction with the profile's control.guard. Live tickets under runtime/.control-wait give waiting clients a turn before a new poll. The next admission reclaims unlocked tickets, including those left by an interrupted process. External tools must still honor control.guard.

For a long-lived stream, keep one `manager.log_reader(&profile, None)` on the profile worker. Call `reader.page(after, deadline, &cancel)` starting at zero and advance only to the last returned sequence. The reader binds the instance before sending the next request. To resume a saved cursor, pass its instance as `Some(instance)`. Drop the reader on retirement, cancellation, profile switch or replacement so Windows releases its read handle. No control guard or connection is held between pages. Each page checks the signed installation, file identity, lease, process birth and control peer. The CLI backs off from 100 to 800 ms for empty pages and retries transport unavailability for up to two seconds between attempts.

The stateless API remains available. Use `Manager::log_page` with zero and no instance for a new stream. Keep the returned instance with the last sequence, even for an empty page. Pass both into subsequent calls. Release the worker between polls. Log following retries temporary contention and ends explicitly with `instance_replaced` when another instance takes over. Start a new stream with a zero cursor. A stopped server returns `unavailable`.

Downcast errors to `forma::server::Rejection` for native codes and `forma::server::Failure` for local categories. The latter exposes `code()` for JSON clients. Use the following recovery rules.

| Code | Response |
| --- | --- |
| `not_found` | A typed `Rejection`. A valid lifecycle target was absent from the complete catalog, or the runtime rejected the target. Refresh the list and check the ID. |
| `busy` | Back off and coalesce reads. Control admission waits up to ten seconds or the caller deadline. |
| `timeout`, `cancelled` | Stop waiting. Check status and generations before considering another mutation. Cancellation during admission prevents dispatch. An in-flight transaction can finish under its original deadline. |
| `instance_replaced` | Discard prior cursors and generations and authenticate a new session. |
| `invalid_profile` | Check profile location, schema and pins. |
| `startup_failed`, `shutdown_failed` | Inspect the lifecycle stage and the supervisor terminal. After publication failure, check status for a live native lease before any new launch. |
| `unavailable` | Check supervisor, lease and discovery. A surviving native process can be stopped through authenticated control. |
| `invalid_response` | Discard the connection. Investigate protocol or identity mismatch. |

Cancellation is cooperative. The caller's deadline caps queue and protocol waits, while local filesystem operations and mandatory intent publication can take additional time. Keep automatic retries limited to read operations. Never replay a mutation based on a missing acknowledgement.

## Windows engineering test

Use an ordinary Windows 11 x64 account. Extract the kit to a short local path outside any project. Check the ZIP digest against its handoff and follow README.txt to verify the contents before running scripts. Run the profile test from the extracted directory.

```powershell
.\Test-Server.ps1 -ProfileOnly
```

For native testing obtain the signed engineering triplet from the build owner. Verify the server key and manifest hash independently. The approved fingerprint is `9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5`. The signed manifest must declare engineering provenance with a null patch hash for clean source or the exact binary patch hash for modified source. Renaming an old archive cannot supply these attestations.

```powershell
$source = Read-Host 'Directory with the signed server files'
$key = Read-Host 'Approved base64 server public key'
$sha = Read-Host 'Approved lowercase artifact.json SHA-256'
$bundle = Join-Path $env:LOCALAPPDATA ("FormaBuild-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $bundle -ErrorAction Stop | Out-Null
$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
& icacls $bundle /inheritance:r /grant:r "*${sid}:(OI)(CI)F"
if ($LASTEXITCODE) { throw 'Cannot protect bundle' }
foreach ($file in 'artifact.json','artifact.sig','server.zip') {
    Copy-Item -LiteralPath (Join-Path $source $file) -Destination $bundle -ErrorAction Stop
}
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -Port 17777
```

The suite uses a new workspace under LocalAppData and a disposable store. Use `-Workspace` for another short, writable directory. It runs Greybox and two-player sequentially on loopback. Keep clients disconnected. It exercises all 13 methods including the missing-connection denial. Inspect evidence.jsonl and the supervisor events in the printed directory. Review local output for paths and identities before sharing. For a leftover process set `$env:FORMA_DATA_DIR = Join-Path $folder 'store'` with `$folder` set to that directory, then use `.\forma.exe server status --profile two-player` and `.\forma.exe server stop --profile two-player` as appropriate for each profile. Once both have exited, archive evidence and remove only the disposable workspace and private bundle copy. No firewall change or engine checkout is needed.

### C6–C8 regression

From the extracted kit, run the default-path smoke in both Windows PowerShell 5.1 and PowerShell 7. Use a new working directory containing spaces and Unicode. Explicit `-Cli` and `-SdkRoot` overrides remain available. For the full test use the private bundle and independent approval values above.

```powershell
powershell.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
pwsh.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -RestartCycles 50
```

The two-player profile runs a log reader during status and demo.echo restart, checks that a new manage.restart event arrives, then restarts the host and checks cursor retirement and a different ready instance. Each cycle starts a fresh reader. Keep the printed evidence directory and follow logs private. Report any failed cycle with its supervisor stage. The test never stops a process using a PID read from a file.

### C9–C13 regression

Use the same isolated bundle and approval values as above, with no connected players.

```powershell
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -RestartCycles 50 -Reliability
```

The suite checks all five missing resource actions. The optional reliability run samples follower CPU for 31 seconds on the first cycle, records responses during restart and exercises supervisor loss in a separate launch. It deliberately ends only its own test supervisor, confirms the same native instance survived and requests authenticated shutdown. Inspect `evidence.jsonl` for `follow-cpu`, `restart-queries` and `orphan-stop`. A sample with new bytes includes log delivery. Repeat on a quiet server to assess idle performance. The target is below 2% of one core.

## 09D library handoff

For admission, call `Manager::admission` with `admission.capabilities` first. Check the advertised methods and pass the returned instance to each subsequent call. Read the current generation from that instance before changing state. On replacement, conflict or a lost response, inspect again before deciding what to do. Never replay a mutation automatically. A base protocol 1 server remains usable for its existing methods.

The `server::deployment` module consumes strict SDK documents. Keep the allowlist, owner table, operator approval, capacity and trust roots independent of the submitted plan. Verify publisher signatures for each role. Supply full reviewed objects to `Recipe::stage` and retain the returned temporary directory through verification. Greybox without packages returns no experience. Use `profile_digest` for a read-only check of an existing profile.

`provision` takes a private root and an implementation of `Installer`. The backend must bind artifacts, reserve storage, snapshot, coordinate draining through the supervisor and check authenticated native health. Only the library commits inventory. Check the returned result status even on a successful Rust return. A pending journal blocks further writes. Compare the previous and proposed inventory with the files and running identity, complete recovery or restore the snapshot, then archive the journal after independent review. A failed rollback requires quarantine. Never remove the journal to force a retry. The CLI includes no hosted installer, identity service or production signer.
