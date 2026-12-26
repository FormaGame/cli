# Local package management

## Create an experience and add a project

With forma on PATH, start in an empty development directory.

```sh
forma new inventory --namespace example
mkdir world
cd world
forma init
forma add ../inventory
forma tree
forma install --locked
```

Edit ../inventory/client/main.lua and run forma add ../inventory again to accept the changed local project. For a release, edit version in its package.toml, then run forma build ../inventory. To use the resulting archive, run forma add ../inventory/dist/example.inventory-1.0.0.forma with the actual version. Keep the bound directory or archive available for future installs. A changed archive at an already locked version is rejected.

## Build a bundle

From world, run forma new roleplay --type bundle --namespace example. Add this line under [dependencies] in roleplay/package.toml.

```toml
"example.inventory" = "^1.0.0"
```

Run forma validate roleplay, forma build roleplay and forma add ./roleplay. The archive contains the bundle's own files. The installer resolves inventory separately. Run forma remove example.roleplay to prune the bundle. Inventory stays installed because it was also requested directly.

## Select from the local catalog

Put project directories or archives in packages/ and run forma add studio.chat or forma add studio.chat@1.0.0. A complete CLI version pins exactly. Quote constraints containing shell punctuation. An ID without a requirement uses * and prefers an existing eligible pin. See [experience configuration](spec/experience.md) for explicit source bindings and [lock semantics](spec/lockfile.md) for install options.

## Installation and recovery

Commit experience.toml and forma.lock together. Exclude .forma/ and generated resources from version control. Edit the original sources. Forma refuses to overwrite unmanaged destinations, modified installations or extra files in managed directories. Back up local edits outside resources/ before restoring a clean resource.

Stop runtime readers while installing. A single writer stages validated files, manifest edits and lock changes under .forma/ on the same filesystem. The commit swaps individual paths by rename, backing up previous entries. Failures roll back in reverse order. If the process stops during commit, rerun forma install to recover before resolving again. Preserve .forma/active until recovery completes. This protects against interrupted processes. Concurrent readers can see intermediate states and sudden power loss is outside the durability guarantee.

See [registry consumption](registry.md) for remote discovery, installation and updates. See [authentication](authentication.md) for publisher identity. See [publishing](publishing.md) for release validation, submission and recovery.

## Change a package version

Run `forma version` in a package directory to read its version. Use `forma version patch`, `forma version minor`, `forma version major` or `forma version 2.0.0-rc.1`. Pass --path DIRECTORY to work elsewhere. Numeric increments clear prerelease and build suffixes. The CLI validates the result and replaces package.toml while preserving comments. Git and publication state are unchanged. Rebuild with `forma build`. Use an explicit ./ prefix for local directories or archives whose names resemble package IDs.
