# Phases A–G audit

Reviewed the CLI against the supplied *Forma — Package Registry and Publishing Architecture* specification, especially the phase checklist in §33, testing requirements in §31 and the developer journey in §34. The environment contains the CLI and synthetic fixtures. The original Unreal loader and an independent reference archive implementation were unavailable. No live infrastructure, publication or Unreal operations were performed.

## Findings and changes

| Phase and sections | Findings addressed | Verification |
|---|---|---|
| A · §§4, 7–8 | Ordinary builds now run the distribution secret scan. Declared distribution assets are checked at load time. Literal asset names are escaped in generated glob lists. Added metadata and dependency limits and rejected redirected package roots. | [Local archive tests](../tests/local.rs), [split builds](../tests/api.rs) |
| B · §§17–21, 25 | Added local version editing and support for forma.toml alongside existing experience.toml. Reject ambiguous roots. Validate lock graph reachability, direct pins, ordering and cycles before pruning. Check journal paths and conflicts before recovery. | [Management tests](../tests/management.rs) |
| C · §§16–18, 22–28 | Package IDs win over same-named directories. Added @latest, exact build suffixes, named static registries, namespace and ID routing, and digest-pinned unlisted URLs. Refuse source substitution and validate UTC publication timestamps. | [Registry tests](../tests/registry.rs) cover cache corruption, frozen replay, redirects, updates, failed downloads and two isolated servers. |
| D · §§5–6 | Reject malformed CI registry scope and verify the claim commit path, parent and branch head before requesting review. Namespace operations use the bound registry when applicable. | [Identity tests](../src/identity/tests.rs) use synthetic OAuth events, HTTP mocks and an in-memory credential store. |
| E · §§9–10 | Pending recovery formerly compared only the artifact URL and digest. Recheck release identity, both assets, branch ancestry, single-file delta, complete record and current head. Reject duplicate matching assets. | [Publication tests](../src/identity/publish/tests.rs) cover interrupted operations, rejected reviews, competing submissions and altered pending records. |
| F · §§14–15, 23 | Trusted snapshots must include ownership for package namespaces. A reviewer targeted by a removal cannot decide that proposal. | [Governance tests](../tests/governance.rs) cover trust, consent, authorization changes, immutable history, withdrawals and deprecation. |
| G · §§24, 28–29, 33 | Private installs now share the CLI exact version interpretation and lock graph validation. Verified signed role-specific installation, storage integrity, access removal, marketplace entitlements and locked replays. | [API tests](../tests/api.rs) and [signature failures](../tests/registry.rs) |

## Verification and limits

The locked offline suite passed 89 tests. Formatting, Clippy with warnings denied across all targets and release compilation passed. The cross-phase test in tests/registry.rs builds a fixture, checks the offline publication preview, submits and approves synthetic metadata, installs from loopback, bumps a patch, repeats review, previews an update, applies it and replays frozen. It changes only the served copy of the artifact URL to loopback. GitHub writes are simulated separately.

- **Source choice.** A first explicit ID add in a blank experience selects official. Local catalogs and private bindings disable that default. Run experience commands at the root. Existing experience.toml projects keep their filename.
- **Trust boundaries.** Use a trusted, stable working tree and review lockfile changes. Recovery handles interrupted processes. Concurrent filesystem tampering, power-loss durability and OS-level isolation of untrusted parsing remain outside this prototype. Secret scanning is heuristic.
- **Deployment.** Real OAuth, OS keychain behavior, hosted GitHub workflows and other operating systems were not exercised. Governance uses simulated account IDs. The private API supports approved fixture artifacts and free entitlements. Production key management, billing and service deployment remain open.
- **Runtime.** Archive interoperability, script load order, client access and capabilities need [Unreal coordination](runtime-integration.md). No gameplay code was executed.

## Workspace inventory

The [test helpers](../tests/support/) generate package trees, registry records, archives and signing material in temporary directories. Archive and lockfile tests check fixed digests. The CLI reads trusted publisher keys from an independently configured directory.
