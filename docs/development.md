# Developing with Forma Framework 1.0.0

Follow [Start a game](../README.md#start-a-game) with a fresh copy of the engineering kit. Use a new absolute `FORMA_DATA_DIR` to isolate a test profile. Keep the original kit for offline repair.

## SDK resolution

The starter and live development commands use the project pin and the installed SDK first. A portable kit supplies `sdk/1.0.0` or the four distribution files in `sdk-assets/1.0.0` beside the CLI. Both are checked when present during initial provisioning. The CLI verifies the 118-file SDK from FormaGame/sdk commit `428e49afaa91c4aca8e7aeafe2b2f513f767ea7c`, stages a private copy under `framework-1/engineering` and activates it atomically. Subsequent offline use survives removal of the original kit. Engineering installs report local provenance. Public fixture signatures cannot authorize production downloads.

If the kit is absent, automatic installation can use a previously verified distribution cache or a matching signed GitHub release. Use `--offline` to prohibit downloads. No public 09D distribution is assumed. Registry lookups and remote packages need their configured services unless already cached.

| Command | Purpose |
| --- | --- |
| `forma sdk install` | Select Framework 1.0.0 manually |
| `forma sdk install --path /absolute/sdk` | Register a reviewed checkout or verified extraction without copying it |
| `forma sdk list --available` | Discover matching GitHub releases |
| `forma sdk info --json` | Verify the current selection and show provenance |
| `forma sdk link` | Refresh managed LuaLS and TypeScript files |
| `forma sdk repair --offline` | Repair a managed SDK from verified cache or refresh local editor files |
| `forma sdk remove 1.0.0` | Remove a managed installation or forget a local path |

The production installer requires the pinned release commit, Ed25519 signature over the original manifest, compatible CLI and runtime ranges, checksum file, archive digest, canonical ZIP layout and normalized contract fingerprint. No production release is assumed available. SDK operations serialize within the profile. The activation journal is recovered on next open. Back up edited declarations before repair.

## Existing projects

Keep a backup of your original project, installation and lock. Create a new starter in a separate directory. Port scripts using the SDK migration guide, review capability declarations and update resource runtime requirements to `^1.0.0` only after porting. Replace an old `.forma-sdk-version` in the copy with `1.0.0` or remove the pin there. Rebind local packages with `forma add`, run `forma install --offline`, then `forma sdk link`, `forma check` and `forma install --frozen`. Review the resulting lock before launch.

For a standalone resource run `forma new inventory --namespace example`. Other templates include `command`, `lifecycle`, `bundle` and `experience`. Install a LuaLS extension to use the linked declarations. Syntax checks use Lua 5.4 without running project code.

## Local checks

`forma doctor --json` reports storage, SDK, fingerprint, editor, client registration health, and project checks. A client warning blocks native acceptance even when offline checks succeed and prints exact `forma client register` / `forma client remove` / `forma client use` remediation. `forma dev --once` refreshes files without launching. Adding `--client` to that command exercises one launch and stop. `forma run --dry-run` shows an ordinary launch without an IPC endpoint.

See [Standalone game integration](runtime-integration.md) for `forma client register`, `list`, `info`, `use`, and `remove`.

## Reproduce the SDK tests

Use a clean checkout at the exact SDK revision above, with Node and Python available. Run the following from the CLI checkout with SDK set to the absolute producer path. The verification destination must be new.

```sh
(cd "$SDK" && python3 scripts/package.py --check &&
 python3 scripts/package.py --verify dist/framework/1.0.0 --fixture \
   --public-key "$(cat distribution/fixtures/public.key)" --extract dist/extracted)
export FORMA_SDK_FIXTURES="$SDK/dist/framework/1.0.0"
export FORMA_SDK_EXTRACTED="$SDK/dist/extracted"
cargo fmt --check
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features
cargo build --locked --release --bin forma
```

The test suite uses local mock services. Without the two fixture variables the archive and onboarding tests skip their external inputs. CI compares all four SDK asset digests before running tests.

## First run and recovery

`forma sdk info` and `forma sdk list` work on a fresh profile. An available portable SDK is still unselected until installation or creation. Use `forma sdk info --json` to distinguish missing, available, installed and selected states. A damaged or incompatible installation reports an error. For a damaged engineering copy, restore the verified kit beside the CLI and run `forma sdk repair --offline`. The damaged tree is preserved under `engineering/damaged-*`. Explicit source checkouts remain operator-managed.

| What changed | What to do |
| --- | --- |
| Lua or compatible package metadata | Save and wait for acknowledgement. The game reloads the root and affected dependants. |
| Dependency added, removed or changed, version or source changed | Restore the declaration to keep watching, or stop dev, review requirements, run `forma install`, then `forma dev`. |
| New capability requested | Review the declaration and follow the same reinstall flow. Approve in Forma if permitted. |
| Startup or reload failure | Fix the script and save again. Use `/dev resources errors demo.catalog` with the affected ID. Base IPC may omit script details. |
| Rollback unverified or external lock change | Stop editing, run `forma doctor` and inspect `forma repair --dry-run` before restarting. |

### Recovery retention

Stop the watcher and run `forma clean --dry-run` from the experience to inspect recovery directories. Run `forma clean` to remove the last verified rejected candidate. Both operations require the dev and install locks. A pending installation requires recovery through `forma install` first.

For each project the CLI normally retains one rejected candidate under `.forma/recovered-*`. It verifies the rolled-back tree against the staged bytes and records the name and digest outside the project under `framework-1/recovery`. A later verified failure replaces the previous unmodified candidate. Interrupted journals, modified copies, links, unrelated directories and legacy recoveries lacking a receipt are preserved for manual review. Do not delete an active installation journal.
