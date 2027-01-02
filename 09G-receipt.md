# 09G · Forma Framework 1.0.0 · Server provisioning

**PARTIAL**. Local provisioning and interoperability checks passed on macOS arm64. Windows runtime, real Manager pairing, hosted operation and combined distribution remain unverified. No release authorization.

## Reviewed inputs

| Component | Git revision |
| --- | --- |
| CLI 09E base | f28eb78fcfc94c678314f47421b70a1e26fc9919 |
| SDK 09D | 428e49afaa91c4aca8e7aeafe2b2f513f767ea7c |
| Forma 09F | cdff7d38057778da30e846d9ff37ddc44937afc9 |
| Packs 09I | 125d7f6871134fb9144e59ee89c7c6c89efe4420 |
| Manager | afd0e247a2bf7e1aa0f94364e3723fa8f3ae04a2 |

- SDK fingerprint `9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5`
- SDK development ZIP SHA-256 `982e3f8252a3f80051a78258d583f4d6f3e35e041b85e1fd6b33f113685c3842`
- Packs recipes/index.json SHA-256 `ca342b84c5dae16c652f930afe860d3cabe030297895da4fcc971314b3b28d4e`

## Manager handoff

Link crate `forma` directly. Import `forma::server::{Manager, Profile, deployment, provisioning::{Bundle, Catalog, Create, Prepared, ApprovedSource}}`. Use one private absolute store with `Manager::at(store)`. The existing Manager checkout still pins an older CLI. The isolated compile substituted this checkout as a path dependency. Manager must update its pin and wire the following calls to authorized backend actions. No CLI executable is needed by this API.

1. Discover `m.bundle()?`, `m.active()?`, `m.installations()?` and `m.list()?`. Call `bundle.inspect()?` for the component matrix and `m.install_bundle(&bundle, check_only)?` at installer time. When embedded, do not call the CLI launch helpers. The backend already owns Manager.
2. Use `bundle.catalog()?` or `Catalog::open(packs_root)?`. Present `recipes()`, `packages()` and `settings_schema(package_id)?`. Build `let plan = catalog.prepare(recipe_id, &settings)?;` where settings is a JSON object keyed by package ID and then dotted field name. Inspect `plan.preview()`. Retain the prepared object server-side. It binds the approved policy files, source checksums, lock, fields and permissions. Only approved complete stacks can be resolved.
3. Construct `Create { parent, name, port, plan: &plan, source: None }`. Call `m.preview_creation(&request, false)?`, surface compatibilityFailures and any validation error, then `m.provision_server(request, &cancel, &mut progress)?`. For offline preparation use `m.create_prepared(parent, name, port, &plan, &cancel, &mut progress)?`. Use workers, a cancellation callback returning bool and a progress callback accepting serde_json::Value. Cancellation is cooperative between stages. The synchronous installer can finish verification before cancellation is observed.
4. C14 import uses `m.preview_import(path)?` and `m.import_profile(path, approved_profile_sha256)?`. Require a trusted private path inside the permitted tenant boundary. Registration is in place, with a second digest check under supervision. Missing resources are staged from the exact local lock. No copy of credentials, logs, leases or supervision state. Never run two supervisors for the same profile.
5. Use `m.profile(Some(name))?` and `p.packages()?` offline. For install, update or removal pass the entire desired BTreeMap of package IDs and exact versions to `catalog.resolve_packages(&pins, &settings)?`. Conflicts and unknown combinations fail closed. For settings only, use `catalog.settings_plan(&p, id, &patch)?`. Review changes and call `p.deploy(expected_profile_sha256, &plan, &cancel, &mut progress)?` on the stopped profile. This replaces operator and experience directories with reviewed content. Keep backups and restart explicitly. Live resource status is separate. The current catalog has no second version to upgrade to.
6. Use `p.edit(expected_profile_sha256, &patch)?` for owner fields. It validates the complete TOML document before atomic replacement. Package bindings stay under deployment control. Existing identity, admission, logging and shutdown settings survive unrelated changes. Moderation data remains under data/. For legacy bans invoke `m.import_bans(&p, false)?` offline. Only pass true after explicit confirmation of absent history. The native 09F tool owns migration. Check its exit, profile-bound ledger, normalized records and exact original backup. Never reset the ledger on failure.
7. Call `p.recover_deployment()?` for interrupted deployment. The journal blocks launch until recovery. Failed creation restores the previous active manifest if still owned. Use `m.activate_installed(digest)?` for runtime rollback and `m.remove_unused(digest)?` for conservative cleanup. Stop all external direct launchers first. Store pins cover library launches, with additional native lease and supervisor checks on registered profiles. A direct native launch outside the registry cannot be inventoried.
8. An approved transport implements `ApprovedSource::open(sha256)`. `m.acquire(source, sha256, bytes, &cancel, &mut byte_progress)?` verifies size and digest before cache publication. Verify signatures and component provenance separately. Keep 09E `deployment::plan` and `deployment::provision` for SDK inventory proposals and health-gated transactions. A local prepared profile does not assert native readiness. Keep browser authentication, tenant authorization, audit, secret vaults and provider supervision in Manager.

## Distribution and operator steps

The installer owns the independently approved inventory digest and Ed25519 server public key. Use an owner-only, retained bundle root. This is the CLI engineering adapter layout pending agreement on a final combined artifact.

- SDK inventory.json contains matching engineering server and manager rows, target platform, architecture, protocol 1, Framework and fingerprint. The installer binds exact manifest digests.
- Forma owns server/{artifact.json,artifact.sig,server.zip}. Require the signed 09F build and independent public key. The 09F receipt references manifest `5e837bb2eb0fb0f166ef07d8a5a587e0cdc4a479d9245f43fe53f39af2568544` and ZIP `5fe40a5c1596fb0ed00cae6811345432803374d960a548274141816b47943bbf`. These bytes were unavailable here.
- Manager owns manager/forma-manager.exe (Unix forma-manager) and manager/manifest.json. The latter is the exact component object excluding manifestSha256. The independent inventory pin binds the manifest and executable SHA-256. No production signing authority is implied.
- Packs owns packs/{recipes,packages/forma.empty,fixtures/voting/operator,fixtures/voting/experience/packages/voting}. Preserve exact file bytes. No install scripts run.
- Build the library first, link Manager against it and assemble the bundle after both native builds. Do not build or download Manager from inside Manager.

From a private Windows test directory, with independently supplied environment values and the CLI on PATH, run

```powershell
forma server bundle "$env:FORMA_BUNDLE" --inventory-sha256 $env:INVENTORY_SHA --public-key $env:SERVER_PUBLIC_KEY --check
forma server bundle "$env:FORMA_BUNDLE" --inventory-sha256 $env:INVENTORY_SHA --public-key $env:SERVER_PUBLIC_KEY
forma server create my-server --preview --json
forma server create my-server
cd my-server
forma server doctor
forma server start --headless
```

Use a second terminal for status, resources list, restart and stop. Pair interactively in a private terminal. Automatic Manager launch verifies the image, process birth and database lock. This does not verify authenticated browser health. Use provider mode only with an independently supervised Manager. See [operator instructions](docs/server.md) for offline deployment and ban migration. Test migration on a disposable copy with known legacy records, verify the backup byte-for-byte and confirm denied users remain denied after restart.

## Reproduction and evidence

Run from the CLI with FORMA_PACKS pointing to the reviewed Packs tree and FORMA_SDK_FIXTURES and FORMA_SDK_EXTRACTED pointing to the generated 09D framework/1.0.0 and extracted directories. Use separate private test data.

```sh
cargo fmt --check
cargo check --locked --all-targets --all-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets --all-features --no-fail-fast
cargo build --release --locked --bin forma
FORMA_SERVER_STRESS=1 cargo test --locked --release --test server_peer
cargo test --locked --release --test server_peer
```

- macOS Rust suite, signed synthetic peer, 50 restarts and 100 concurrent commands under log follow. The stress run preceded the final Manager ownership refinement. The release peer rerun includes a synthetic Manager, foreign lock rejection and reuse.
- Verified real Packs deployments with scripts/recipes.py deploy for forma.base, forma.empty and forma.voting. Previewed, imported and validated each. SDK scripts/server.py profile accepted CLI-created profiles with startup orders [], [forma.empty] and [demo.voting].
- Checked interrupted activation and rollback, stale plan, cancellation, bad settings, non-destructive profile edits, corrupt cache, insufficient space request, truncated downloads, shared installation removal guards, migration and isolated profiles.
- SDK server fixtures and resource checks passed for 37 packages and 111 archives. PowerShell profile, default path and SHA-256 checks passed on Mac. Manager snapshot passed cargo check --offline --all-targets.
- Windows x86_64-pc-windows-gnu cross-Clippy, test compilation (lib and windows_pipe) and release build passed with LLVM-MinGW. The workflow pins Packs and runs the profile tests under the temporary Windows account. Native Windows MSVC, Linux Actions, real Unreal and Manager browser acceptance still require execution.

Local files under dist/09G are ignored. SHA-256 digests follow.

| Artifact | SHA-256 |
| --- | --- |
| 09G.patch against CLI base, excludes this receipt | 9ccf2be556789ca7802d47af105e7414552880cddc9aa5b17854e53c85d457c1 |
| Forma-09G-Windows-x64.zip, local CLI engineering kit, 153 checksums verified | 2981d2441880661a27d986898c6b92620cfa33959e9252ee64c5e59d6d80ae43 |
| Windows forma.exe | 2e7db42e35d1f38386c820e49c0e76e157cad100aff86cc27aa7d21b7ea1184a |
| Mac target/release/forma | 0a8ba5aa8d30eb6947bbcc3bc718d5d23cc6ac689683558d7ac23e2884e47bb5 |

The kit includes CLI, SDK, scripts and Packs. The Windows team still needs a compatible Manager, the signed dedicated server and approved combined inventory. No public endpoint, production download or browser deployment was created.
