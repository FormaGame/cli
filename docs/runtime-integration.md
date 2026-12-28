# Forma Development client integration

The CLI and [SDK distribution](development.md) target Lua 5.4. The reviewed client is FormaGame/forma at `7a5fc317c2a84a0759554735b81bb2d35dbcf104`. Its resource subsystem accepts one `-FormaExperience=<absolute-directory>` argument, including a quoted whole argument. The CLI spawns the executable directly. Shipping builds ignore the flag. The CLI cannot determine whether an arbitrary executable implements the runtime.

## Windows acceptance checklist

- [ ] Use a clean user profile or a fresh absolute `FORMA_DATA_DIR`. Put the new Windows x64 CLI binary on PATH. Confirm `forma --version`.
- [ ] Use a packaged Development client compatible with API 0.1.0. If outside a supported install location, run `forma config set client "D:\Forma Dev\Forma.exe"` once.
- [ ] Run `forma sdk install` and `forma sdk info`. For the current release verify official 0.1.2, contract 0.1.0 and a verified signature. Repeat with `forma sdk install --offline`.
- [ ] In a parent folder containing a space and a Unicode character, run `forma new my-game`, then `cd my-game`. Check that `forma doctor` and `forma check` verify one installed package. With LuaLS enabled check completion for `Forma.Commands.Register`.
- [ ] Run `forma dev` without client arguments. Confirm one client launches, loads the intended experience and starts `demo.hello`. Enter a world and execute `/hello`. Record the actual result. Expect **Hello from Forma!**
- [ ] Edit the greeting under `packages/hello/client/main.lua`. Wait for the disk refresh, then run `/dev resources reload demo.hello` and `/hello`. Confirm the edit appears. Save broken syntax and verify the previous installed bytes and lock remain unchanged. Restore valid source and retry.
- [ ] Stop the watcher with Ctrl+C. Confirm the saved client selection survives a fresh terminal.

## Handoff for automatic reload

The client team should define a Development-only, authenticated local session with a protocol version, experience identity and supported contract. Agree on a message carrying resource ID and committed checksum. The client must validate the loaded experience and package ownership, preserve the working instance on failure and acknowledge the applied checksum or return a structured error. Define opt-in, timeout, disconnect and restart behaviour before adding CLI support. Keep manual reload as the fallback. The current CLI only reports disk refresh and sends no IPC.

## Historical 0.1.0 review

The following notes describe the earlier packaging baseline. See the [current developer guide](development.md) for SDK setup, bundled syntax checks and client discovery.

## CLI

Local work extends FormaGame/cli at bc795a7. Start with [Your First Forma Resource](development.md). The release tag remains unchanged. No native files or external accounts were modified.

Added src/developer/{mod,templates,sdk,check,watch}.rs, src/local/development.rs, tests/developer.rs, docs/development.md and .github/workflows/check.yml. Updated README.md, this handoff, docs/spec/{package,experience,lockfile}.md, src/{main,lib,archive,manifest,local,resolver,transaction,transport,version}.rs, src/local/{bindings,unlisted}.rs, src/identity/api/{mod,install}.rs and tests/{api,management,registry}.rs. Existing Cargo dependencies and release workflow are unchanged.

- New commands include sdk install/list/info/use/remove/link, doctor, check, run, dev and repair. New accepts five templates. The old --type forms still work.
- Keep schema 1, LF file bytes, canonical stored ZIP, sorted entries, checksum reconstruction and a single installed version per ID. Package manifests are bounded at 256 KiB, experiences at 2 MiB and locks at 16 MiB. Archive payload remains 64 MiB over at most 4,096 entries. Readers accept unsorted package records while writing sorted IDs. Dependency lists stay sorted and unique.
- CLI owns malformed TOML rejection, URL authority and local source validation, origin checks, exact build resolution, transaction recovery and the private experience manifest. Full packages include selected files. Client and server projections contain only their own declared scripts and assets plus shared files. Never distribute full or server artifacts to players. Each role has its own checksum. Authenticated API replay remains mock-only. Signature verification is independent of native checksum comparison.
- The client owns lifecycle, sandboxing, dependency start order, authorization, runtime compatibility and game command execution. Preserve metadata-only resource support. The reviewed client checks installed files rather than opening archives. It has its own cumulative integrity budget. Treat skipped checks as warnings.

### Compatibility review

Native reference 7cc960408314a5761a191391c421ccfaab60f6d7. Reviewed ResourceCompatibility, ResourceDevelopment, Resources, Commands, resource discovery and subsystem, manifest and experience readers, lock graph, SemVer, integrity and command registry. The other SDK, packs, docs, modkit and registry remotes were empty during inspection.

Ran isolated copies of Source/FormaEditor/Fixtures/generate.py with released and development CLIs. Across 288 package cases, 36 experience cases, 41 lock cases and 1,995 version matches, six answers changed to rejection. They cover list-shaped scripts, a repeated script, missing HTTPS authority, a root with another build and two mismatched exact-build comparisons. The native team should update its duplicate-script and URL checks and regenerate comparison data. Native automation has not run here. Metadata shape alone cannot prove that a role artifact is canonical. Continue to compare installed content with the trusted lock.

## SDK

The separate forma-sdk repository contains VERSION, CHANGELOG.md, CONTRIBUTING.md, README.md, schemas/api.json, compatibility/runtime.json, specs/{api,runtime}.md, lua/library/forma.lua, lua/examples/{hello,commands,lifecycle}.lua, scripts/generate.py, Git attributes, ignores and SDK CI. Lua 5.4 contract 0.1.0 covers Log, Commands and Resources. The generated reference and editor metadata derive from the JSON definition. No implementation of the runtime is shipped.

The brief left the precise Register return shape unspecified. Examples use a single result table with success, code, message and optional data. Confirm this with the Windows team before freezing bindings. Also confirm subcommands, argument defaults, positional Execute arguments, lifecycle callback returns, exception handling, native success to ok mapping and the capability groups. No permission is granted by a declaration. SDK version and runtime requirements are distinct.

## Packs

The separate forma-packs repository contains resources/hello, resources/example-commands, resources/example-dependencies and bundles/examples with package manifests and Lua examples where applicable. It includes hello and command walkthroughs, experiences/playground/experience.toml, fixtures/expected.json, scripts/{check,fixtures}.py, README.md, CONTRIBUTING.md, Git attributes, ignores and CI. Package IDs are forma.hello, forma.example-commands, forma.example-dependencies and forma.examples. The example bundle is a graph node only. The sample experience resolves local relative sources. Generated fixtures are ignored so users can regenerate them without committing installations. Packs CI uses the existing published CLI repository commit bc795a7 and has no dependency on unpublished features.

## Local acceptance on macOS ARM64

| Step | Observed result |
| --- | --- |
| 1 | Locked debug and release builds passed. |
| 2 | Baseline 89 tests passed. Updated suite 106 passed with zero failures or ignored tests. Formatting and Clippy with warnings denied passed. |
| 3 | Registered the local 0.1.0 SDK in a temporary user directory. Selection and removal preserved source checkouts. |
| 4 | Created example.hello from the command template with a portable editor configuration. |
| 5 | Manifest and selected files validated. |
| 6 | Lua 5.4.8 parsed generated scripts, SDK examples and packs. LuaLS 3.19.4 returned all three namespaces and eleven functions in an editor protocol test. |
| 7 | Built the command archive and SHA-256 sidecar. |
| 8 | Inspected the archive and confirmed script inclusion. Editor files stayed out. |
| 9 | Created an isolated experience and moved it to a path containing spaces. |
| 10 | Added the relative resource directory. |
| 11 | Compared installed client bytes with source. |
| 12 | Matched the lock digest against the built archive and replayed frozen. |
| 13 | Tree reported example.hello as a direct root. |
| 14 | Installed forma.examples offline in a copied playground. |
| 15 | Checked transitive edges, one hello installation and exactly three resource directories. Relocated and replayed the playground. |
| 16 | Doctor JSON passed in both experiences. Missing native client is optional. |
| 17 | Check JSON passed for resource and both installations. |
| 18 | Dry run printed the absolute argument and created no client output. |
| 19 | A controlled executable with spaces received exactly one -FormaExperience argument with the full path. |
| 20 | Edited a client script while dev was running. |
| 21 | Polling detected and debounced the edit. |
| 22 | Verified the staged installed bytes and manual reload notice. |
| 23 | Compared new lock SHA-256 to an independent hash of the rebuilt archive. |
| 24 | Introduced a Lua syntax error and observed failed refresh. |
| 25 | Verified the prior bytes and lock remained intact, restored source and rechecked. |
| 26 | Generated 23 portable cases twice, byte-compared outputs and verified expected CLI results. |
| 27 | Repeated builds matched the prior SHA-256 for the restored source and all official packages. |

All three CI definitions and the existing release workflow passed actionlint locally. Hosted runners, Windows, Linux, native Lua execution, reload, gameplay and OS-specific integration remain unverified. The API scanner is heuristic. The watcher compares sizes and modification times and may miss changes preserving both. Syntax checks need a trusted Lua 5.4 compiler. No mock client test establishes engine compatibility.

## Pre-commit audit

- CLI validation now rejects positional arrays for package pins and unlisted source records. Doctor and check report missing locks, interrupted transactions, unexpected resource directories, mismatched private routes and stale project annotations. JSON failures use bounded diagnostic categories. Dev verifies installed resources before refreshing a changed source.
- SDK generation rejects duplicate keys and types, invalid option flags, duplicate parameter names, inconsistent capability groups and unknown type references. Generated outputs were checked against the contract. A fresh LuaLS completion probe returned every declared namespace and method.
- Packs fixture generation copies only the required example inputs. The pinned CLI built from the existing Git revision and the updated release-mode CLI produced byte-identical portable cases. The richer --check pass requires a Lua 5.4 compiler. CI independently regenerates fixtures in a second location and compares the trees.
- No hosted builds or native automation were triggered. Run those as separate checks before shipping.

## Windows agent

1. Transfer the three local checkouts separately. Build the development CLI with current stable Rust and cargo build --locked. Run cargo test --locked. Use Python 3.9+ and configure a trusted Lua 5.4 compiler via FORMA_LUAC.
2. In packs run `python scripts/check.py --cli C:/Dev/forma-cli/target/debug/forma.exe` and `python scripts/fixtures.py --cli C:/Dev/forma-cli/target/debug/forma.exe --check --output C:/Temp/FormaCases` with a fresh output path. Alternatively copy fixtures/generated as a unit. Compare expected.json to the native discovery results. Keep invalid inputs in metadata-only tests.
3. Regenerate the native compatibility corpus in a disposable copy using the updated executable. Review all changed cases before updating native expectations. Run the Forma.Resources and Forma.Commands automation groups. Check byte integrity, namespace grammar, dependency order, bundle handling and private role boundaries.
4. Implement and verify the SDK binding, including shared-before-client ordering and exclusion of every server script. Run the playground with a development build and a quoted single argument such as `"-FormaExperience=C:/Dev/forma-packs/experiences/playground"` after offline installation. Test /hello, /example add 5 10 and teardown of all owned commands. Confirm failed registration cannot report successful startup.
5. Recommended next milestone is native contract conformance and resource lifecycle testing before adding reload IPC, more APIs or public distribution.
