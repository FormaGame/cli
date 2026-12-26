# Decisions for the Unreal team

1. Confirm the archive container, compression, timestamps, entry ordering, path encoding, case rules and size limits. Check the sports fixture in the loader before freezing schema 1.
2. Confirm package types, dotted ID mapping to resource directories, supported script paths and shared script load order.
3. Agree on runtime version syntax, capability vocabulary and enforcement. Metadata alone cannot grant access.
4. Define installed resource discovery, dependency ordering, one-version-per-ID behavior and the role of forma.lock.
5. Agree on full, client and server artifact boundaries and per-artifact checksums. The [split build prototype](spec/archive.md) uses an explicit client projection. Never send full or server archives to joining players. Keep server configuration private and exclude credentials from every role.

6. Confirm whether shared Lua, UI and cooked asset paths, capabilities and dependencies need role-specific declarations. Both projections currently retain the same dependency requirements and capabilities. Every transitive package must provide the requested role.
7. Define how a joining player obtains a short-lived client entitlement and how the runtime verifies it, handles revocation and enforces sandbox permissions. The local mock authorizes downloads only. No Unreal code or runtime protocol has changed.
