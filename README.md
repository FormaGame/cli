# Forma CLI

## Start a game

With the Framework **1.0.0** CLI and a compatible Forma game installed, run

```sh
forma new my-game
cd my-game
forma dev
```

Enable Developer Mode in the standalone game and approve the project when asked. On Windows, wait for the CLI to confirm that `demo.hello` is active. Enter `/hello` in Forma. Expect **Greeted** and the log **Welcome to Forma!**. Edit `packages/hello/client/main.lua` and save to try live reload.

The CLI prepares the SDK, editor declarations, lockfile and installed resources. You don't need Unreal Editor, a separate Lua installation or symbolic links.

For engineering tests, extract the complete kit and put its folder on PATH. The current SDK needs a matching 09D client build. If `forma client info` cannot discover it, [register the packaged game once](docs/runtime-integration.md). On macOS and Linux, reload manually. Without a game, use `forma dev --watch-only` for disk updates.

### Choose a starter

| Command | Creates |
| --- | --- |
| `forma new my-game` | Minimal SDK experience with the `/hello` command |
| `forma new lobby --template webui` | Experience with a local HTML panel |
| `forma new arena --template multiplayer` | Experience with the SDK Echo resource. Two-player testing requires a compatible server |
| `forma new sandbox --template greybox` | Experience with the reference Greybox deployment recipe for review |
| `forma new inventory --namespace example` | Standalone Lua resource named `example.inventory` |

### Work in an experience

Use `forma add ../inventory` or `forma remove example.inventory` to change dependencies. Run `forma install` after editing requirements, or `forma install --frozen` to enforce the lock. Run `forma check` before `forma build` to package local sources into `dist/`. Use `forma doctor --json` for diagnostics and `forma sdk info` for SDK details.

See [SDK setup and recovery](docs/development.md) and [client integration](docs/runtime-integration.md).

## Set up a local server

With a verified Forma Server bundle registered, run `forma server create my-server`, enter the folder and run `forma server start`. The default recipe is `forma.base`. Use `forma server import --preview` inside an existing profile to review it for registration.

For a standalone profile without a runtime or recipe catalog, use `forma server new my-server`. Engineering builds require independent approval. A public combined installer is still pending. See [server setup and troubleshooting](docs/server.md).

## Build a resource

Start in an empty working directory. This creates a resource named `example.inventory`.

```sh
forma new inventory --namespace example
forma validate inventory
forma build inventory
forma inspect inventory/dist/example.inventory-1.0.0.forma
```

The build writes a reproducible `.forma` archive and its SHA-256 checksum to `inventory/dist/`. Inspection validates the archive and lists its contents without running Lua.

## Add it to an experience

From the same directory, create an experience and add the local resource.

```sh
mkdir world
cd world
forma init
forma add ../inventory
forma tree
```

`forma add` records the dependency in `experience.toml` and writes the resolved versions to `forma.lock`. `forma tree` displays the dependency graph.

Run `forma --help` to see all commands or `forma <command> --help` for individual options.

## Documentation

- **Packages** · [Resources and bundles](docs/package-management.md) · [Dependencies](docs/dependencies.md) · [Lockfiles](docs/spec/lockfile.md)
- **Formats** · [Package manifest](docs/spec/package.md) · [Experience manifest](docs/spec/experience.md) · [Archives](docs/spec/archive.md)
- **Registry** · [Discovery and updates](docs/registry.md) · [Authentication](docs/authentication.md) · [Namespaces](docs/namespaces.md) · [Publishing](docs/publishing.md)
- **Local prototypes** · [Registry review](docs/governance.md) · [Private packages](docs/private-registries.md) · [Signed storage and marketplace](docs/managed-artifacts.md)
- **Integration** · [Security](docs/security.md) · [Unreal runtime compatibility](docs/runtime-integration.md)

## Project status

Registry review runs in a local sandbox. Private packages, organizations and the marketplace use a local mock API. Archive compatibility with the Unreal runtime is still unverified.

GitHub publishing can create public releases and registry pull requests. Use `forma publish --offline --dry-run` from a package directory with the required publishing metadata to preview a release locally.

This repository contains the CLI, documentation and tests. Official package sources belong in [FormaGame/packs](https://github.com/FormaGame/packs) and registry records in [FormaGame/registry](https://github.com/FormaGame/registry).
