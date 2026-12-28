# Developing with Forma

Start with [Start a game](../README.md#start-a-game). This guide covers alternate setups and recovery. End users only need the CLI binary, network access for the initial SDK download and a compatible Development client to play. SDK installation and editor use work without the game.

## SDK commands

| Command | Behaviour |
| --- | --- |
| `forma sdk install` | Discover the highest compatible stable SDK, verify it and select it. |
| `forma sdk install --version 0.1.2` | Require that release exactly. |
| `forma sdk install --runtime 0.1.0` | Check a specific runtime target. |
| `forma sdk install --channel candidate` | Opt into the newest supported release candidate. Add `--version 0.2.0-rc.1` for an exact RC. |
| `forma sdk install --offline` | Use only the previously authenticated cache. Exact versions and channel filters still apply. |
| `forma sdk list` | Show installed versions. A star marks the default. |
| `forma sdk list --available` | List published releases for the stable channel. Add `--channel candidate` for previews. Discovery alone does not authenticate artifacts. |
| `forma sdk info` | Verify and describe the active SDK. |
| `forma sdk use 0.1.2` | Change the user default. |
| `forma sdk update` | Select the newest compatible stable release. Older installations remain available. |
| `forma sdk remove 0.1.2` | Remove a managed copy, retaining the verified cache. Removing the default clears the selection. |
| `forma sdk repair` | Restore the active installation and refresh declarations. Optionally name an installed version. Use `--offline` to prohibit downloading. |
| `forma sdk install --path ../forma-sdk` | Register a local checkout in place. It is unverified and must remain accessible. |
| `forma sdk link` | Refresh the current project's editor files explicitly. |

Use `--json` on SDK commands for schema 1 output and `--verbose` for detailed failures. SDK commands do not prompt. `forma new my-game` offers installation in an interactive terminal when no compatible SDK is selected. Use `--non-interactive` to fail immediately with setup instructions. For automated setup install the SDK first.

### Choosing a contract

Release 0.1.2 contains API 0.1.0 for Lua 5.4. The release determines the installation name. The API version determines the declarations and target runtime. The CLI checks both signed caret requirements against its build version and target runtime. A matching target does not prove that a native client is installed or compatible.

The stable target is 0.1.0. The candidate target is standalone 0.2.0 with native verification pending. An exact RC also counts as explicit opt-in. Installing an RC leaves a selected stable SDK active. Use `forma sdk use 0.2.0-rc.1` to switch explicitly. The ready-to-run starter requires a stable SDK.

A project can pin an exact release with a plain version on one line in `.forma-sdk-version` beside its manifest. The pin takes precedence over the default for this project. Run `forma sdk install` there for a stable pin. For a preview, install and select the RC outside the project first. Update the pin deliberately. Unpinned projects follow the user default.

### Verification and storage

Discovery reads the paginated [SDK releases](https://github.com/FormaGame/sdk/releases) API without credentials. The CLI uses uploaded assets only. It verifies Ed25519 over the original manifest bytes with the compiled SDK public key, checks the tag commit, validates the signed ZIP size and SHA-256, checks the three checksum lines and validates the canonical stored ZIP and file contents before activation. Integrity or transport failures stop resolution. Automatic selection may skip an authenticated incompatible release. Cached installs recheck signatures, receipts, checksums and contents without contacting GitHub. Offline clients need a CLI update for new revocations.

The user data directory is `%LOCALAPPDATA%\Forma` on Windows, `~/Library/Application Support/Forma` on macOS and `$XDG_DATA_HOME/forma` or `~/.local/share/forma` on Linux. Set `FORMA_DATA_DIR` to an absolute path for an isolated profile.

```text
sdks.json                         default, paths, client and signed release receipts
sdk.guard                         process lock
sdk-cache/stable/0.1.2/           manifest.json, manifest.sig, checksums.sha256 and ZIP
sdks/stable/0.1.2/                verified files
sdks/candidate/0.2.0-rc.1/        separate opt-in installation
```

Existing path registrations and selections remain local. The registry gains metadata when the CLI next saves it. Removal forgets a local registration without deleting its checkout. If a local version blocks an official install, unregister that local version first. Official identities stay reserved by receipts after removal. Never edit managed SDK files in place.

## Projects and editor support

```sh
forma new hello --namespace demo --template command
forma new playground --template experience
cd playground
forma add ../hello
forma check
forma dev
```

Explicit templates remain available for resource, command, lifecycle, bundle and empty experience projects. Package templates require a namespace. `--type` and its alias `--kind` accept resource or bundle. The default starter keeps source under `packages/hello`, records its path in `experience.toml` and installs a verified copy under `resources/demo.hello`. Commit the source, manifest and lockfile. Keep generated installation output ignored.

Install a LuaLS extension in your editor for autocomplete. The CLI merges Lua 5.4 and a relative library entry into valid `.luarc.json` settings. It copies declarations into `.forma/forma.lua` with an ownership checksum. Both dot paths are excluded from resource archives. Malformed or commented JSON is preserved with a warning. Back up edited or unrecognized declarations before moving them aside. Run `forma sdk repair` to regenerate missing files.

## Client and watch mode

The CLI checks an explicit `--client`, the saved user path, `FORMA_CLIENT`, then system locations. Paths must be absolute. A successful explicit launch remembers the executable. To set it without launching, use `forma config set client "D:\Forma\Forma.exe"`. System probes cover `C:\Program Files\Forma\Forma.exe` and its `Forma\Binaries\Win64\Forma.exe` alternative, `/Applications/Forma.app/Contents/MacOS/Forma` and `/opt/forma/Forma`. These probes are conveniences. Native support depends on the actual build. The CLI does not search projects for clients.

Use `forma run --dry-run` to inspect the resolved path and single argument. `forma run` waits for the client without refreshing packages. Both run and dev accept `--experience PATH`. Dev launches once and watches local directory sources. `forma dev --once` refreshes without launching unless passed an explicit client. Legacy projects without an SDK or configured client can still watch files.

The watcher polls sizes and modification times every 300 ms, waits 250 ms for stability and validates changes before updating files and checksums together. Lua is compiled as text for syntax checking and never invoked. An optional absolute `FORMA_LUAC` can select a trusted external 5.4 compiler. Changes preserving both size and modification time may require `forma dev --once`. Stop with Ctrl+C. After graph or version changes, re-add the updated source, install and restart. In-game reload remains manual with `/dev resources reload demo.hello`.

## Diagnostics and recovery

- `forma doctor` checks local SDK integrity, editor configuration, client setup, manifest and installation. `forma check` adds Lua syntax checks and heuristic API warnings. Both support `--json`. Inspect warnings even when the command succeeds.
- If GitHub is unavailable or rate-limited, retry later or use a verified offline cache. For signature or provenance errors, confirm the CLI build and contact the SDK maintainers. Never substitute source ZIPs or change trust settings.
- Close applications holding SDK files, check disk space and data-directory permissions, then retry. The next SDK command recovers a pending `sdk-transaction.json`. Repair retains displaced damaged trees in sibling `.backup-*` directories. Back up damaged registries before restoring a known-good `sdks.json`.
- For modified game resources inspect `forma repair --dry-run` before `forma repair`. Keep backups under `.forma/installation-*/old` until edits are reconciled. Restore a missing trusted lock or move unmanaged resources to a backup before reinstalling. A valid interrupted package journal is recovered by `forma install`. Private API replay requires a fresh destination.

## Building and testing the CLI

Use current stable Rust and a native C toolchain for the bundled Lua parser. Linux also needs pkg-config and libdbus-1-dev. Use `cargo build --release --locked --bin forma` and add the absolute `target/release` directory to PATH. The release workflow stamps the CLI version from the Git tag. Source builds use Cargo's package version.

For distribution interoperability tests use a separate checkout of FormaGame/sdk at `baf5a9396688270790a3391b02180eacd46c8233`. With Python 3.9+, Node 20+ and Git, run `python3 scripts/release_fixtures.py --output dist/fixtures` there. Set `FORMA_SDK_FIXTURES` to that absolute output directory for `cargo test --locked --all-targets --all-features` in the CLI checkout. Only test code accepts the fixture key. To also exercise the real release in an isolated profile run `cargo test --locked --test onboarding clean_machine_live -- --ignored`. It expects the current compatible stable release to be 0.1.2 and uses a controlled executable instead of the game.
