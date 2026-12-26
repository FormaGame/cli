# Local registry governance

Phase F simulates a trusted registry reviewer using a private copy of a registry snapshot. It uses no GitHub credentials and never calls the URLs in a submission. Approval only updates the sandbox. It does not merge a pull request, upload an asset or affect live publication status.

**Use invented IDs only.** The caller supplies `--actor` as a stand-in for a verified GitHub account ID. Anyone with access to the sandbox can impersonate an account or edit local history. Keep the sandbox and reviewer list separate from untrusted candidate files. A deployed service would need to supply authenticated event identities, pin trusted validation code and registry state, and enforce review on the exact revision being merged.

## Review a local release

Run `cargo test --locked --offline --test governance` for a complete review using temporary inputs. For a manual review, set SOURCE to a package project, SNAPSHOT to a trusted registry export and RECORD to the proposed package record. This example assumes the snapshot names 12345678 as owner of example and 90 as an independent reviewer.

```sh
lab=$(mktemp -d)
box="$lab/review"
forma build "$SOURCE"
forma governance init "$SNAPSHOT" --sandbox "$box" --reviewer 90 --artifacts "$SOURCE/dist"
forma governance export "$lab/candidate" --sandbox "$box"
mkdir -p "$lab/candidate/packages/example"
cp "$RECORD" "$lab/candidate/packages/example/inventory.toml"
forma governance validate "$lab/candidate" --sandbox "$box" --actor 12345678
forma governance submit "$lab/candidate" --sandbox "$box" --actor 12345678
forma governance list --sandbox "$box"
forma governance show 1 --sandbox "$box"
forma governance approve 1 --sandbox "$box" --actor 90
forma governance export "$lab/accepted" --sandbox "$box"
```

Use a plain UTF-8 snapshot without a Git checkout directory. Initialization and export require new directories. Repeat `--reviewer` to allow multiple reviewers. Export the current accepted snapshot before preparing another complete candidate. Only one package record or one new namespace record may differ. For a claim, add a new [namespace record](spec/namespace.md) and submit as its owner. The validator ignores regular Finder .DS_Store files and rejects links, deletions, executable file modes on Unix, case collisions and unrelated edits. Snapshots are limited to 8,192 entries and 16 MiB of text.

Validation alone creates no review. Submission stores the proposed change and original record. Inspect both with `show`, including publisher, repository, requested capabilities, dependencies and historical versions. To decline an open review, use `forma governance reject 1 --actor 90 --reason "Missing migration notes" --sandbox "$box"`. A decision is final. For a stale proposal, reject it and submit again against a fresh export.

Approval requires an independent allowlisted reviewer. It checks the original record, current permissions and proposed transition again under a local lock. Successful approval regenerates search and namespace indexes and atomically replaces the sandbox state, including the decision. A failed check leaves the proposal open. Keep the state file and its lock together. The JSON history is limited to 64 MiB.

## Artifact and dependency checks

The validator reads ID-VERSION.forma from the configured fixture directory. A loopback HTTP root can stand in for this directory during mock tests. Requests have size and time limits and redirects must stay on that origin. Use `--offline` with a local directory. Claims and administrative proposals require no artifacts.

The validator checks the canonical GitHub release URL, size, SHA-256, archive layout, executable indicators, manifest and publisher. It reconstructs the expected metadata using the inspected package and accepted history, then resolves dependencies against accepted records. The submitted release timestamp is format-checked and has no independent release service attestation in this simulation. Validation never runs package code. Reviewers still need to inspect the actual content and assess whether the requested capabilities are appropriate.

## Withdraw, restore and deprecate

Continue the example in order. The numbers assume no other proposals.

```sh
forma yank example.inventory@1.0.0 --sandbox "$box" --actor 12345678
forma governance approve 2 --sandbox "$box" --actor 90
forma unyank example.inventory@1.0.0 --sandbox "$box" --actor 12345678
forma governance approve 3 --sandbox "$box" --actor 90
forma deprecate example.vehicles.sports --replacement example.inventory --sandbox "$box" --actor 12345678
forma governance approve 4 --sandbox "$box" --actor 90
```

Only owners can deprecate. A suggested replacement must be a distinct active package. Deprecation warns without redirecting dependencies. Owners can withdraw or restore a version. Enable `--maintainer-yanks` at initialization to extend both operations to maintainers. Withdrawal preserves the version, checksum and artifact location permanently. See [lockfile policy](spec/lockfile.md) for exact pin reuse.

## Manage membership and transfer ownership

```sh
forma namespace invite example 42 --role maintainer --sandbox "$box" --actor 12345678
forma governance accept 5 --sandbox "$box" --actor 42
forma governance approve 5 --sandbox "$box" --actor 90
forma namespace remove example 42 --sandbox "$box" --actor 12345678
forma governance approve 6 --sandbox "$box" --actor 90
forma namespace transfer example 42 --sandbox "$box" --actor 12345678
forma governance accept 7 --sandbox "$box" --actor 42
forma governance approve 7 --sandbox "$box" --actor 90
forma governance list --sandbox "$box"
```

Only the current active owner can request these changes. Invitations default to contributor. Contributors cannot publish. Invitations and transfers require explicit acceptance from the named recipient before an independent reviewer can approve. Transfers remove the recipient's previous role and leave the former owner without membership. Other members retain their roles. An owner cannot be removed through a membership request.
