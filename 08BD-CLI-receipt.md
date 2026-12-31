# 08BD CLI native server integration

**PARTIAL** — The CLI implementation, local protocol and package checks passed. Real Unreal interoperability remains unverified. The reviewed 08D output uses the earlier fingerprint and unsigned staging layout. It cannot satisfy the signed 08BD contract. Windows execution needs a fresh signed server from the native build owner. No release is authorized.

## Reviewed inputs and outputs

| Item | Revision or SHA-256 |
| --- | --- |
| FormaGame/cli base | `1b6f466112fae374f6ff43711a85532a94059094` |
| dist/08BD/08BD.patch | `ed61e15f64e163c3059bd405d50b0634939973f9e43ba16f15b771e82c5029c4` |
| FormaGame/sdk receipt commit | `bb54f37f85ad1ab985b7a8fd54aa7c9be1928ed6` |
| SDK distribution source | `bb8ca98a30bea2b4b241f271c77630236acbd1c6` |
| FormaGame/forma native review | `aa63c3d533bd96d999b87b95739d4464f92ea1ec` |
| Framework 1.0.0 fingerprint | `988ffbcdd1e26da08e65daed478978c9e800847100c18da7ac03aed13e4504ac` |
| SDK 08BD-lock.json | `de8a836dbcfd6b5fdd1fa9f476a2a19c14dfbe269e7cf1df202c16413d460972` |
| SDK forma-sdk-1.0.0.zip | `3123477f295b23cbc846c14fe91eca11658059a3deb13364f24e79fd2a50e2f5` |
| tests/fixtures/history/control-native.jsonl | `5923c17e63563cd2408dc0a7c1d70f31b928b7961ea46be57cd0618bf235ad2d` |
| target/release/forma, macOS arm64 | `a2cef8444135af9c8432ecf018dec38dc59ea6d281883dd98bb50cddee02dd54` |
| target/x86_64-pc-windows-gnu/release/forma.exe | `0cc6d384f248640878ebe041ab225f4ce5c0a62c505d23e54a20265afc735755` |
| dist/08BD/forma-08BD-windows-x64.zip | `7531384491ec40a2c7996ee0db70d7b45c88adf675228a69e19da28784b6aa40` |

The binary full-index patch includes new files and excludes this receipt and ignored build products. Apply with `git apply --check 08BD.patch` then `git apply 08BD.patch` in a clean checkout at the CLI base. The local kit uses the workflow assembly step with local source, patch, target, runner and extraction paths. All 90 listed files were rehashed from the ZIP. The SDK assets carry fixture signatures and the extracted tree registers as local. Production server acquisition is unavailable. No GitHub run was triggered. The configured Windows MSVC artifact is `forma-framework-1.0.0-win64-internal`.

## Implementation and evidence

- **S23–S25 PASS locally** — 21 SDK descriptor inputs, 81 extracted files, archive and receipt pins, server schemas and provider projection checked. Operator files require an exact, digest-pinned inventory. Validate selection, settings, grants and explicit access lists. Check installed graph and retained sources separately. Source-only profiles require installation before launch.
- **S26 PASS locally** — Launch the approved direct `Forma/Binaries/Win64/FormaServer-Win64-Shipping-Cmd.exe` with profile cwd and exactly `-FormaProfile="<absolute profile directory>" -unattended`. No shell, positional level or competing settings. Windows quoting and image creation time checks compiled. Unix peer verified argument separation, environment and spaced Unicode paths.
- **Ownership PASS with peer** — Native owns runtime/lease. The foreground supervisor holds runtime/supervisor.lock across replacement. Controllers take runtime/control.guard and release it before waiting. Authenticate runtime/<profile>.json, approved build, executable, process creation identity, user and peer PID, instance and endpoint. Windows endpoint is `\\.\pipe\forma-<endpoint>`. Confirm clean child exit, lease release and fresh readiness before reporting a supervised restart. Direct or orphaned instances support authenticated inspection and stop. Start under a new supervisor after exit. Never signal a discovered PID.
- **Control PASS with fixtures** — Replayed 22 independent historical request/response pairs across 13 methods with the recorded bytes hash-pinned. Only the current fingerprint goes into live hello. Protocol 1 uses little-endian length framing, one outstanding call, increasing IDs and bounded replies. Lost mutation results trigger fresh state queries without replay. Peer exercised status, health, readiness, stats, players, denied kick, validate-config, logs and follow with Ctrl+C, resources list/refresh/start/stop/restart/ensure/reload, conflicts, restart_required, restart and shutdown. Duplicate start, unexpected exit, stale recovery, direct launch and supervisor loss passed.
- **S27 PASS with synthetic artifacts** — Verify an operator-private directory containing only artifact.json, artifact.sig and server.zip. Require independently approved Ed25519 server key, derived key ID, exact manifest SHA-256, engineering provenance, unique build identity, matching engine, platform, OS, fingerprint, direct executable, ZIP inventory and digests. Check embedded version.json when present. Clean provenance uses null and modified source requires the exact patch digest. Reject SDK keys, unsigned bundles and corrupted installations. Stage before atomic selection.
- **Creator PASS locally** — Offline SDK install, new my-game, doctor, check, dev --once, server new northern-lights, validate, inactive status and two-player offline/frozen installation passed. Bare server install and start without approval and live dev without a registered client correctly refused. SDK resource checks passed 37 packages, 111 archives and editor link. No matching live game was exercised.

## Reproduction

macOS 26.6 arm64, rustc 1.100.1. With a private copy of the pinned SDK at dist/08BD/sdk and Python 3.14, run from the CLI root.

```sh
export FORMA_DATA_DIR="$PWD/dist/08BD/data"
export FORMA_SDK_FIXTURES="$PWD/dist/08BD/sdk/dist/framework/1.0.0"
export FORMA_SDK_EXTRACTED="$PWD/dist/08BD/sdk/dist/unpacked"
(
  cd dist/08BD/sdk
  python3.14 scripts/package.py --check
  python3.14 scripts/package.py --verify dist/framework/1.0.0 --fixture --public-key "$(cat distribution/fixtures/public.key)" --extract dist/unpacked
  python3.14 scripts/server.py lock dist/framework/1.0.0 > dist/08BD-lock.json
  python3.14 scripts/server.py fixtures fixtures/server
)
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo test --locked --test server_peer
cargo build --release --locked --bin forma
python3.14 dist/08BD/sdk/scripts/check_resources.py --cli "$PWD/target/release/forma" --luac "$(command -v luac)"
```

139 Rust tests passed, zero failures, plus the separate Unix peer harness which passed again after expanding command coverage. Windows pipe harness is platform gated. Windows GNU Clippy with the same flags and release build passed using LLVM-MinGW with `--target x86_64-pc-windows-gnu`. Linux, Windows MSVC, PowerShell and Unreal execution remain unverified.

## Windows handoff for Claude

1. Obtain the local ZIP above or the corresponding CI kit after an authorized run. Verify the local ZIP with `Get-FileHash .\forma-08BD-windows-x64.zip -Algorithm SHA256`. Compare against this receipt for this ZIP only. Extract into a new short path. Verify README.txt checksums before running the script.
2. Use standard-user PowerShell on Windows 11 x64 from the extracted directory. Run `.\Test-Server.ps1 -ProfileOnly`. Expect two private profiles in a fresh Unicode workspace.
3. Obtain a matching rebuilt server, independent key and manifest approval. Follow **Windows engineering test** in the bundled server.md to create the private bundle and set $bundle, $key and $sha. Run the following with no connected players.

```powershell
.\Test-Server.ps1 -Artifact $bundle -PublicKey $key -ManifestSha256 $sha -Port 17777
```

4. Return the build ID, approval digest, kit provenance, OS and reviewed evidence.jsonl. Verify a new instance after restart and inactive status after shutdown. The kick probe expects not_found for a random pair. A real connected-player kick and multiplayer admission require a matching client and separate consent. Inspect any failure locally. Use the cleanup commands in server.md before deleting only the disposable workspace. Never disable validation to run 08D.

**Blocked upstream** — Native owner must regenerate SDK consumers and profile readers, package and sign the new direct server and provide independent trust values. Windows owner must run the suite and confirm named pipe ACLs, argument parsing, lease, resource semantics and clean restart on that build.

**Forma Manager handoff** — Reuse the CLI Rust Manager, Profile validation and typed Operation API. Preserve single-supervisor ownership, local operator identity, private trust inputs and generation checks. Surface ambiguous outcomes, require reconciliation and never auto-replay mutations. No Manager work started.

## Unelevated Windows follow-up

[Run 53033005009](https://github.com/FormaGame/cli/actions/runs/53033005009/job/164213792456) at e8c2caf passed Linux and macOS. Windows passed Rust tests, the release build and the inherited pipe harness, then failed in Test-Server.ps1 when the standard user's Windows PowerShell child could not resolve Get-FileHash. The parent uses pwsh. The child uses a different profile and module search environment with -NoProfile. The original log establishes command lookup failure and does not identify a specific missing path. The pipe harness launches native binaries. No other child scripts depended on this command.

The integration script now streams SHA-256 with .NET, disposes both resources on error and preserves uppercase evidence and lowercase native configuration digests. Kit manifest comparison remains case-insensitive. The workflow runs tests/server_profile.ps1 under both Windows PowerShell 5.1 and PowerShell 7 with the temporary credentials and reports native module path membership and Utility module availability. The wrapper rejects administrative execution on Windows, runs the full profile test and checks known vectors, Unicode, spaces, literal brackets, missing-file failure and exclusive reopen.

Local PowerShell 7.7.1 on macOS arm64 passed the SDK install, both profiles and hash regressions. The Unix process snapshot regression and peer harness passed locally and the Linux shutdown failure cleared in the linked run. Use the successful Windows workflow artifact for updated scripts. The local GNU ZIP above records the original implementation only.

### Verified Windows MSVC handoff

**PASS for the unelevated Windows integration suite** at `f559ac77fdb17392e07fe3271fc6939bc98fd9cb`. [Windows job 164222557746](https://github.com/FormaGame/cli/actions/runs/53035665442/job/164222557746) completed the inherited pipe harness, both profile and hashing runs, kit smoke checks and upload. Windows PowerShell 5.1.26100.34029 reported two available Utility modules and PowerShell 7.6.11 reported one. Both included their native module directory. No module search path changes or additional permissions were needed. Linux passed on the same revision.

[Download the verified MSVC kit](https://github.com/FormaGame/cli/actions/runs/53035665442/artifacts/18359011861) and follow the Windows handoff above using the following hashes for this artifact. It supersedes the earlier local GNU kit for testing.

| File | SHA-256 |
| --- | --- |
| GitHub artifact ZIP 18359011861 | `7e5e66994909bc7a57d5eb227c167c3fe5e22dda3e914e7f95a6a31e306fb1b5` |
| forma.exe | `83e1cabec281a834106fba1cdd9ef84463c6cbe29da073dc4e411f70f2a5bbb6` |

The downloaded ZIP matched GitHub's digest. Independently verified all 90 listed files, the x64 PE header, commit and run provenance, unchanged 08BD fingerprint and all 81 extracted SDK files against the local verified extraction. The repeat local run passed 140 Rust tests, the Unix peer harness, formatting, macOS and Windows GNU Clippy and both release builds. A separate local manifest test accepted the matching binary and rejected altered bytes before execution. Live Unreal testing still requires the signed server bundle and independent approval pins.
