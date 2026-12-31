# 08B · Forma CLI server management and Framework synchronization

**PARTIAL** · Local implementation and macOS component verification passed. Native integration needs an approved 08D package and a matching standalone client. No platform has a verified deployable dedicated server from this work. No remote writes, release, deployment, firewall changes or changes to sibling checkouts.

## Inputs and identity

| Input | Reviewed revision or SHA-256 |
| --- | --- |
| FormaGame/cli base | `f4403dd85009b8f63e23039b97b6a1bb71c39d3d` |
| Working patch | `92d539f8f311cfff23ee7ef6f207003d13a051de386318d1bc307c8316db889d` |
| FormaGame/sdk receipt | `25794fed5d8f0d19b86421f163a8640191254c3d` |
| FormaGame/sdk producer | `3ce455ba26efc8a03b36fda4fb97d134ae236594` |
| FormaGame/forma 08C | `0c24a4b4b97f256226fa86f928135e6e60eaa0bf` |
| FormaGame/packs | `7ee110885e7068f84d76c2f3d4bf222eda8c25f7` |
| Framework 1.0.0 normalized contract | `564489a17cad90f1f59978e1a40e1c1a15e5aead4dee22193f558353aa549565` |
| SDK ZIP | `10e8a6cd3bab2ca96d9e5826b72c3e330bdf01fefdc4d6c0f510ddd1793f7441` |
| 08A-lock.json | `e9e279af296fa06bd68dbc783ce8fd5ff7fe86b0ffd45132531b0ae7b0c2a02b` |

Manager repository lookup returned 404. No Manager revision or integration is claimed. The patch is `dist/08B/08B.patch`, generated with `git diff --cached --binary HEAD` in a separate copy of the base including new source files and excluding this receipt. Reverse application checked. The developer's index was left untouched.

## Delivered

- SDK · Rebuilt the engineering archive, matched all 73 entries to the lock, updated 21 normalization inputs including seven server schemas and server rules, pinned compatibility metadata and retained independent signature, manifest, ZIP and installed-tree validation. Older client digests no longer confer trust. Historical 06 diagnostics replay remains separate.
- Installation · `forma server install`, `update` and `update --check`. Independent engineering installer key and manifest pin, native header, host checks, staged ZIP validation and atomic version selection. No public feed or approved server signing root supplied. Only self-contained artifacts are accepted. Existing processes stay pinned.
- Profiles · `new`, `validate`, `list`, directory selection and `--profile`. Private loopback Greybox, empty or explicit offline path-locked experiences, operator policies, quotas and directories. Registry-pinned server content, custom maps and public admission stay unavailable.
- Control · `start`, `stop`, `restart`, `status`, `logs --follow` and `resources list|refresh|start|stop|restart|ensure|reload`. Foreground supervision, lease, authenticated local discovery, bounded requests, correlated replies, structured events, generation checks, drain and clean-exit gating. The native server owns state and resource execution. Detailed loading stages require corresponding native log codes.
- Files · Cargo.toml, Cargo.lock, .gitattributes, .github/workflows/check.yml, README.md, docs/{development,runtime-integration,server}.md, scripts/Test-Server.ps1, src/{lib,main}.rs, src/developer/{mod,client,sdk}.rs, src/developer/sdk/{archive,manifest,store,tests}.rs, src/developer/session/{mod,tests,windows}.rs, src/server/{mod,cli,profile,schema,install,platform,control,runtime,tests}.rs and src/server/contract/ (seven server schemas, security schema, capabilities and Greybox TOML), tests/{developer,server_peer,windows_pipe}.rs and tests/fixtures/{history/06-diagnostics,ipc/diagnostics}.exchange.json.

## Verification

macOS arm64, rustc 1.100.1. Run the SDK producer and CLI commands in [development.md](docs/development.md#reproduce-the-sdk-tests) with both fixture variables. Use Python 3.11+ for SDK TOML validation and allow private loopback fixture sockets.

| Check | Result |
| --- | --- |
| Format, diff whitespace, Clippy with warnings denied, locked release build | PASS |
| Locked all-targets all-features tests | PASS · 136 standard tests, zero failures. Nested subprocess replay excluded from the count |
| Separate Unix server_peer executable | PASS · generated signing key and executable ZIP, platform, fingerprint, signature, missing binary, failed update, interruption, concurrent install and start, occupied UDP port, failed startup and timeout, stale and spoofed records, spaced Unicode path, readiness, logs, resource actions, pinned running version, restart, shutdown and Ctrl+C |
| SDK conformance | PASS · original fixtures, both profiles, policy and content tampering, protocol exchanges and malformed responses. SDK server.py accepted CLI-generated my-server with startup order [] |
| SDK check_resources.py | PASS · 37 packages, 111 archives, offline and frozen installs, editor link |
| Creator workflow | PASS · local source registration, isolated portable SDK install, new my-game, doctor, check, dev --once --offline. Doctor reported the absent registered client. Native dev correctly refused to start |
| Windows GNU x64 Clippy and release cross-build | PASS · executable produced, no Windows execution |
| Hosted CI, Linux execution, Windows ACL and named pipe integration, real Unreal readiness, standalone live reload | UNVERIFIED or BLOCKED · no push, native dependencies unavailable |

The mock service tests require local sockets. The final full run was outside the restricted shell sandbox. The CI workflow parses and both Python steps compile. Hosted runners still need to execute the updated SDK producer, three-platform locked checks, unelevated Windows profile and IPC checks, and kit verification.

Additional reproduction from a reviewed SDK checkout with CLI and LUAC set to absolute executable paths and PROFILE set to a canonical absolute profile directory

```sh
python3 scripts/server.py fixtures "$PWD/fixtures/server"
python3 scripts/server.py profile "$PROFILE"
python3 scripts/check_resources.py --cli "$CLI" --luac "$LUAC"
```

## Local artifacts

| Path | SHA-256 |
| --- | --- |
| target/release/forma | `d1367c12ce50539963bf141a385cd2655ec202427a6aeaeca70f9f3d2ee39490` |
| target/x86_64-pc-windows-gnu/release/forma.exe | `362e8f72dff44aa77d2f06e6e74f3ec9efc3796586eb16718bab4b13eade147e` |
| dist/08B/forma-08B-windows-x64.zip | `fa12fbb6db4c04a5f93a5232de8459113b2ae38a9211d77f6c154d28819f3fc9` |

The internal cross-built kit contains the CLI, reviewed portable SDK, engineering assets, instructions, provenance and smoke script. All 83 ZIP entries passed CRC verification and all listed checksums matched. No game, dedicated server, private signing key or production authorization is included.

## Windows and downstream handoff

Verify the ZIP digest independently. Extract to a fresh folder and run in a standard Windows PowerShell session from there. Use the approved 08D installer public key and exact manifest digest supplied independently for the final invocation.

```powershell
Get-Content checksums.sha256 | ForEach-Object {
    $expected, $file = $_ -split '  ', 2
    if ((Get-FileHash -Algorithm SHA256 $file).Hash.ToLowerInvariant() -ne $expected) { throw $file }
}
.\Test-Server.ps1 -Cli .\forma.exe -ProfileOnly
.\Test-Server.ps1 -Cli .\forma.exe -Artifact $BuildDir -PublicKey $ApprovedKey -ManifestSha256 $ApprovedDigest
```

- **08D** · Rebuild 08C against 08A, supply a signed artifact.json, artifact.sig and server.zip, and confirm the [launch and endpoint bindings](docs/server.md#rust-and-native-handoff). The inspected 08C build uses the previous fingerprint, server.json, log stages and console shutdown. It cannot prove protocol 1 readiness. Provide native operator peer checks, discovery, readiness, structured loading events, drain and resource results. Verify clean shutdown and negative paths with a real Windows build.
- **08E** · Reuse the blocking Manager interface and Rejection type in Rust. Enforce operator authorization and keep discovery, installation and control in the trusted backend. No dashboard or daemon was implemented.
- **08H1** · Use the pinned SDK and isolated CLI kit for integration. Capture actual client and server receipts, map, policy and lock evidence, with separate standalone and multiplayer checks. Do not use historical 06 fixtures as active trust.
- **08J** · Gate acceptance on hosted CI and real Windows evidence including ACLs, identity mismatch, startup, resource rollback, restart and cleanup. Keep production distribution blocked pending approved artifacts, installer root and platform validation.

Next action is the 08D binding and signed build handoff followed by the native smoke. No release is authorized.
