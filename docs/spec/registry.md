# Static registry schema 1 · provisional read contract

Configuration requires integer schema 1, [registry] strings id and name, optional description, [policy] booleans require_namespace, require_checksum, require_review and immutable_versions, and [namespaces] reserved as an array of valid segments. The CLI requires all four policies to be true. The optional [policy] boolean allow_locked_yanked defaults to false. Reject incompatible policy and unknown schema. Local integrity rules always apply.

Validate a [package ID](package.md) first. Replace every dot with a slash, prepend packages/ and append .toml. For example, example.vehicles.sports maps to packages/example/vehicles/sports.toml. Fetch one record by path. Search reads a separate search.toml with integer schema 1 and a packages array. Each entry has a unique id, name, description, type, status and optional latest stable version. The solver always uses full records.

Require integer schema 1 and [package] strings id, namespace matching the first segment, name, type, description, repository and status (active, deprecated or suspended). License and documentation URL are optional. Deprecated packages may include a replacement field containing a different package ID. Descriptive fields may change under review. Identity and type stay fixed. Resolve ownership from the trusted [namespace record](namespace.md).

Each versions."MAJOR.MINOR.PATCH" table uses a full SemVer key, including any prerelease or build suffix. Require these immutable fields on acceptance.

| Field | Meaning |
|---|---|
| url | Approved public HTTPS artifact location |
| sha256, size | 64 lowercase hexadecimal characters and positive byte count |
| manifest_schema | Supported positive integer |
| dependencies | Table of ID to requirement strings, possibly empty |
| runtime | Optional runtime requirement matching the artifact |
| capabilities | Optional string array matching the manifest when supplied |
| publisher, published_at | Trusted provider and account ID joined by a colon, and UTC TOML offset datetime |

Require a mutable yanked boolean. Preserve every accepted version and digest permanently. The [local review workflow](../governance.md) checks identity, path, changed files, permissions, uniqueness, bounded artifact retrieval, size, digest, archive structure and agreement with manifest metadata and dependencies. Repeat authorization and uniqueness checks at acceptance.

Derive latest by greatest accepted stable SemVer precedence excluding yanked and suspended releases. Reject ambiguous equal-precedence candidates pending a build metadata policy. No eligible version means no latest. Deprecation warns. A locked yank requires explicit registry policy to reuse. Suspension blocks installation.
