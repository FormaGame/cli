# Local Forma API and private packages

The dedicated v1 API runs on IPv4 loopback. Its catalog contains two private studio packages. By default the mock seeds a temporary [managed object store](managed-artifacts.md) with the six signed fixture archives. Every request checks a synthetic bearer token. Package access follows membership and client entitlements. Restarting resets sessions, organizations and entitlements.

## Run the mock tests

Run `cargo test --locked --offline --test api` with Python 3.9 or newer. The [test harness](../tests/api.rs) builds and signs six archives, configures a temporary trust directory, starts the loopback server and shuts it down after each test.

The commands below illustrate the requests for an equivalent running mock. Set `FORMA_API_ORIGIN` to its loopback URL and `FORMA_API_TRUST_DIR` to the absolute path of an independently trusted directory containing the publisher's raw 32-byte Ed25519 key in `studio.pub`.

```sh
export FORMA_API_ORIGIN FORMA_API_TRUST_DIR
export FORMA_API_TOKEN=forma_mock_bob
lab=$(mktemp -d)
forma api status --registry "$FORMA_API_ORIGIN"
forma api search --registry "$FORMA_API_ORIGIN"
forma api info studio.game --role client --registry "$FORMA_API_ORIGIN"
forma api install studio.game "$lab/player" --role client --registry "$FORMA_API_ORIGIN"
forma api install studio.game "$lab/replay" --role client --locked "$lab/player/forma.lock" --registry "$FORMA_API_ORIGIN"
```

Both installs should include studio.game and studio.base. Look under resources in the destination. A reader can request only client artifacts. Attempting the same install with --role server or full should fail.

## Authentication

The API accepts only an explicit http://127.0.0.1:PORT origin and synthetic forma_mock_ tokens. Use the endpoint printed by your own mock. Never supply a real credential. The token is bound to FORMA_API_ORIGIN when supplied through the environment. An environment token takes precedence over stored credentials.

For optional OS storage, unset FORMA_API_TOKEN and pipe the synthetic token on standard input to `forma api login --registry "$FORMA_API_ORIGIN"`. The CLI checks the account with GET /v1/me before saving the token in the system keychain under a separate Forma service and origin. The GitHub device flow and GitHub tokens are independent. The tests use an in-memory credential store.

Use `forma api logout` with the same registry option to clear the saved credential locally. Use `forma api revoke` to invalidate the current token at the mock service. Unset any environment override separately. Provisioning, account recovery and production session issuance are outside this mock.

## Organizations

| Account | Initial access to studio |
|---|---|
| alice | Owner can manage membership and download every role |
| bob | Reader can discover packages and download client builds |
| eve | No membership or visibility |

Continue in the same shell to test granting and removing access. The account ID comes from the bearer token. The invite grants no access until the intended recipient accepts.

```sh
export FORMA_API_TOKEN=forma_mock_alice
forma api org invite studio eve --role developer --registry "$FORMA_API_ORIGIN"
export FORMA_API_TOKEN=forma_mock_eve
forma api org accept studio --registry "$FORMA_API_ORIGIN"
forma api org list --registry "$FORMA_API_ORIGIN"
forma api install studio.game "$lab/server" --role server --registry "$FORMA_API_ORIGIN"
export FORMA_API_TOKEN=forma_mock_alice
forma api org members studio --registry "$FORMA_API_ORIGIN"
forma api org remove studio eve --registry "$FORMA_API_ORIGIN"
unset FORMA_API_TOKEN FORMA_API_ORIGIN
```

A developer may download all roles. Only an owner may invite or remove members. Removal also cancels pending invitations. The owner cannot remove themselves. Use `forma api org create NAME` with the registry option to create an empty organization owned by the caller. The fixed fixture catalog remains under studio. Stop the service with Ctrl+C when finished.

## API and install contract

All routes are relative to /v1/. The service returns JSON except for artifact bytes. Access denial to a private package returns 404, an invalid token returns 401 and a denied membership action returns 403. Search omits inaccessible packages.

| Method | Route |
|---|---|
| GET | me, orgs, orgs/ORG/members |
| POST | revoke, orgs/ORG, orgs/ORG/invites/ACCOUNT/ROLE, orgs/ORG/accept |
| DELETE | orgs/ORG/members/ACCOUNT |
| GET | packages, packages/ID/ROLE, artifacts/ID/VERSION/ROLE |

The first ID segment names the owning organization. Each role-specific record gives schema, ID, organization, visibility, role, kind and a map of versions with SHA-256, size, dependencies and withdrawal status. The client constructs artifact paths on the configured origin. Redirects, public fallback, shared caching and offline access are disabled. The service checks permissions on metadata and downloads independently.

Install accepts ID or ID@REQUIREMENT and requires a new destination. Resolution uses the same API and role for every dependency. Archives must pass Ed25519 verification and match the selected digest, length, package identity, type, version, role and dependencies. The CLI stages the graph and forma.lock together before renaming the directory. A locked replay requires the same origin, role, roots and pins. A restarted mock can use a different port and will then fail the previous lock check.

Protect installed files and lockfiles as private data. Revocation prevents new requests and cannot erase an existing copy. This workflow is isolated from the public experience installer and publishing commands. The [owner upload endpoint](managed-artifacts.md) accepts only approved fixtures. There is no hosted registry or real account service.
