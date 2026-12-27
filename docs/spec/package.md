# Package schema 1 · provisional local contract

UTF-8 TOML with integer schema = 1. Unknown keys fail validation. See [a test manifest](../../tests/support/sports.rs).

A package ID has at least two dot-separated segments and at most 128 ASCII bytes. Each segment is 1–63 bytes of lowercase a–z, digits and internal hyphens, including consecutive internal hyphens. Reject device names con, prn, aux, nul, com1–com9 and lpt1–lpt9 in any segment. Never fold case or rewrite names. The first segment is the namespace. The remainder is the package path.

Required strings under [package] are id, nonblank name, version (complete SemVer up to 96 bytes) and type (resource or bundle). Bundles cannot declare scripts. Their dependencies are resolved separately and their contents are never installed into resources/. The display name may differ from the ID.

| Optional fields | Representation |
|---|---|
| description, license | Strings. Proprietary terms are allowed. |
| repository, homepage, documentation, issues | Public HTTPS URLs without user credentials, query or fragment |
| authors, keywords, categories, capabilities | Arrays of strings |
| runtime | SemVer requirement pending runtime agreement |
| icon, screenshots | One path and an array of paths respectively. Files must be included. Image contents are unchecked. |

Optional [scripts] contains client, server and shared arrays of included .lua paths. Optional [dependencies] maps quoted IDs to [requirements](../dependencies.md). Optional [files] contains include and exclude arrays of case-sensitive relative globs. A single star stays within one segment and ** spans directories. Default inclusions are client/**, server/**, shared/**, ui/**, README.md and LICENSE. Explicit include replaces these defaults. Exclusions take priority except that package.toml is always included. See [archive rules](archive.md).

For [split builds](archive.md), place declared Lua scripts under client/, server/ or shared/ according to their role. The optional [distribution] table contains client, server and shared arrays of exact asset paths under the corresponding root. Client assets may also come from ui/. Assets must already be selected by [files]. Supported extensions are png, jpg, jpeg, webp, ogg, wav, css, html, js, woff2, uasset, uexp and ubulk. Configuration files have no asset rule. Shared scripts and assets are visible to clients. See the [split package generator](../../tests/support/api.rs). The top-level artifact_role field is reserved for generated client and server projections.

Schema 1 accepts TOML 1.1. The package, scripts, files, distribution and dependencies fields must be tables when present. A script path may appear only once across environments. Resources with no scripts remain valid. The manifest limit is 256 KiB. Source archives allow at most 4,096 files and 64 MiB of payload including the manifest. KiB means 1,024 bytes and MiB means 1,048,576 bytes.
