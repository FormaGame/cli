# Forma CLI

`forma` is the command-line tool for creating, managing and publishing Forma packages. Use it to build resources, group packages into bundles and manage an experience’s dependencies.

## Set up a local server

Run `forma server new my-server`, enter the new folder and run `forma server validate`. This creates a private Greybox profile with no gameplay packages. Starting it requires a separately approved protocol 1 server build. Use a signed 08BD engineering bundle. The older 08C and 08D packages are incompatible. See [server setup and troubleshooting](docs/server.md).

## Start a game

With the Framework **1.0.0** CLI and a registered standalone game installed, run

```sh
forma new my-game
cd my-game
forma dev
```

Approve the project in Forma and try `/hello`. Expect **Greeted** and the log **Welcome to Forma!**. Edit `packages/hello/client/main.lua` and save. The CLI manages the SDK, editor declarations, lock and installed resources. In-game errors are available through `/dev resources errors demo.hello`.

Using a portable engineering kit? Keep `sdk` beside the executable, add its folder to PATH, and [register the verified game build](docs/runtime-integration.md) once. Check the selection with `forma client info`. The current SDK requires a matching 08BD client receipt. macOS uses manual reload. Without a game, run `forma dev --watch-only` for disk updates.

See [SDK setup and recovery](docs/development.md) and [client integration](docs/runtime-integration.md).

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
