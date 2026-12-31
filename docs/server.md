# Local dedicated servers

## First server

You can prepare a server now with just the CLI. In a folder outside any game project, run

```sh
forma server new my-server
cd my-server
forma server validate
```

This creates a private Greybox world on your computer. It needs no extra gameplay packages. An empty installation field means the profile is valid and you still need a compatible server. Keep the whole folder when backing it up. To create a second server use a different name and port, for example `forma server new second --port 7778` from the parent folder.

There is no approved public download yet. The earlier 08C server uses a different SDK and cannot be managed by these commands. Once an operator has installed an approved engineering build, run `forma server start` in the profile folder. Leave the terminal open. Wait for **ready** before connecting. Press Ctrl+C to request a graceful stop.

## Installing an engineering build

Obtain a directory containing `artifact.json`, detached `artifact.sig` and `server.zip`. Get the base64 Ed25519 **public** key and lowercase manifest SHA-256 from an independent trusted build handoff. Never copy trust values from the archive. Run as the ordinary local operator.

```sh
forma server install --artifact "$BUILD" --public-key "$KEY" --manifest-sha256 "$SHA"
forma server validate --profile my-server --require-install
forma server start --profile my-server --timeout 120
```

All server commands are local. Bare `install` and `update` verify the current selection and report a missing build when none is available. No release feed is configured. For a replacement, use the same three options with `update --check` to fully stage and verify without activation. Repeat with `update` to switch future launches. Running instances keep the prior build until a successful restart. To roll back, install the previous approved bundle again with its original pins. Gameplay updates use separate resource commands.

The manifest pin covers the source revision, build ID, configuration, source engine identity, platform, architecture, requirements, entrypoint and complete file table. Server signing is independent of SDK distribution and content signing. SDK fixture and release keys are rejected. Require Framework 1.0.0, the exact 08A fingerprint, control 1, exact host OS string from Rust sysinfo System::long_os_version, a native binary and a self-contained build. No external dependency inventory is attested yet. The signed ZIP must use regular stored or deflated files with exact paths, lengths and hashes. Explicit directory entries, links, duplicates, case collisions and unknown files fail verification. Target recognition alone makes no platform support claim.

The default operator store is under the [Forma data directory](runtime-integration.md) in `framework-1/servers`. Set an absolute `FORMA_DATA_DIR` outside projects for an isolated store. Only the installation pointer changes atomically after complete verification. Interrupted staging directories under `installs/.incoming-*` are ignored. Retry with the same trusted bundle. Keep previous builds while any server may reference them. If a final directory has been modified, verify that no instance uses it and move it aside for investigation before reinstalling.

## Profiles and commands

Use a unique lowercase slug beginning with a letter. The folder and `server.toml` profile must agree. Selection uses the current directory or an ancestor with a single unambiguous profile. Use `--profile NAME` to select a registered profile from elsewhere. Named selection uses a private index of absolute paths, so a moved folder should be used directly. Nested profiles and profiles inside packages are rejected.

| Command after `forma server` | Behavior |
| --- | --- |
| `list` | Show registered names |
| `validate` | Verify configuration, policy, lock, storage and the active installation if present |
| `start` | Launch a foreground supervisor with an exclusive profile lease |
| `status` | Show capacity, players, maintenance and native state or local supervisor condition |
| `logs --after 0 --follow` | Poll the native event ring using an exclusive cursor. Check dropped counts. Start a new cursor after restart |
| `stop` | Request drain and wait for exit within the configured grace period |
| `restart` | Request drain and wait for the original supervisor to verify clean exit, revalidate and obtain fresh readiness |
| `resources list` | Read ordered resource pages including generation and state |
| `resources refresh` | Ask native to validate the catalog without activating code |
| `resources start ID`, `ensure ID`, `stop ID`, `restart ID`, `reload ID` | Read the current generation and request the authorized native operation |

Add `--json` for one schema-1 JSON object per result or progress event. Exit 0 means command completion, 1 means an operational failure and 2 means invalid arguments. For a running foreground command inspect `ready: true` on the readiness event. A successful status query can report an inactive profile. Native errors retain their approved code. After a timeout inspect status and resource generations before any retry. A timeout gives no rollback guarantee.

## Configuration and recovery

Edit `server.toml` while stopped. Keep the private loopback bind and built-in Greybox map. Give each running profile a distinct UDP port. Set maxPlayers from 1 to 128, adjust queue, maintenance and logging, then validate. Reserved seats need priority IDs. In whitelist mode include those IDs in the whitelist. Availability of identity, script admission, storage and other runtime services still needs native validation. UTC restart entries use unique HH:MM times with no catch-up at launch. Use the profile's data, cache, logs and backups directories separately. Keep runtime private. Use mode 700 for directories on Unix or operator-only access on Windows.

The Greybox default uses `experience = "none"`, no roots and no lock. Empty-byte SHA-256 pins denote absent operator files. Do not add empty JSON files. For custom content use `experience/experience.toml`, explicit locked path sources beneath `experience/packages/`, and `experience/forma.lock`. Pin the exact lock bytes in resources.lockSha256 and start only declared roots. The offline checker rejects unsupported registry pins. For each optional `operator/access.json`, `network.json` or `security.json`, review the SDK policy and pin the exact file digest in the operator table. Keep credentials outside these files. Preserve line endings. The SDK two-player fixture demonstrates the complete layout. Migrate legacy server.json manually into a fresh profile, checking player limits, admission, maintenance, name and port before retiring the old configuration.

- **Port busy** — stop the other listener or change the port and revalidate.
- **Stale** — a recorded process exited. A new launch checks for a matching exited instance before cleaning up. For unknown or mismatched discovery, independently verify exit and move stale records aside. Never kill a process by PID alone.
- **No discovery or readiness** — verify the 08D build, operator permissions and socket path length. Use a short profile path on Unix. Check native logs locally. A bound port or a startup log line cannot establish readiness.
- **Drain timed out** — inspect the still-running instance before intervention. No recorded PID is force-killed. A crash prevents automatic restart.
- **Unauthorized or unsupported** — check the native build and operator grants. A reload that returns restart_required needs a drained restart.

## Rust and native handoff

08E can use `forma::server::Manager::open` or `Manager::at` with a private absolute store. Use `create`, `list`, `profile`, `Profile::validate`, `install`, `active`, `supervise` and `request`. The blocking supervisor takes a cancellation callback and event sink. Keep it on a worker thread. Requests take an Operation, including Manage(Action, id). Downcast native denials to Rejection for code and method. Keep endpoint metadata, process identity and all trust inputs in Rust. Authorize and project views before exposing them to a dashboard.

08D still needs to confirm the following transport bindings. They are local adapter choices where 08A leaves the concrete mapping open. Launch the direct executable with the profile as working directory, reading server.toml there. Arguments follow 08C map, Port, unattended, log, abslog, FormaOperator, FormaSaved and optional FormaExperience conventions. The server must honor the pinned bind and reject conflicts. Publish owner-only `runtime/<profile>.json` atomically after listening, using a new instance and endpoint per launch. Resolve the endpoint to `runtime/<token>` on Unix or `\\.\pipe\forma-<token>` on Windows. Require a local-only operator ACL, OS peer checks on both ends, the direct child PID and exact build ID. The CLI uses fresh authenticated connections, one outstanding request, and protocol 1 framed JSON. Native owns starting, ready, draining, stopped and failed. Loading configuration, world, resources and networking are distinguishable only through structured native log codes when emitted. The supervisor reports its own process creation, initialization and stop events separately.

On Windows use `scripts/Test-Server.ps1 -Cli .\forma.exe -ProfileOnly` to exercise private profile management, then supply `-Artifact`, `-PublicKey` and `-ManifestSha256` in place of `-ProfileOnly` for a real approved server. Use a standard user account. The script prints its isolated evidence directory and never changes the firewall.
