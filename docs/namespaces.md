# Namespace ownership and claims

Local creation accepts reserved namespaces for development. Only an accepted registry ownership record establishes publisher access. The CLI compares GitHub account IDs, so display name changes do not transfer ownership.

## Inspect access

```sh
forma namespace info example
forma namespace members example
forma namespace list
forma namespace permissions example.inventory
```

Info and members read the same public record. They can use cached metadata with --offline. List and whoami match the authenticated user against records named in namespaces.toml. Permissions accepts a namespace or a full package ID and checks the current registry record online.

| Membership | Publisher check for an active namespace |
|---|---|
| Owner | Allowed |
| Maintainer | Allowed |
| Contributor | Denied |
| No membership | Denied |

Suspended namespaces deny everyone. A denied check exits unsuccessfully. A successful check is advisory. The registry must independently repeat authorization using trusted state.

## Request ownership

Sign in using the [authentication guide](authentication.md). First preview a valid, available namespace.

```sh
forma namespace claim example --dry-run
```

The preview checks live registry policy and availability, then prints the proposed owner record. It can refresh public metadata in the local cache. It creates no branches, commits or pull requests. The built-in names forma and formagame and any additional registry reservations are unavailable. Only a missing record reported by HTTP 404 is considered available.

The following commands request public repository write access and submit a real claim when run against a configured service. They require an existing personal GitHub fork named registry of FormaGame/registry. The CLI never creates a repository.

```sh
forma login --claims --registry official
forma namespace claim example --registry official
```

The client checks that main is the upstream default branch, reads registry policy and availability at its commit SHA, then verifies fork ownership and parent repository ID. It [creates a fresh branch](https://docs.github.com/en/rest/git/refs#create-a-reference) from that commit, [adds one namespace file](https://docs.github.com/en/rest/repos/contents#create-or-update-file-contents) and [opens a pull request](https://docs.github.com/en/rest/pulls/pulls#create-a-pull-request) targeting upstream main. The generated branch is forma-claim-ID followed by a hyphen and the first 12 commit characters. Existing branches and records are never overwritten.

A pull request means pending review. Wait for acceptance and verify access again. If submission stops after creating the branch, inspect that branch and any existing pull request before retrying. The [local governance simulator](governance.md) exercises validation, invitations, removal and transfers with fixture accounts. See [publishing](publishing.md) after acceptance.
