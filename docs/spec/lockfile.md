# forma.lock schema 1

The [management tests](../../tests/management.rs) generate and check a deterministic lockfile. Record integer schema 1 and a roots table of direct ID-to-requirement strings. Write one package table per selected ID in lexical order.

| Field | Meaning |
|---|---|
| id, version, kind | Validated ID, exact SemVer and resource or bundle |
| source | path for explicit bindings, local:packages for the experience catalog, unlisted for digest-pinned URLs, registry:ID@BASE-URL for static registries or forma-api+BASE#ROLE for private installations |
| origin | Project directory, archive path or original artifact URL before redirects |
| checksum | Lowercase SHA-256 of the canonical archive, computed in memory for directories |
| dependencies | Sorted immediate dependency IDs, each with one resolved version |

Installation checks selected content against existing same-version pins. Re-adding a directory explicitly accepts its current bytes. A source change requires explicit selection. Catalog versions can have distinct origins. A local digest establishes reproducibility relative to the trusted lockfile. It cannot establish publisher identity.

| Command | Behavior |
|---|---|
| forma install | Prefer compatible pins, resolve missing dependencies and rewrite changed pins |
| forma install --locked | Require an existing lock matching the resolved graph and direct requirements |
| forma install --offline | Use local sources and cached metadata and artifacts only, allowing lock changes |
| forma install --frozen | Require both offline and locked behavior |

A locked install can materialize missing resources. Registry pins bind both the registry ID and normalized root URL. A different registry at the same alias or a changed artifact URL or SHA-256 for a pinned version fails installation. Frozen mode requires cached metadata and archives even if resources are installed. An online locked install may refresh the cache.

Withdrawal normally excludes a release. With `allow_locked_yanked = true` under [policy], --locked and --frozen may reuse the exact prior pin with matching source, artifact URL and checksum. Ordinary resolution and updates still exclude it. Suspension overrides this exception. Offline operation sees only cached policy and status.

Before reusing an existing graph the CLI checks for duplicate IDs, missing dependencies, cycles, disconnected pins, inconsistent direct requirements and unsorted or duplicate edges. A malformed lock cannot authorize pruning.

The lockfile limit is 16 MiB (16,777,216 bytes). A complete exact requirement with explicit build metadata such as =1.2.3+mac selects that build in both resolution and lock validation. Ordinary ranges and exact requirements without a build keep standard SemVer matching. Prereleases require an applicable prerelease comparator. Writers sort packages by ID and readers accept unsorted package records. Dependency edges remain strictly sorted and unique.
