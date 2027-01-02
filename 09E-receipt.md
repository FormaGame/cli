# Phase 09E · Forma CLI and Rust library · Framework 1.0.0

**PARTIAL.** Local creator, contract and controlled-peer checks passed on Apple Silicon. A matching, independently attested Windows Shipping game is still required to demonstrate the first playable session. No release authorization, commit, push, tag, deployment or sibling changes.

## Baseline and provenance

| Input | Revision or SHA-256 |
| --- | --- |
| CLI main, 09B | `8075caae4b563fe430faa8125e1c69f4ba30e1fa` |
| SDK main, 09D | `428e49afaa91c4aca8e7aeafe2b2f513f767ea7c` |
| Forma 09C integration report | `0e25df4cab87d5205506eb9292004e5dfbb5f747` |
| Packs Voting source used by 09D | `67742393b0667109573ee61a1b79bfce3b2cad2a` |
| Contract fingerprint | `9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5` |
| SDK ZIP, 6,950,048 bytes | `982e3f8252a3f80051a78258d583f4d6f3e35e041b85e1fd6b33f113685c3842` |
| Server SDK lock output | `f93ef47ded18ef763561d388d2697786b67ff11de9c7893901afe2e134b18a53` |
| Local binary patch, excluding this receipt | `a3a6f10c07bb5f783d4238bdee43627023f7707c008396689b51d363d8769dc4` |
| macOS arm64 release executable | `86c39258aed41c47f10a587680772dabadfd247e75bd482f1c03f288a0fa6250` |
| Windows x64 GNU release executable | `163490ebf17c51d69a338562c8952682b7ec32dc0beacb7851e15739be5e7a6e` |
| Windows engineering ZIP | `8f6515fb11c1db26699feef1208108177862e1e5ca942ba04ec15f799e981484` |

Local artifacts are in ignored `dist/09E/`. Apply `09E.patch` to the CLI baseline in a fresh checkout. The patch includes new schemas, source and tests. `Forma-09E-Windows-x64.zip` contains the cross-build, 118 SDK files, four pinned distribution assets, checksums, provenance, server script and integration instructions. All 128 file hashes were rechecked inside the ZIP. Hosted CI builds MSVC separately.

## Implementation

- Reviewed 09B, 09C, SDK 09D receipt, consumer handoff and machine-readable migration inputs. The 09C Windows results used an older contract and cannot establish 09E readiness.
- Replaced the archive inventory, public descriptor map, normalized source verification, schema pins, fixture expectations, workflow and engineering script together. Preserved Framework 1.0.0, IPC 2/1, optional diagnostics.v2.1 and control 1. No old fingerprint fallback.
- Serialized SDK activation under the existing guard. Staged, synced and reverified engineering files before rename. Verified the distribution by independent pins on all four files or the reviewed extracted tree. Production still needs its own signing authority. Cache reuse survives kit removal. Offline repair preserves a damaged engineering tree. An interrupted temporary directory cannot become an active SDK. Free space is checked before staging. Explicit checkouts remain user-managed.
- Added minimal, WebUI, multiplayer and Greybox starters, Lua/package aliases and experience-root builds. The starter stages the SDK hello resource, installs dependencies, verifies the frozen lock and links declarations. Greybox includes the reviewed recipe alongside hello. It does not install a map. Multiplayer includes the Echo package and requires a separate server for two players.
- Added fixed-location installer discovery under the platform data directory, with operator registration taking priority. Only an independently provisioned engineering inventory, receipt and matching local executable are supported there. No filesystem search. The exact CLI-side layout is documented in docs/runtime-integration.md and needs installer adoption. Existing registration, selection and explicit override remain available.
- Dev checks project ambiguity, guard, SDK, dependencies, Lua and lock before launch. It reports the selected project, verified client, connection and inspected resource generations. Existing private endpoint, exact lock digest, pending consent, denial, generation checks, rollback and stop paths remain in place. Doctor reports platform, SDK, contract, storage, editor, Lua, project, installation and client problems. A warning about a missing client prevents live acceptance even if offline checks return ok.
- Added strict deployment document and signature validation, exact owner and role checks, lock projection, staging, settings, read-only profile digest, inventory and local preflight helpers. A trusted backend supplies acquisition, verification, snapshots, drain, activation, native health and rollback to the journaled provisioning API. Failed rollback or interrupted journaling blocks new plans pending reconciliation. No hosted backend was added.
- Added admission.1 negotiation, instance binding and response validation for all 16 SDK exchanges. Kept ordinary control, FIFO coordination, native lease and supervisor ownership. Provider and moderation helpers validate supplied records. Authentication, authorization, moderation writes and native runtime readiness remain external responsibilities.

## Local verification

Rust 1.100.1, macOS arm64. Use the exact clean SDK checkout with the fixture generation commands in docs/development.md. The test environment supplies both SDK variables and permits loopback mock services.

```sh
export FORMA_SDK_FIXTURES="$SDK/dist/framework/1.0.0"
export FORMA_SDK_EXTRACTED="$SDK/dist/extracted"
cargo fmt --check
cargo check --locked --all-targets --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features --no-fail-fast
cargo build --release --locked --bin forma
FORMA_SERVER_STRESS=1 cargo test --locked --release --test server_peer
git diff --check
```

- PASS for formatting, check, Clippy and macOS release build. The final full run exited 0 with 147 tests passed and zero failed, excluding a nested child invocation. The separate controlled server executable also passed. The full suite uses synthetic peers for denial, pending, malformed handshake, disconnect, readiness, revocation, save and rollback. Onboarding covers concurrent cold starts, offline reuse, tampered signature, interrupted staging, corrupted installed files, repair, Unicode, template collisions, incompatible pins, dependency damage, repeated missing-client launches and editor preservation. Registration tests use a copied test executable.
- PASS for provider map comparison, exact SDK schemas, 16 admission responses with fresh-connection correlation IDs, rejected recipes, staged Echo, full/client/server proofs, inventory commit, restored rollback and quarantine using a controlled backend.
- PASS for 50 restarts and 100 concurrent commands under log following in the controlled harness. PowerShell 7 profile and default-path checks passed locally. The dedicated server was simulated or absent.
- PASS for SDK package check, fixture signature verification, server fixtures and resource suite using Python 3.14 and Lua 5.4.8. All 37 packages and 111 archives passed offline, frozen and editor checks. Lua here is an SDK test tool only.
- PASS for manual source checkout install in an isolated data directory, and a separate cold kit in a path with spaces and ë. Plain `forma dev` refused the missing client. Offline preparation, doctor/check JSON, frozen install, build, local add and remove passed.
- The sibling Packs working tree had a changed Voting script. Frozen install correctly refused its checksum. Exporting the exact revision above reproduced the SDK's Voting lock `aa8456092eaa3686ffe63cc9490c651eddb0f1405b905d7565ea7d30635e4a47` and full package `a5e96560e596d15fadbbd5e93e826aebf49b53285ea22cce947ae442882e5297`. Both offline and frozen installation, editor linking, check and full/split builds passed. The checkout was left untouched.

```sh
cli="$PWD/target/release/forma"
(umask 077 && cd "$SDK" &&
 python3 scripts/server.py fixtures "$FORMA_SDK_EXTRACTED/fixtures/server" &&
 python3 scripts/check_resources.py --cli "$cli" --luac "$LUAC")
# In an empty scratch directory with the reviewed SDK selected
mkdir -p packages/demo.voting
git -C "$PACKS" archive 67742393b0667109573ee61a1b79bfce3b2cad2a:fixtures/voting/experience/packages/voting | tar -xf - -C packages/demo.voting
printf 'schema = 1\n[dependencies]\n"demo.voting" = "=1.0.0"\n[sources]\n"demo.voting" = "packages/demo.voting"\n' >experience.toml
cp "$FORMA_SDK_EXTRACTED/fixtures/server/deployment/voting.lock" forma.lock
"$cli" install --frozen && "$cli" install --offline
cmp forma.lock "$FORMA_SDK_EXTRACTED/fixtures/server/deployment/voting.lock"
"$cli" sdk link && "$cli" check && "$cli" build && "$cli" build --split
```

PASS for Windows GNU Clippy, test compilation and release cross-build with llvm-mingw on PATH.

```sh
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-clang
export AR_x86_64_pc_windows_gnu=llvm-ar
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-clang
cargo clippy --locked --target x86_64-pc-windows-gnu --all-targets --all-features -- -D warnings
cargo test --locked --target x86_64-pc-windows-gnu --no-run --lib --test windows_pipe
cargo build --locked --target x86_64-pc-windows-gnu --release --bin forma
```

## Windows acceptance still required

Use a standard user on Windows x64. Obtain the matching 09D standalone Shipping build and the receipt digest from the independent build owner. Enable Developer Mode in the game and leave any remote session. Close the game before launching. In a fresh PowerShell window, from the ZIP directory, run

```powershell
$ErrorActionPreference = 'Stop'
$zip = Resolve-Path '.\Forma-09E-Windows-x64.zip'
if ((Get-FileHash $zip -Algorithm SHA256).Hash -ne '8f6515fb11c1db26699feef1208108177862e1e5ca942ba04ec15f799e981484') { throw 'Unexpected kit' }
$work = Join-Path $env:TEMP ("Forma ë " + [guid]::NewGuid())
$kit = Join-Path $work 'CLI Kit'
Expand-Archive -LiteralPath $zip -DestinationPath $kit
Set-Location $kit
Get-Content checksums.sha256 | ForEach-Object {
    $expected, $rel = $_ -split '  ', 2
    if ((Get-FileHash -LiteralPath $rel -Algorithm SHA256).Hash -ne $expected) { throw $rel }
}
$env:PATH = "$kit;$env:PATH"
$env:FORMA_DATA_DIR = Join-Path $work 'Isolated Data'
Remove-Item Env:FORMA_CLIENT,Env:FORMA_LUAC -ErrorAction SilentlyContinue
Set-Location $work
$game = Read-Host 'Packaged Windows directory or Forma.exe'
$receipt = Read-Host 'Independent 09D receipt path'
$pin = Read-Host 'Reviewed receipt SHA-256 from build owner'
forma client register "$game" --receipt "$receipt" --receipt-sha256 $pin --default
if ($LASTEXITCODE) { throw 'Registration failed' }
forma client info
forma new my-game
cd my-game
forma dev
```

The isolated profile intentionally exercises one-time registration. Also test normal installer discovery without the isolated profile or manual registration once the installer supplies the documented metadata.

1. Approve the exact project. Require connection, the requested project and active demo.hello generation. Run `/hello` and confirm Greeted and Welcome to Forma! A standalone menu, PID or open window alone fails acceptance.
2. Change the greeting in packages/hello/client/main.lua and save. Confirm a new generation and changed output. Save a syntax error, confirm a sanitized file/line diagnostic and continued last-good behavior. Restore valid Lua and confirm recovery.
3. Stop with Ctrl+C, close the game if still running, run `forma doctor --json`, `forma install --frozen`, `forma check`, `forma build` and launch again. Deny a fresh project once. Confirm no false readiness, no stuck guard and successful retry after authorization. Repeat after unexpected client exit.
4. Record the build ID, fingerprint, command results and sanitized evidence. Run the unelevated Windows pipe suite per docs/runtime-integration.md. Repeat WebUI and two-player checks with supported builds. Validate native admission and recovery against a signed matching server before coordinating Manager adoption.

Windows runtime, hosted Linux/Windows/macOS CI, the real installer, production signatures, provider services and live Unreal remain unverified. No earlier native acceptance is carried forward.
