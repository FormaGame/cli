# Read-only registry consumption

Static registry consumption supports a default registry, named registries and explicit source bindings. No login, publication, private credentials or registry writes are involved.

## Choose a source

Use a trusted registry that serves the [static schema](spec/registry.md). The following example uses illustrative names. Substitute a real root and package served there.

```sh
forma init --registry https://packages.example.org/
forma search inventory --type resource
forma info example.inventory
forma versions example.inventory
forma info example.inventory@1.0.0
forma add 'example.inventory@^1'
forma tree
forma install --locked
forma install --frozen
```

For an existing local experience, pass `--registry <base-url>` to add or an unlocked install. The command saves the root on successful commit. Existing source pins cannot silently move to another registry. A first ID add in a blank experience selects official and saves it after successful installation. An existing local catalog, configured aliases or explicit source bindings disable this implicit selection. A missing package never triggers a search elsewhere.

Discovery uses an explicit flag, then the experience binding, then the provisional `official` alias for `https://raw.githubusercontent.com/FormaGame/registry/main/`. No live repository or index is assumed to exist. Only forma and formagame namespace entries from this root receive the Official label or match `search --official`. Other registry entries display as Community. These labels convey no code safety guarantee.

## Downloads and installation

The CLI reads registry.toml and individual package records as resolution needs them. Search uses search.toml. Stable selection excludes withdrawn releases and prereleases unless a prerelease requirement explicitly matches. Suspended packages fail and deprecated packages warn. A registry may explicitly permit [locked reuse](spec/lockfile.md) of withdrawn releases. Deprecation may suggest a replacement. See [local governance](governance.md) for review and withdrawal examples.

A selected archive must match its declared byte size and SHA-256. The CLI inspects the canonical archive and checks schema, ID, version, type, dependency requirements, runtime and declared capabilities. This includes bundles. Redirect URLs stay transient. Release hosting can disappear, and a missing artifact without a verified cached copy stops the transaction.

Use public HTTPS URLs without user information, queries or fragments. For local tests only, HTTP loopback roots restrict artifact requests to that same origin. Metadata redirects are rejected. Artifact requests allow up to four validated redirects, including temporary signed download URLs. Each request has a 30-second timeout. Metadata responses are limited to 2 MiB and archives to 69 MiB including ZIP overhead.

## Update packages

```sh
forma outdated
forma update --dry-run
forma update example.inventory
forma update
```

Outdated compares current pins, the compatible graph and latest stable candidates. Update resolves within manifest constraints. A targeted update prefers existing pins for other packages where possible. An unqualified add writes * and permits major upgrades. Use a caret range to limit upgrades or a complete CLI version to pin exactly. Dry runs may refresh metadata but skip archive download and installation. Installation failures preserve the previous managed resources and lockfile.

## Cache and offline use

```sh
forma cache info
forma cache list
forma cache verify
forma cache clean
```

The shared registry-v1 directory lives under ~/Library/Caches/forma on macOS, LOCALAPPDATA/Forma/Cache on Windows and XDG_CACHE_HOME/forma or ~/.cache/forma on Linux. Set FORMA_CACHE_DIR to override the parent directory. FORMA_CACHE_MAX_BYTES limits combined metadata and archive storage to 1 GiB by default. Writes evict the oldest modified entries first.

Metadata is keyed by the SHA-256 of its URL and includes a checksum of its bytes. Online commands refresh metadata. Verified archives are keyed by content digest and rechecked on reuse. Verify checks digests, TOML syntax and archive structure. Clean removes recognized regular cache files only. It leaves experience resources, lockfiles and configuration intact.

Use --offline to consult only local inputs and cached records. Missing or corrupt entries fail offline. An online install can replace damaged cache entries. Frozen combines offline and locked checks. See [lockfile semantics](spec/lockfile.md) and [trust boundaries](security.md).

## Multiple static registries

Use `forma registry add studio https://packages.example.org/` to name an approved static source in the current experience. Use `forma registry bind studio studio` for an entire namespace or `forma registry bind studio.chat studio` for a specific ID. An exact ID binding takes precedence over the namespace, then the default registry applies. A local path or unlisted URL may not overlap a named binding. Use `forma add studio.chat --registry studio` to record an exact binding if no binding already applies. Bind transitive namespaces separately. Search targets one registry at a time. Info and versions respect ID and namespace bindings.

Inspect with `forma registry list` and `forma registry info studio`. Remove bindings with `forma registry unbind TARGET` before `forma registry remove studio`. An alias cannot move a locked package to a new origin. The authenticated private API remains a separate workflow.

## Unlisted archives

Use `forma add https://packages.example.org/example.forma --sha256 DIGEST` only with an independently trusted lowercase SHA-256. The CLI verifies a full canonical archive, persists its exact identity, URL and digest, and rechecks cached bytes on offline installs. An unlisted archive cannot replace an existing registry pin. Remove a package from the graph before changing its source. Registry acceptance and publisher identity cannot be inferred from this checksum.
