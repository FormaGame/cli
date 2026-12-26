# Dependency declarations

Quote dotted IDs so TOML parses them as single keys.

```toml
[dependencies]
"example.inventory" = "^1.0.0"
"acme.vehicles.sports" = "=1.2.3"
```

Validation uses Rust semver VersionReq. A bare 1.2.3 has caret semantics. Use =1.2.3 to pin. CLI shorthand forma add acme.vehicles.sports@1.2.3 writes the exact requirement. Prereleases require an explicit compatible prerelease comparator.

## Resolution

Package requirements are portable strings. Only [experience.toml](spec/experience.md) can bind an ID to a local path. All dependents share one binding. Explicit paths take priority over the local catalog. Missing bindings cannot fall back to another source.

The solver intersects all requirements on each ID. It tries the fewest-candidate ID first, using lexical order for ties. It prefers the locked version and then descending SemVer precedence. It backtracks when new edges conflict or form cycles. Equal precedence for multiple local candidates is ambiguous, including versions differing only by build metadata. The graph is limited to 256 packages and 100,000 search states including restarts for newly fetched metadata.

A conflict names the immediate dependents and requirements from a failing branch. A cycle lists the participating IDs. Review the selected edges with forma tree. For local development, keep source projects outside resources/ and rerun forma add ./path to explicitly refresh a changed project.

Both static and private CLI requests treat a complete version as exact, including an explicitly supplied build suffix. The CLI shorthand @latest selects an eligible stable version under the remaining graph constraints. Static add writes * and drops the prior preference for that ID. Named channels such as beta and nightly have no registry contract yet.
