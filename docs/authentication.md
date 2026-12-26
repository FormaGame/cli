# GitHub authentication

Public publishing and namespace claims use GitHub. The [local private API](private-registries.md) has a separate Forma identity and credential store. Building, inspecting and installing public packages still work without signing in. Publisher identity and namespace authorization are separate checks.

## Interactive sign-in

Set `FORMA_GITHUB_CLIENT_ID` to the public client ID of a trusted GitHub OAuth app with device flow enabled. This repository includes no registered app or client secret. Review the app and requested scopes before granting access. The CLI implements [GitHub device authorization](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#device-flow) through the Rust oauth2 library.

```sh
forma login
forma auth status
forma whoami
```

Open the GitHub URL displayed by the CLI and enter the temporary code. The CLI waits for approval, validates the token against the authenticated GitHub user endpoint, then saves it. A failed login leaves the previous credential in place. Login requests no explicit repository scope by default. Use `forma login --claims` for a [namespace claim](namespaces.md) or its alias `forma login --publish` for [publication](publishing.md). Both request the broader public_repo scope for public repository writes.

Status verifies GitHub access online. Whoami also consults the selected registry's namespace index, so it requires a working registry. If GitHub reports an expired or revoked token, run login again. There is no background token refresh.

## Storage and logout

Selection order is the explicit --registry flag, the current experience.toml registry and then official. The keyring service is dev.formagame.cli.github. Its account key is the SHA-256 of the normalized registry root. Changing roots selects another credential. The CLI uses macOS Keychain, Windows Credential Manager or Linux Secret Service through the keyring crate. Linux needs a running Secret Service and D-Bus development libraries to build. There is no plaintext fallback.

Run `forma logout` for the same registry to remove the local entry. This works offline. Logout does not revoke access at GitHub or unset credentials provided by the calling process.

## Non-interactive use

Inject `FORMA_GITHUB_TOKEN` from the CI secret store and run `forma login --non-interactive`. An absent token fails without prompting or reading the keyring. This mode validates the supplied token and leaves it in the environment only. Supply it again to each process that needs it. An environment token takes priority over keyring credentials and device login. Unset it before switching back to interactive login.

The environment token defaults to official. For another root, set `FORMA_GITHUB_REGISTRY` to the same URL as --registry. A scope mismatch fails before authentication. Bearer tokens are sent only to api.github.com and, for binary release uploads, uploads.github.com. Registry and artifact requests never receive them. GitHub authentication requests reject redirects. Mock endpoint substitution exists only in unit tests.
