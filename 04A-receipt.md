# 04A · Cross-repository readiness, Windows CI fix, and trusted client registration: receipt

**Result: PARTIAL (engineering readiness — no release or tag authorized).**
All macOS local CLI tests, strict Clippy/rustfmt checks, isolated `FormaGame/packs` `fixtures/shop` verification, and simulated IPC 2 protocol conformance checks passed. Windows, Linux, and macOS GitHub Actions workflows (including unelevated Windows named-pipe IPC testing and Windows engineering kit assembly) run on push to `main`. **Native Unreal Engine integration with the real packaged Windows game has NOT been exercised here and must NOT be treated as passed until run on Windows against a packaged Forma client.**

## 1. Reviewed Revisions

| Repository | Revision | Role |
| --- | --- | --- |
| `FormaGame/cli` (starting) | `213235ec97ab8a208512a12df6b48bc58f65d36c` | Base CLI with Framework 1.0.0 onboarding and developer sessions |
| `FormaGame/sdk` (distribution 01) | `0b2f3c309419ea5ead47d8eec51a27ebf7aeb620` | Pinned SDK 1.0.0 assets (`ad046f15d70cdcfa1028c1be59e0c8ca17897354c8ab6a79292c47a3414921cc`) |
| `FormaGame/sdk` (tooling 02) | `0d417946ecdbbd6a1fd65f725c04b622d3b94a72` | Conformance tooling and `diagnostics.v2.1` schema (`6fcc07d8f2fe2e3d369da3150b95b19f043105e7f1f1f47f4fefcafe45d7e50d`) |
| `FormaGame/forma` (client 03) | `08757854380862f5a2c98fd50dee0f594668a987` | Native Unreal 5.8.4 runtime with base IPC 2 (`FormaDevSession.cpp`, `FormaDevPipe.cpp`, `03-receipt.md`) |
| `FormaGame/packs` (fixtures) | `ec2eafebc1f42d1f86bf23539644ce0c792ba4b5` | Example packs and Framework 1.0.0 two-resource `fixtures/shop` experience |

## 2. Changes Implemented

### Task 1 — Windows CI Line-Ending Reproducibility
- Added `*.json text eol=lf` to `.gitattributes` so all embedded JSON schemas (`src/developer/session/*.json`) and IPC transcript fixtures (`tests/fixtures/ipc/*.json`) check out with canonical LF on Windows even when `core.autocrlf=true`.
- Verified all 6 tracked JSON schemas/fixtures already carry `i/lf` in the Git index with zero unrelated file churn.
- Kept the exact `diagnostics.schema.json` digest assertion (`6fcc07d8f2fe2e3d369da3150b95b19f043105e7f1f1f47f4fefcafe45d7e50d`) intact and added regression checks in `src/developer/session/tests.rs` asserting exact LF-pinned SHA-256 digests and absence of `\r` bytes across all 3 embedded schemas (`message.schema.json`, `consent.schema.json`, `diagnostics.schema.json`) and all 3 IPC fixtures (`exchange.json`, `consent.json`, `diagnostics.exchange.json`), plus a check that `.gitattributes` enforces `*.json text eol=lf`.

### Task 2 — Trusted Local Client Registration
- Added `forma client` subcommands in `src/developer/client.rs` and `src/developer/mod.rs`:
  - `forma client register <path> [--receipt <file> --receipt-sha256 <sha256>] [--id <id>] [--default] [--json]`
  - `forma client list [--json]`
  - `forma client info [id] [--json]`
  - `forma client use <id> [--json]`
  - `forma client remove <id> [--json]`
- Supports packaged installation directories, bootstrap executables (`Forma.exe` / `Forma.sh` / `Forma.app`), and inner binaries (`Forma/Binaries/Win64/Forma-Win64-Shipping.exe`, `Forma/Binaries/Win64/Forma.exe`, and Mac/Linux equivalents).
- Enforces approved Unreal packaged layout, native executable header validation (`MZ` on Windows, Mach-O on macOS, ELF on Linux), platform match, `standalone` role, `1.0.0` contract, exact SDK fingerprint, and rejection of any executable or receipt located inside a Forma experience or package directory.
- Validates provenance strictly via:
  1. Pinned reviewed native builds from `FormaGame/forma` `08757854380862f5a2c98fd50dee0f594668a987` (`03-receipt.md` / `Docs/RuntimeInventory.json`): Shipping `047c844fcb884cd1f35851c2a892de9ef42c8b7cd1859d23111c9a822006cfad` and Development `9f3e5de84bfc8f2ae089063f31ba0b5917a789d09f0d24e3c44ffa158f57450f` (base IPC 2, diagnostics disabled).
  2. Independently verified engineering receipts (`--receipt` + `--receipt-sha256`), accepting both schema-1 engineering client receipts and reviewed `FormaGame/forma/Docs/RuntimeInventory.json` (filtering out non-standalone entries such as `UnrealEditor-Forma.dll`).
- Never enables `diagnostics.v2.1` unless explicitly attested in a verified receipt alongside IPC 2 and the exact schema digest.
- Persists `framework-1/clients.json` (`schema: 1`) atomically under a `framework-1/clients.guard` file lock while staying backward-compatible with future automatic installer entries.
- Supports multiple installations, default selection, stale/moved registration detection, changed binary checksum detection, and `forma doctor` actionable remediation (`client` + `client_inventory` rows).

### Task 3 — Cross-Repository Compatibility
- Audited `FormaGame/forma` (`0875785`) `FormaDevSession.cpp`, `FormaDevPipe.cpp`, `FormaResourceSubsystem.cpp`, `Docs/DeveloperSession.md`, `Docs/IntegrationHandoffs.md`, and `03-receipt.md` against `src/developer/session/mod.rs` and `src/developer/session/windows.rs`.
- Aligned IPC 2 timeouts with real Unreal startup and native deadlines (matching `Tools/devsession.py`):
  - Initial `session.hello` response wait: `90s` (Unreal may take up to a minute to initialize before reading stdin; `alive()` still detects child exit every 30ms).
  - `session.pending` wait: `deadlineMs / 1000 + 10s` (`130s`) so the native `120s` `session.timeout` frame arrives cleanly before CLI timeout.
  - `resource.reload` wait: `35s` so the native `30s` reload timeout arrives cleanly as `resource.failed(timeout)`.
- Expanded `diagnostic()` code allowlist to all 16 schema-defined codes from `consent.schema.json` with privacy-preserving, actionable guidance for `session.denied` (`consent`, `disabled`, `operator`), `session.timeout`, `session.failure`, and `session.revoked` (`disabled`, `folder`, `policy`, `grants`), without echoing untrusted peer free-text.
- Added IPC 2 unit tests covering immediate `session.ready`, `session.pending` -> `ready`/`denied`/`timeout`, `session.failure`, `demo.catalog` + `demo.shop` reverse-dependency reload, failed reload with rollback generation bump + retry, generation regression rejection, revocation during idle, base IPC 2 rejection of unnegotiated `diagnostics.v2.1` frames, and negotiated `diagnostics.v2.1` flow.
- Verified an isolated copy of `FormaGame/packs` `fixtures/shop` end-to-end (starter creation, dependency resolution, `install --offline`, `install --frozen`, `check --json`, `doctor --json`, lock tamper detection + `repair`, `dev --watch-only` live refresh + syntax-error rejection), plus `packs/scripts/shop_scenarios.py verify-all` and `packs/scripts/check.py`.

### Task 4 — Windows Engineering Kit & Distribution
- Updated `.github/workflows/check.yml` so the Windows job assembles, self-verifies, smoke-tests, and uploads `forma-framework-1.0.0-win64-internal` containing:
  - `forma.exe`
  - `sdk/1.0.0/` (43 verified SDK 1.0.0 files)
  - `sdk-assets/1.0.0/` (4 pinned SDK distribution data files)
  - `README.txt` (Windows verification, installation, client registration, and usage instructions)
  - `provenance.json` (CLI, SDK, reviewed client, diagnostics profile, and CI provenance)
  - `checksums.sha256` (sorted SHA-256 digests for all kit files, self-verified in CI)
- Updated `tests/windows_pipe.rs` to exercise `forma client register` with a verified engineering receipt and bootstrap `Forma.exe` path before launching the inner binary twice over the private inherited pipe as an unelevated Windows user.
- Updated `README.md`, `docs/runtime-integration.md`, and `docs/development.md`.

## 3. Exact Verification Commands & Observed Results (macOS arm64)

Host: macOS arm64 (`aarch64-apple-darwin`), Rust 1.100.x.

| Command | Result |
| --- | --- |
| `python3 scripts/package.py --check && python3 scripts/package.py --verify dist/internal/1.0.0 --fixture --public-key "$(cat distribution/fixtures/public.key)" --extract dist/extracted` (in SDK `0b2f3c3`) | **PASS** — all 4 pinned asset digests verified |
| `ruby -ryaml -e 'YAML.safe_load(File.read(".github/workflows/check.yml"))'` | **PASS** — `YAML OK` |
| `cargo fmt --check` | **PASS** — exit 0 |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | **PASS** — 0 warnings |
| `git diff --check` | **PASS** — exit 0 |
| `FORMA_SDK_FIXTURES=... FORMA_SDK_EXTRACTED=... cargo test --locked --all-targets --all-features` | **PASS** — 128 passed, 0 failed (41 lib + 10 api + 15 developer + 11 governance + 9 local + 17 management + 1 onboarding + 3 publish + 21 registry) |
| `cargo build --release --locked --bin forma` | **PASS** — exit 0 |
| Isolated `FormaGame/packs` `fixtures/shop` Python harness (`new`, `install --offline`, `tree`, `install --frozen`, `sdk link`, `check --json`, `doctor --json`, tamper + `repair`, `dev --watch-only` live refresh + syntax rejection) | **PASS** — all stages passed |
| `python3 /tmp/forma04a/packs/scripts/shop_scenarios.py verify-all --cli target/release/forma --sdk /tmp/forma04a/sdk-01` | **PASS** — `"ok": true`, 9 archives + 6 scenario locks + contract audit verified |
| `python3 /tmp/forma04a/packs/scripts/check.py --cli target/release/forma` | **PASS** — 4 reproducible archives + moved frozen playground install |
| `(cd /tmp/forma04a/sdk && python3 scripts/feedback.py --check)` | **PASS** — `diagnostics.v2.1 verified` |
| Simulated Windows fresh clone with `git clone -c core.autocrlf=true` | **PASS** (verified pre-push; see CI matrix for native `windows-2025` run) |
| GitHub Actions `CLI checks` (`macos-15`, `ubuntu-24.04`, `windows-2025`) | Pending push verification (see CI run status) |

## 4. Unresolved Issues & Scope Boundaries

1. **Real Windows Unreal game execution (BLOCKED — awaits Windows host with packaged game):** `Forma-Win64-Shipping.exe` (`047c844f...`) and `Forma.exe` (`9f3e5de8...`) from `FormaGame/forma` `0875785` have NOT been executed against `forma dev` in this macOS session. Native consent UI, `/hello`, `/quote cap`, reverse-dependency reload, revocation, and Shipping teardown remain pending real Windows verification.
2. **Production installer & production SDK signing:** `clients.json` is populated via `forma client register` for local engineering; the production installer and production Ed25519-signed SDK release remain out of scope for 04A.
3. **Optional `diagnostics.v2.1` extension:** Implemented and tested on the CLI side behind explicit bilateral receipt attestation, and disabled by default because `FormaGame/forma` `0875785` provides base IPC 2 only.
4. **macOS native client & multiplayer server:** Not built yet in `FormaGame/forma` (`03-receipt.md`).

## 5. Windows Manual Test Instructions (for Native Verification)

Run on Windows 11 x64 in a **standard (non-elevated) PowerShell terminal**:

1. Download the `forma-framework-1.0.0-win64-internal` artifact from the passing GitHub Actions `CLI checks` run and extract it to `C:\FormaKit` (outside any game project).
2. Verify all kit checksums:
   ```powershell
   cd C:\FormaKit
   Get-Content checksums.sha256 | ForEach-Object {
       $expected, $rel = $_ -split '  ', 2
       $actual = (Get-FileHash -Algorithm SHA256 $rel).Hash.ToLowerInvariant()
       if ($actual -ne $expected) { throw "Checksum mismatch: $rel" }
   }
   Write-Host "All kit checksums verified."
   ```
3. Add the kit to `PATH` and isolate test profile storage:
   ```powershell
   $env:PATH = "C:\FormaKit;$env:PATH"
   $env:FORMA_DATA_DIR = "C:\FormaTestProfile04A"
   ```
4. Register the packaged Shipping (or Development) client from `FormaGame/forma` `0875785`:
   ```powershell
   # Reviewed 03-receipt build (SHA-256 matched automatically):
   forma client register "C:\Path\To\PackagedTest\Forma-1.0.0\Shipping\Windows"

   # Or any locally rebuilt packaged build with its verified RuntimeInventory.json / schema-1 receipt:
   # $rsha = (Get-FileHash -Algorithm SHA256 "C:\Path\To\RuntimeInventory.json").Hash.ToLowerInvariant()
   # forma client register "C:\Path\To\Packaged\Windows" --receipt "C:\Path\To\RuntimeInventory.json" --receipt-sha256 $rsha

   forma client list
   forma client info --json
   ```
   Confirm `status` is `ok`, `ipc` is `2`, `diagnostics` is `base`, and `executable` points to `Forma\Binaries\Win64\Forma-Win64-Shipping.exe` (or `Forma.exe`).
5. Smoke-test starter onboarding and live reload:
   ```powershell
   mkdir "C:\FormaWorlds\Test ë"
   cd "C:\FormaWorlds\Test ë"
   forma new my-game --offline
   cd my-game
   forma doctor --json
   forma check --json
   forma dev
   ```
   In Forma: enable Developer Mode if prompted, approve `demo.hello`, enter Greybox, run `/hello` (expect `Greeted` and `Welcome to Forma!`). Edit `packages\hello\client\main.lua`, save, confirm `Reloaded demo.hello at generation 2`, and press `Ctrl+C` (confirm `forma dev` stops cleanly while Forma stays running).
6. Smoke-test the `FormaGame/packs` `fixtures/shop` two-resource experience in an isolated copy:
   ```powershell
   Copy-Item -Recurse "C:\Path\To\packs\fixtures\shop" "C:\FormaWorlds\Test ë\shop"
   cd "C:\FormaWorlds\Test ë\shop"
   forma install --offline
   forma install --frozen
   forma sdk link
   forma doctor --json
   forma dev
   ```
   Approve all three packages (`demo.catalog`, `demo.hello`, `demo.shop`). Exercise `/hello`, `/quote cap` (with and without external operator `permissions.json` grant for `demo.shop.view`), edit `packages\catalog\client\main.lua` (`cap = 10` -> `cap = 12`) to verify reverse-dependency reload of `demo.catalog` + `demo.shop`, introduce a Lua syntax error to verify disk/lock rollback, and test consent denial, 120s timeout, and Developer Mode revocation.
