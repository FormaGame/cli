# Forma CLI

`forma` is the command-line tool for creating, managing and publishing Forma packages. Use it to build resources, group packages into bundles and manage an experience’s dependencies.

## Start a game

This walkthrough needs the next CLI build. Released CLI versions through v0.1.2 use the older local SDK setup. See the [developer guide](docs/development.md) for building this revision.

1. Download the CLI for your platform from [GitHub Releases](https://github.com/FormaGame/cli/releases), check the archive against `checksums.sha256`, and put the extracted `forma` or `forma.exe` on your PATH.
2. Run `forma sdk install`. The CLI verifies and installs the official Lua SDK.
3. Run `forma new my-game` to create a starter experience.
4. Enter it with `cd my-game`.
5. Run `forma dev` with a compatible Forma Development client. If the CLI cannot find it, run `forma config set client "D:\Forma\Forma.exe"` once with your actual path, then retry.
6. Enter a world, open the command bar and type `/hello`. Expect **Hello from Forma!**

Edit `packages/hello/client/main.lua`. After the CLI reports a refresh, enter `/dev resources reload demo.hello` in the game. Keep edits out of the managed `resources/` directory.

A LuaLS editor extension enables autocomplete. The CLI supplies the declarations and Lua 5.4 syntax checks. The SDK and client are separate downloads. Shipping clients ignore local experiences.

See [SDK management, templates and troubleshooting](docs/development.md) and the [Windows acceptance checklist](docs/runtime-integration.md).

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
