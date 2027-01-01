# 09B · Forma CLI 1.0.0 reliability

**PARTIAL** pending native Windows confirmation. All five corrections passed local regression testing. No production release, commit, push, tag or other repository change was made.

## Source identity

- CLI base `9a7d51006c9116cee258798aea216a5222f86106`. The implementation is the working tree plus this receipt. The patch excludes this receipt. Recreate with `git diff --binary HEAD -- . ':!09B-receipt.md' >dist/09B/09B.patch`.
- Reviewed Forma `23373c38ce2f76f20d30db7be016dd8a7badc47c` including 08G integration results, integration issues and Windows integration guide. Reviewed Manager `a3b7c128136c73515edf97a39ff878bbe942a4eb` including 08F, Windows guide, API mapping, monitoring, supervision and offline editing.
- SDK distribution producer `bb8ca98a30bea2b4b241f271c77630236acbd1c6`. The canonical fingerprint remains `988ffbcdd1e26da08e65daed478978c9e800847100c18da7ac03aed13e4504ac`. Server descriptor lock digest `de8a836dbcfd6b5fdd1fa9f476a2a19c14dfbe269e7cf1df202c16413d460972`. Fixture archive SHA-256 `3123477f295b23cbc846c14fe91eca11658059a3deb13364f24e79fd2a50e2f5`. Protocol 1, manifest formats, trust roots and Framework version are unchanged.

## Findings and status

| Issue | Local result | Cause and correction | Windows acceptance |
| --- | --- | --- | --- |
| C9 | PASS | A catalog miss was an untyped error wrapped as invalid_response. Validate the requested resource against the control schema, require advertised management and complete validated pagination, then return a typed resources.manage Rejection with not_found. No mutation is sent for a miss. | Check all five actions and Manager HTTP 422. |
| C10 / M1 | PASS | The departed supervisor could no longer retire its draining record. After authenticated stop, wait for process exit and lease release. Retake supervisor.lock then control.guard and compare PID, birth, digest, instance, config and drain intent. Retire only matching state. A replacement, live lease or unknown ownership prevents cleanup. | Abruptly end the test supervisor, stop its survivor, edit and archive through Manager. |
| C11 | PASS | Readers could chase disappearing discovery while draining. Preflight could also check and reopen different supervisor files. Read a bounded generation through one checked handle. Return busy while draining and initializing status or busy before readiness. Handle native lease retirement locally. Corrupt records and unexpected I/O still fail. | Inspect concurrent reply counts during real restarts. |
| C12 | PASS | add persisted the verbatim path while server validation required packages/. Normalize equivalent relative spellings on add, including native Windows separators. Check each retained path component. Accept matching legacy manifest and lock spellings in memory after verifying pins. | Exercise both shells on Windows, including junction rejection and native loading. |
| C13 | PASS | A fresh executable digest on each idle page scaled with the size of the server. A scoped LogReader pins one verified handle, authenticates the signed path and rechecks identity each time. Idle polling backs off from 100 to 800 ms and resets on records. | Measure a quiet Shipping server and confirm event latency and cursor retirement. |

### Compatibility and boundaries

The CLI returns exit 1 and JSON `ok=false, code=not_found` for an absent valid lifecycle target. Native denials retain their codes. Malformed, unsupported and unavailable cases never become a catalog miss. The existing Manager maps typed rejections to 422. Changing that HTTP policy would be a separate Manager decision.

After supervisor loss the CLI never owns or deletes the native lease. Direct starts without matching managed metadata do not confer cleanup authority. An unconfirmed crash stays diagnostic. Validation, launch, mutations and normal stateless management keep their integrity checks. On Windows the verified reader denies write and delete sharing and compares volume and file IDs. Unix checks the open inode, path, link count, size, change and modification times and rehashes for whole-second change stamps. Each page uses a fresh authenticated connection and a short exclusive transaction. No new subprocess is launched per poll. The cursor stays bound to one instance. A transport outage gets a two-second retry window, subject to per-attempt deadlines. A replacement ends the stream explicitly. Drop the reader on stop or retirement.

Manager can keep its existing request and log_page calls. For the same polling optimization, retain one `manager.log_reader(&profile, saved_instance)` per stream and call `page(after, deadline, &cancel)` on the worker. Reset to a new reader and zero cursor after instance_replaced. Keep the existing offline checks and both locks. Once a CLI commit exists, update Manager's forma git rev and Cargo.lock to that exact SHA. No remote revision includes this patch yet.

Server-relative origins remain subject to the SDK's portable filename rules. Unicode workspaces and spaces in package paths are supported. Ordinary local projects also exercise Unicode source names. To migrate an old spelling for a strict native consumer, stop the server, run `forma add packages/echo` in the experience, review both files, repin the exact forma.lock SHA-256 in server.toml, install frozen and validate. No automatic migration changes lock bytes.

## Evidence

macOS 26.6 arm64, Rust 1.100.1 and PowerShell 7.7.1. Local processes, generated signed test packages and fixture SDK only. No Unreal runtime was used.

- Formatting, all-target check and Clippy with warnings denied passed. The locked all-target suite passed 146 standard tests plus the standalone Unix peer. This excludes a nested rerun of one unit test and the Windows-only harness. SDK checks passed for server fixtures, 37 packages, 111 archives, frozen and offline installs and editor linkage.
- The final release stress run passed 50 consecutive restarts, 100 additional concurrent commands under follow and 2,109 queries throughout the restart windows. No unexpected classifications, stale cursors or unexplained server_error occurred. See the counts below.
- Manager passed 17 ordinary tests and its separate packaged lifecycle test. An isolated Cargo manifest under dist/09B/consumer referenced unchanged Manager source, used the local CLI path and retained the locked dependency versions. The lifecycle binary ran from dist to fit the macOS Unix socket path limit. This caught a status regression during the interval before a supervisor publishes a record. Returning initializing preserved Manager's already_supervised response.
- The debug harness initially timed out before the stalled process published metadata under load. Moving the executable replacement test to a separate CLI process reduced the debug peer from 18 MiB to 4.3 MiB. The stall case now checks the exact readiness timeout within a four-second startup budget against a ten-second stall. The separate one-second failure case remains. The full suite and stress test were repeated successfully.
- PowerShell profile creation, add, frozen install, canonical and legacy server validation, checksum helper and default executable paths passed locally. Windows GNU Clippy, release cross-build and compilation of the library and windows_pipe test executables passed. Real Windows, MSVC, Linux, Windows PowerShell 5.1, the native reliability script and hosted CI remain unverified.

| Restart-window reader | Success | Busy |
| --- | ---: | ---: |
| status | 361 | 62 |
| health | 156 | 265 |
| stats | 162 | 261 |
| resources list | 154 | 267 |
| logs | 159 | 262 |

### Idle measurement

The opt-in release harness signs a synthetic 128 MiB server image. The peer emits one initial page then no new entries. The harness samples child user plus system CPU with getrusage before and after a 31-second follow interval and sends Ctrl+C. Only the follower is reaped in the sample. CPU includes initial verification and exit, while elapsed time starts after the first page. This conservatively overstates steady idle cost. The peer and supervisor are excluded. The original CLI SHA-256 was `5702e1704e87cf96a254b640d5cabdb3b2aa9c5e1b02df1bacd188bb2ad3b46a`.

| Release CLI | CPU seconds | Elapsed seconds | One core |
| --- | ---: | ---: | ---: |
| Base | 13.4382 | 31.208 | 43.060% |
| First optimized run | 0.3494 | 31.006 | 1.127% |
| Final | 0.3806 | 31.059 | 1.225% |

For an A/B rerun use this same harness in separate clean build directories, first applying only the test's image padding and idle measurement to the base CLI, then the entire patch. Run the idle command below in release mode. Do not infer native Windows numbers from this Unix test.

## Changed files and regressions

- `src/server/control.rs`, `src/server/tests.rs` cover typed catalog misses, malformed pages, invalid IDs, unsupported methods and permission denials.
- `src/server/runtime.rs`, `src/server/coordination.rs`, `src/server/mod.rs` cover guarded orphan retirement, replacement refusal, active lease, missing, damaged and changing records, and reader lifetime.
- `src/server/install.rs`, `src/server/cli.rs` implement handle verification, adaptive polling, transport recovery and interruptible waits.
- `tests/server_peer.rs` exercises all five absent and present targets, an interrupted connection, executable replacement, live log delivery, SIGINT, instance boundaries, concurrent queries, supervisor loss, two inactive reads, both edit locks and immediate edit and revalidation.
- `src/local.rs`, `src/server/profile.rs`, `tests/management.rs`, `tests/server_profile.ps1` cover path equivalence, traversal, symlinks, spaces, Unicode, frozen legacy bytes and SDK profile validation. CI runs the profile script as a standard user in both Windows shells.
- `scripts/Test-Server.ps1`, `.github/workflows/check.yml`, `docs/server.md` and this receipt provide native regression controls, kit guidance and downstream instructions.

## Reproduction

Run from the CLI root. SDK points to the verified producer already used locally. A new checkout can generate the equivalent fixtures with the SDK steps of the check workflow. Keep the distribution and extracted fixture paths separate.

```sh
export SDK="$PWD/dist/C6/sdk"
export FORMA_SDK_FIXTURES="$SDK/dist/framework/1.0.0"
export FORMA_SDK_EXTRACTED="$SDK/dist/unpacked-ci"
export FORMA_DATA_DIR="$PWD/dist/09B/data"
mkdir -p dist/09B
cargo fmt --check
cargo check --locked --all-targets --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo build --release --locked --bin forma
FORMA_SERVER_STRESS=1 cargo test --release --locked --test server_peer
FORMA_SERVER_IDLE=1 cargo test --release --locked --test server_peer
umask 077
dist/08BD/pwsh/pwsh -NoProfile -NonInteractive -File tests/server_profile.ps1 -Cli "$PWD/target/release/forma" -Workspace "$PWD/dist/09B" -SdkRoot "$FORMA_SDK_EXTRACTED"
root="$PWD"
(cd "$SDK" && /opt/homebrew/bin/python3.14 scripts/server.py fixtures "$PWD/fixtures/server" && /opt/homebrew/bin/python3.14 scripts/check_resources.py --cli "$root/target/release/forma" --luac /private/tmp/forma-sdk-lua548/src/luac)
export PATH="/private/tmp/forma04.muacSG/llvm/bin:$PATH"
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-clang AR_x86_64_pc_windows_gnu=llvm-ar CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-clang
cargo clippy --locked --target x86_64-pc-windows-gnu --all-targets --all-features -- -D warnings
cargo test --locked --target x86_64-pc-windows-gnu --no-run --lib --test windows_pipe
cargo build --locked --target x86_64-pc-windows-gnu --release --bin forma
git diff --check
```

The temporary consumer uses a copy of Manager's Cargo.toml with forma pointed at the CLI root, an explicit bin pointing to the unedited Manager src/main.rs and a copied lock with the forma git source line removed. Its tests/fixtures copy matches Manager. Run `cargo test --locked --offline --manifest-path dist/09B/consumer/Cargo.toml`. Set FORMA_TEST_PEER to the absolute release server_peer test binary. Run the resulting Manager test executable with `--ignored packaged_lifecycle` from the CLI dist directory.

## Local engineering artifacts

| Path | SHA-256 |
| --- | --- |
| `dist/09B/09B.patch` | `e91bf88896769efaae54a1a7f9b2c8df93aad36e746650bb577da72ccc46d7a8` |
| `target/release/forma` | `263996dd1b0d2d1772139faf64c8aea55b42a6c32b13266ea27c49da4a4991f9` |
| `target/x86_64-pc-windows-gnu/release/forma.exe` | `6d28ed186e996827948a5266002df29d5b4d13900c0467805281a3b6491d509f` |
| `dist/09B/forma-09B-win64-local.zip` | `dfec6f5502e499ae555be265e7277d816e13397736cdb98269c29e00846fe504` |

The ZIP is a local cross-build. CRC, all 90 listed payload digests and file-set equality passed. It includes the CLI, PowerShell entry point, instructions, local provenance, verified extracted SDK and four fixture assets. No Unreal distribution or credentials are included.

## Windows handoff

Use a standard Windows 11 x64 account with no clients connected. Verify the ZIP before extraction. Use a fresh short directory and leave UDP 17777 available. The server build owner must supply the private engineering triplet and independent approval values. Use the private copy procedure in server.md if necessary. Run inside the extracted kit.

```powershell
$ErrorActionPreference = 'Stop'
Get-Content checksums.sha256 | ForEach-Object {
    $expected, $rel = $_ -split '  ', 2
    if ((Get-FileHash -LiteralPath $rel -Algorithm SHA256).Hash -ne $expected) { throw "Kit mismatch $rel" }
}
powershell.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
if ($LASTEXITCODE) { throw '5.1 smoke failed' }
pwsh.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
if ($LASTEXITCODE) { throw '7 smoke failed' }
$bundle = Read-Host 'Private folder containing artifact.json, artifact.sig and server.zip'
$key = Read-Host 'Independently approved base64 Ed25519 server public key'
$sha = Read-Host 'Independently approved lowercase artifact.json SHA-256'
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -Port 17777 -RestartCycles 50 -Reliability
```

Keep evidence.jsonl, supervisor events and per-cycle logs private. Review all five missing target results, the idle sample with zero new bytes, response counts and 50 independent cursor retirements. The optional run ends only the supervisor it created for a separate disposable launch. It then verifies the survivor, requests authenticated stop and checks inactive status, no lease and no managed record. Inspect any failure before retrying. Use the cleanup instructions in server.md.

For the Manager team, after pinning the eventual CLI revision and building the dashboard, run from the Manager checkout with UDP 7777 free in the same shell.

```powershell
$env:FORMA_ARTIFACT = $bundle
$env:FORMA_PUBLIC_KEY = $key
$env:FORMA_MANIFEST_SHA256 = $sha
cargo test --locked --features dashboard
if ($LASTEXITCODE) { throw 'Manager tests failed' }
cargo test --release --locked --features dashboard packaged_lifecycle -- --ignored --nocapture
if ($LASTEXITCODE) { throw 'Native Manager lifecycle failed' }
```

Repeat the 08G external Manager checks for a missing resource and immediate edit and archive after Manager loss and orphan stop. Record the actual HTTP codes. Keep release authorization separate from this handoff.
