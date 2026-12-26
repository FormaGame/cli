# Publishing a Forma package

The publish command targets FormaGame/registry and public GitHub Releases. The implementation has been tested against local mock services. Live GitHub operation and the official registry deployment remain unverified.

## Preview without a GitHub account

From the CLI repository root, substitute your local package directory after building the CLI.

```sh
target/release/forma publish /path/to/package --dry-run --offline --json
```

This validates local files, scans selected content for common credential markers, builds fresh archive and checksum bytes in memory and reports the proposed tag, size and digest. The output says `remote_checks: false`. It leaves dist/ untouched.

Use an explicit directory or run from the package directory or a descendant. Include a nonblank description, a public repository URL of the form https://github.com/OWNER/REPO and a complete SemVer version in package.toml. Prereleases are supported. Build metadata suffixes using + are rejected by this publishing profile. Licenses may be proprietary. Only portable dependency requirements are accepted.

## Check a real package before submitting

1. Confirm your [namespace membership](namespaces.md). Active owners and maintainers can submit. A pending claim grants no permissions.
2. Make sure the package repository is public, writable and has a default branch. You also need a personal fork named registry of FormaGame/registry. The command never creates repositories.
3. Use [GitHub authentication](authentication.md) with `forma login --publish` or a scoped environment credential with the necessary repository and pull request permissions.
4. Run `forma publish --dry-run`. This performs authenticated reads and may refresh public metadata in the cache. It checks ownership, resolvable dependencies, uniqueness, repository access, the fork and existing release assets. It makes no remote writes.
5. Review the selected files, repository and target commit. The release target is the package repository's current default branch commit. The archive comes from local files, which may differ from that commit. Commit and push intended source changes separately if the release tag should describe the same source.

## Public writes

**Running forma publish without --dry-run can make package files public before the registry accepts the submission.** Review the interactive summary and explicitly confirm. Use --yes for an intentional unattended submission. The --json and --non-interactive modes require --yes for writes. Non-interactive mode reads FORMA_GITHUB_TOKEN instead of prompting or opening the OS keyring.

The default tag is vVERSION. Use --monorepo for ID-vVERSION and retain the same flag on retries. The CLI creates a [GitHub Release](https://docs.github.com/en/rest/releases/releases#create-a-release) and uploads ID-VERSION.forma and ID-VERSION.sha256 through the [release asset API](https://docs.github.com/en/rest/releases/assets#upload-a-release-asset). It checks the upload response and rereads the release asset list. Both files must have the expected name, uploaded state, size, SHA-256 digest and canonical GitHub download URL. Verification uses GitHub's reported digest. The installer independently hashes downloaded bytes. Releases with 100 or more listed assets are rejected because the client checks one page.

The client rechecks authorization and version availability against a fresh registry revision. It prepares one package TOML record, preserving previous version entries and their withdrawal flags. The proposed timestamp comes from the release. Trusted acceptance checks remain the registry's responsibility. The client verifies the fork branch and the resulting single-file commit before opening a pull request. An open request is **Pending review**. Only the accepted registry entry establishes **Published** status.

## Status and recovery

```sh
forma publish status example.inventory@1.0.0
```

Status checks the registry first, then looks for the current publisher's pull request. Closed unmerged requests report Rejected. A merged request without a visible registry entry reports that confirmation is pending. A local checkpoint may also be shown when running inside the source project.

If an operation fails, inspect status and restore the original inputs. Refresh expired credentials with the same account. Run `forma publish --resume --dry-run` to preview, then `forma publish --resume` to continue after confirmation. A resume can perform public writes. The client reuses matching assets and checks the existing submission branch before creating missing objects. It never deletes releases, forces branches or overwrites conflicting assets.

| Finding | Action |
|---|---|
| Lost response after creating a release, asset, branch, commit or PR | Retry with --resume. The client reads remote state before retrying writes. |
| Changed local digest, publisher or tag | Restore the original inputs or select a new version for changed content. |
| Missing or replaced release, failed asset or conflicting digest | Inspect GitHub manually. Existing assets are never automatically replaced. |
| Registry main advanced | Recovery can continue if the original package record is unchanged and the branch has only the expected change. Resolve conflicting edits separately. |
| Rejected or concurrently accepted version | Check the review and registry state. A registered version cannot be reused. |

Keep .forma/ local and excluded from version control. Recovery files store the build digest, tag, immutable account ID, release ID when known and last completed stage. The branch name uses a deterministic hash of ID@VERSION. Credentials stay out of recovery files, registry records and lockfiles.

Use the [governance simulator](governance.md) to exercise independent acceptance against fixture artifacts and registry snapshots. Local review decisions are separate from GitHub publication status.

A resumed pending submission must still have both verified release assets, a matching saved release ID when available, a single expected commit since the merge base, the exact proposed metadata and an unchanged branch head. If a check fails, inspect the existing review before retrying.
