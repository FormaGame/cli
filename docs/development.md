# Your First Forma Resource

This guide uses the local development CLI. The original v0.1.0 binary predates these commands, even though this checkout still reports 0.1.0.

## Set up the tools

With current stable Rust, build from the CLI checkout and prepend its release directory for this terminal. On Linux the native keyring build needs pkg-config and libdbus-1-dev.

```sh
cargo build --release --locked
export PATH="$PWD/target/release:$PATH"
forma sdk install --path ../forma-sdk
forma sdk info
```

For a persistent user installation use `cargo install --path . --locked` with Cargo's bin directory on PATH. Upgrade from an updated checkout by adding `--force`. On Windows use PowerShell and add the absolute target/release directory to the session Path or use Cargo install. CI targets macOS ARM64, Windows x64 and Linux x64. See the release workflow for additional packaging targets.

Use a trusted Lua 5.4 compiler. Discovery tries luac5.4, luac54 and luac on absolute PATH entries. To override, set FORMA_LUAC to the absolute compiler path. LuaLS provides autocomplete in editors such as VS Code. The compiler and editor are optional for packaging.

## From an empty directory

```sh
forma new hello --namespace example --template command
cd hello
forma doctor
forma check
forma validate
forma build
forma inspect dist/example.hello-1.0.0.forma
cd ..
forma new playground --template experience
cd playground
forma add ../hello
forma tree
forma install --frozen
forma check --json
```

The command template registers /hello and returns a structured result. Edit client/main.lua to change the message. Shared scripts run first in declaration order in the target contract. Never execute server scripts in a client. No package code runs during these checks.

The default resource logs a message. Other templates include lifecycle, command, bundle and experience. Package templates require --namespace. Use --type resource or --type bundle (alias --kind) for legacy scripts. Choose either a template or a type. Creation requires an unused directory. The resource templates omit server stubs. Add server scripts explicitly if needed.

The playground points at source so that development edits can be refreshed. For an immutable archive instead, start a fresh experience with `forma init` and add the built .forma file. See [package management](package-management.md) and [dependency resolution](dependencies.md).

## Run and iterate

```sh
forma run --client "/absolute/path/to/Forma" --dry-run
forma dev
```

Use an absolute path to a trusted development executable via --client or FORMA_CLIENT. From elsewhere add --experience PATH. Run passes one argument, `-FormaExperience=<absolute directory>`, and never installs anything. It waits for exit unless launched by dev. The CLI checks file and platform basics. It cannot certify engine compatibility. Use the actual executable inside a macOS app bundle.

With a compatible development client, remove --dry-run, open its command bar and enter /hello. Expected output is “Hello from Forma!”. Lua execution, cleanup and reload require Windows runtime integration. Shipping builds in the reviewed native snapshot ignore the experience flag.

Dev watches explicitly bound local directories every 300 ms and waits for 250 ms of stability. Use --once for a single pass or --client PATH to also start a client. A verified change updates the installed files and checksum in one transaction. Script refresh requires a 5.4 compiler. Invalid changes leave the prior installation in place. Edit again to retry. Use `/dev resources reload example.hello` when implemented in the client. No reload IPC is sent. Stop with Ctrl+C. For graph, version or binding changes stop dev, re-add the project, install and restart. Archives and registry packages are outside the watcher.

## SDKs and diagnostics

`forma sdk install` registers the current SDK checkout in place. --path selects another directory. Keep it available. Use `forma sdk list`, `forma sdk use 0.1.0`, `forma sdk info` and `forma sdk remove 0.1.0`. Reinstalling a version updates its path. Removal only forgets the registration. SDK compatibility targets 0.1.x, separately from package and CLI versions.

Generated resources copy the selected metadata to ignored .forma/forma.lua. After cloning, switching or updating an SDK, run `forma sdk link` in the package. Merge ".forma/forma.lua" into workspace.library and set runtime.version to "Lua 5.4" in an existing .luarc.json. Link refreshes the managed metadata only. It leaves editor settings alone.

Registrations live in sdks.json under ~/Library/Application Support/Forma on macOS, %LOCALAPPDATA%/Forma on Windows or $XDG_DATA_HOME/forma (default ~/.local/share/forma) on Linux. FORMA_DATA_DIR overrides the directory with an absolute path.

Doctor inspects the current directory, SDK, compiler and optional client. Check also parses selected Lua sources via luac -p on stdin and warns on simple unknown Forma.Namespace.Method calls at the start of a line. It does not resolve aliases or dynamic calls. Both --json reports contain schema 1, ok and checks with check, status and message. Status is pass, warning, failed or not_applicable. Failures exit nonzero. Inspect warnings for skipped Lua and SDK checks. JSON uses validation categories and API warning counts. Run without --json for local file details. Doctor warns when a generated project has missing or stale annotations. An unmanaged entry under resources or an interrupted installation fails validation, even in an otherwise empty experience.

## Recovery

- Missing or modified installed files prevent destructive replacement. Review `forma repair --dry-run`, then use `forma repair` to restore locked bytes. The command reports the retained backup under .forma/installation-*/old. Keep the backup until edits are reconciled. Use --offline for local sources and cache only.
- Missing lockfile with existing resources requires restoring the trusted lock or moving the unmanaged directories to a safe backup before installing. Changed source checksums require the original bytes or an explicit source update. Repair never changes pins.
- A valid interrupted journal is rolled back by the next install. Review retained .forma/recovered-* files. An empty active directory can be removed safely by the CLI. Back up damaged or conflicting journals before manual intervention.
- Private mock API installations include experience.toml, forma.lock and resources. Use authenticated API replay into a new directory for recovery. [Split role rules](spec/archive.md) apply. Public install and repair refuse private pins.
