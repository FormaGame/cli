# Forma CLI reliability maintenance C6–C8

**PARTIAL** — Local implementation and controlled integration passed. Windows kernel sharing behavior, Windows PowerShell 5.1 and real Unreal remain unverified on this patch. No push, tag, publication or deployment. No changes to the server, SDK or Manager repositories.

## Inputs and portable outputs

The three main branches matched the requested revisions at review. The [native integration receipt](https://github.com/FormaGame/forma/blob/73a06c8bd0e6c5cbd504b2062c25f39e6c082c3c/08BD-Integration-receipt.md) describes tests on the earlier f559ac7 kit. Its signed bundle is on the Windows team's machine. That evidence does not certify this CLI.

| Input or file | Revision or SHA-256 |
| --- | --- |
| FormaGame/cli base | `c8090d5b5373b3cb40bb90ac4f3eb750317a900a` |
| FormaGame/forma | `73a06c8bd0e6c5cbd504b2062c25f39e6c082c3c` |
| FormaGame/sdk | `bb54f37f85ad1ab985b7a8fd54aa7c9be1928ed6` |
| SDK distribution source | `bb8ca98a30bea2b4b241f271c77630236acbd1c6` |
| Framework 1.0.0 fingerprint | `988ffbcdd1e26da08e65daed478978c9e800847100c18da7ac03aed13e4504ac` |
| SDK archive | `3123477f295b23cbc846c14fe91eca11658059a3deb13364f24e79fd2a50e2f5` |
| SDK lock | `de8a836dbcfd6b5fdd1fa9f476a2a19c14dfbe269e7cf1df202c16413d460972` |
| dist/C6/C6.patch | `7448fb9b101ebcd41ab13393ce170f5ed7f23e2bc7c84818fada55b8cbb0e9f0` |
| target/release/forma, macOS arm64 | `5702e1704e87cf96a254b640d5cabdb3b2aa9c5e1b02df1bacd188bb2ad3b46a` |
| target/x86_64-pc-windows-gnu/release/forma.exe | `d28ccabff532930c309d52f49f8be37e8d4e372fbd838a2fd77bdd5bd709dd84` |
| dist/C6/forma-C6-C8-windows-x64.zip | `3b76b5a00d5fed769e00f9a273ae6ce2c32b1bffab944f75d1f885d2d6e1bc4f` |

The full-index binary patch contains all 14 implementation, test, workflow and documentation changes. It excludes this receipt and ignored outputs. Apply on a clean CLI base with `git apply --check C6.patch` then `git apply C6.patch`. The kit uses the workflow assembly logic with local source and runner metadata, patch digest, extracted SDK path and GNU cross-target. It contains the CLI, scripts, SDK and checksums. The native server is supplied separately.

## Findings and corrections

**C6.** [IntegrationIssues.md](https://github.com/FormaGame/forma/blob/73a06c8bd0e6c5cbd504b2062c25f39e6c082c3c/Docs/IntegrationIssues.md) records 29 refusals in 36 restarts and three terminated followers. The old single try_lock made every poll compete with management, including time spent hashing the executable.

- `src/server/coordination.rs`, `mod.rs` and `runtime.rs` add per-profile FIFO admission with OS-locked tickets, stale slot reclamation, 5–50 ms backoff, a ten-second queue cap, caller deadlines and cancellation. External tools still use the canonical control.guard. No waiter owns a native lease. The supervisor holds supervisor.lock across generations. Control stays exclusive through identity checks, generation reads, command, acknowledgement and intent publication. Exit observation and replacement waiting release the guard. Fresh readiness confirmation takes a new transaction.
- `src/server/install.rs` hashes a tracked ready Windows image before admission while holding a read handle that excludes writes and deletion. It verifies the signed path again and compares volume and file IDs under the guard. Changed installation digests require fresh verification. Full installation checks remain on launch.
- `src/server/cli.rs`, `control.rs` and `profile.rs` expose typed failures and bound log polling. A follower backs off on contention. A replacement ends the old stream with instance_replaced before its cursor can reach another server. Begin again at zero.

**C7.** The earlier Windows run saw native readiness followed by ready=false on disk and a missing supervisor. The old startup error path killed the child on any publication error. The original OS error was never captured. A sharing violation remains a plausible cause. The controlled peer reproduced a real publication failure by obstructing the record destination after authentication. The supervisor reported the readiness publication stage, the record remained at ready=false, and authenticated status and shutdown worked after restoring access.

- `src/developer/sdk/store.rs` preserves filesystem errors through the synced, same-directory atomic replace. Server metadata operations retry Windows errors 5, 32 and 33 only, with backoff limited to two seconds or the remaining deadline. Permanent failures surface. Native mutations are never replayed.
- `runtime.rs` serializes readiness publication, correlates clean exit and failure stages to the prior instance, and leaves a ready leased server recoverable on publication failure. A live supervisor is required for managed restart. Never kill a recorded PID.

**C8.** Windows PowerShell 5.1 can bind defaults before PSScriptRoot is initialized. `scripts/Test-Server.ps1` resolves omitted CLI and SDK paths after binding. Explicit paths still use literal resolution. The other local test entry point has no parameter defaults referencing PSScriptRoot. The native suite adds -RestartCycles for repeated follow, status, resource restart, new event, host replacement and cursor checks.

## Validation

- macOS 26.6 arm64, rustc 1.100.1. Formatting, strict Clippy on host and Windows GNU, both release builds and offline Cargo packaging passed. Cargo verified the packaged crate separately from repository tests.
- The all-target suite passed 144 Rust tests plus the standalone Unix peer. Repeated release stress runs passed 50 consecutive replacements and 100 concurrent commands per run. Four workers each ran 25 requests under follow. The final run also checked a fresh manage.restart event, explicit cursor retirement, separate profiles, a wrong reply ID, failed startup, supervisor loss, clean shutdown and recovery from failed publication.
- Lock tests covered 100 transactions across five simultaneous workers, cancellation, expiry and recovery. Metadata tests covered concurrent readers, 50 atomic replacements, simulated Windows errors and permanent refusal. The Windows-only test holds a real handle without delete sharing, checks old bytes after refusal, releases it and checks successful publication. It compiled here but still needs Windows execution.
- `tests/server_peer.rs`, `tests/windows_pipe.rs`, `tests/server_profile.ps1` and `.github/workflows/check.yml` cover the above scenarios. Windows profile cancellation runs with the temporary standard account. Both shells run explicit paths and fresh -File defaults with spaces and ë. PowerShell 7.7.1 passed locally. The Windows test executables cross-compiled. Linux stress and Windows MSVC jobs require a later authorized CI run.
- Rebuilt and verified the fixture-signed SDK, provider projection, all 81 SDK entries, server fixtures, 37 packages, 111 archives, offline and frozen installs and editor link. Verified all 90 kit checksums and compared the extracted CLI and script to the working build.

## Reproduction

From the CLI root use a private copy of the distribution source at dist/C6/sdk, Python 3.14 and Lua 5.4. Use an empty extraction destination. The workflow automates SDK generation and pin checks.

```sh
export FORMA_DATA_DIR="$PWD/dist/C6/data"
export FORMA_SDK_FIXTURES="$PWD/dist/C6/sdk/dist/framework/1.0.0"
export FORMA_SDK_EXTRACTED="$PWD/dist/C6/sdk/dist/unpacked-ci"
(
  cd dist/C6/sdk
  python3.14 scripts/package.py --check
  python3.14 scripts/package.py --verify dist/framework/1.0.0 --fixture --public-key "$(cat distribution/fixtures/public.key)" --extract dist/unpacked-ci
  python3.14 scripts/server.py lock dist/framework/1.0.0 > ../sdk-lock.json
  python3.14 scripts/server.py fixtures "$PWD/fixtures/server"
)
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
FORMA_SERVER_STRESS=1 cargo test --release --locked --test server_peer
cargo build --release --locked --bin forma
cargo package --offline --locked --allow-dirty
python3.14 dist/C6/sdk/scripts/check_resources.py --cli "$PWD/target/release/forma" --luac "$(command -v luac)"
(umask 077 && pwsh -NoProfile -NonInteractive -File tests/server_profile.ps1 -Cli "$PWD/target/release/forma" -Workspace "$PWD/dist/C6" -SdkRoot "$FORMA_SDK_EXTRACTED")
```

With LLVM-MinGW on PATH and the Windows GNU Rust target installed, run

```sh
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-clang
export AR_x86_64_pc_windows_gnu=llvm-ar
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-clang
cargo clippy --locked --target x86_64-pc-windows-gnu --all-targets --all-features -- -D warnings
cargo test --locked --target x86_64-pc-windows-gnu --no-run --lib --test windows_pipe
cargo build --release --locked --target x86_64-pc-windows-gnu --bin forma
```

## Windows and Manager handoff

On Windows 11 x64, verify the ZIP digest, extract into a new directory with spaces and ë, then verify checksums.sha256 as in README.txt. Use a standard account. From that directory run

```powershell
powershell.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
pwsh.exe -NoProfile -File .\Test-Server.ps1 -ProfileOnly
$bundle = Read-Host 'Private signed Bundle-Shipping directory'
$key = Read-Host 'Independently approved engineering public key'
$sha = Read-Host 'Approved lowercase artifact.json SHA-256'
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -Port 17777 -RestartCycles 50
```

Use the private three-file layout described in server.md. Reconfirm the key and manifest digest for the actual build. Keep clients disconnected. Collect evidence.jsonl, follow logs and supervisor events from the printed workspace. Confirm every restart records a different ready instance, follow receives the new event, and both profiles finish inactive. Repeat the native team's Tools/Server/Test-Cli.ps1 Install, Life, Resources and Failure groups against this CLI. On a Windows source checkout run `cargo test --locked --lib windows_denied_delete_share_preserves_old_record_then_recovers` to verify the sharing hypothesis independently.

For the Manager backend, use `Manager::request_until` on a bounded worker, `Manager::log_page` with an instance and cursor, and `supervise` on its own worker. Keep the original `request` API for ordinary calls. Downcast local errors to `Failure` and native denials to `Rejection`. Reconcile ambiguous outcomes before a new mutation. See [server.md](docs/server.md#long-running-rust-consumers) for codes, cancellation and recovery. No Manager implementation is included.
