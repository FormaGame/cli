# Standalone game integration

## Trusted client registration

The CLI stores trusted standalone client registrations in `framework-1/clients.json` inside the Forma data directory (`%LOCALAPPDATA%\Forma` on Windows, `~/Library/Application Support/Forma` on macOS, `$XDG_DATA_HOME/forma` or `~/.local/share/forma` on Linux, or an explicit absolute `FORMA_DATA_DIR` outside any project).

If there are no registrations, the CLI can discover one engineering client provisioned by a trusted installer under `framework-1/installer/`. This CLI layout uses the SDK inventory schema for `inventory.json`, a fixed packaged game directory `client/` and a receipt `client.json`. The client component must bind the matching platform, architecture, Framework, build ID, executable SHA-256 and receipt SHA-256. The installer must authenticate this metadata independently before writing it to the private application directory. The inventory carries no executable paths. No public installer is assumed.

Use the ordinary registration commands below for other packaged layouts. Explicit registrations take priority, including stale entries. Resolve ambiguity with `forma client use <id>`. A project cannot choose its own executable. A trusted build still requires native Developer Mode, local authorization and a successful protocol handshake.

Pending a production installer, authorized developers can register locally packaged Forma builds directly with `forma client` without hand-editing `clients.json`. The stored schema (`schema: 1`) remains compatible with future automatic installer registration.

| Command | Purpose |
| --- | --- |
| `forma client register <path> --receipt <file> --receipt-sha256 <digest>` | Register a packaged installation directory, bootstrap `Forma.exe`, or inner binary under `Forma/Binaries/<Platform>` |
| `forma client list [--json]` | List all registered clients and verify their live health (`ok`, `missing`, `checksum_mismatch`, etc.) |
| `forma client info [id] [--json]` | Show provenance, protocol capabilities, checksums and remediation for a registered client |
| `forma client use <id>` | Select the active default client when multiple installations are registered |
| `forma client remove <id>` | Atomically remove a registration (including stale or moved installations) |

### Provenance and trust rules

- **Never trust an experience:** neither the client executable nor any receipt may reside inside a Forma experience or package directory. Symlinks and Windows reparse points inside the packaged layout are rejected.
- **Never assume compatibility by filename:** `forma client register <path>` validates the approved Unreal packaged layout (`Forma/Binaries/Win64/Forma-Win64-Shipping.exe` or `Forma/Binaries/Win64/Forma.exe` on Windows), native executable header, host platform, standalone role, contract `1.0.0`, SDK fingerprint `9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5`, and executable SHA-256.
- **Native builds** require an independent receipt. The previous built-in client digests were for a different SDK fingerprint.
- **Independently verified engineering receipts:** for a local build, supply `--receipt <file> --receipt-sha256 <64-hex>` where the digest comes from an independent build record. Supported receipt formats are `FormaGame/forma/Docs/RuntimeInventory.json` and schema-1 client receipts:

```json
{
  "schema": 1,
  "contract": "1.0.0",
  "fingerprint": "9e61eba9e25d79c743fd0e36f8ee3e64a504a254502be7f50c47404893e93bb5",
  "role": "standalone",
  "platform": "windows",
  "build": "shipping",
  "program": "Forma-Win64-Shipping.exe",
  "sha256": "<lowercase SHA-256 of the inner executable>",
  "ipc": [2],
  "source_commit": "<40-hex source revision>",
  "engine": "5.8.4-58902052+++UE5+Release-5.8"
}
```

- **Base IPC 2 by default:** the historical native client (`FormaGame/forma` `08757854380862f5a2c98fd50dee0f594668a987`) implements base IPC 2 (`session.hello`, `session.pending`, `session.ready`, `session.denied`, `session.timeout`, `session.revoked`, `session.failure`, `resource.inspect`, `resource.reload`, `session.stop`). Optional `diagnostics` (`diagnostics.v2.1`) and `diagnostics_sha256` (`6fcc07d8f2fe2e3d369da3150b95b19f043105e7f1f1f47f4fefcafe45d7e50d`) are left unset unless a verified receipt explicitly attests bilateral support.
- **Installer handoff compatibility:** a future production installer can write `framework-1/clients.json` entries using the existing `schema: 1` format (`executable`, `sha256`, `contract`, `fingerprint`, `role`, `build`, `ipc`, and optional `diagnostics`/`diagnostics_sha256`, `id`, `platform`, `provenance`, `source_commit`, `engine`, `install_root`).

### Client selection and lifecycle

Explicit `--client <id-or-path>`, saved `forma config set client`, `FORMA_CLIENT`, and `forma client use <id>` (stored as `default` in `clients.json`) select among registered builds. Passing a packaged installation directory, bootstrap `Forma.exe`, inner binary, or registration ID resolves to the verified inner executable. Without a selection, exactly one healthy registration must exist.

- **Multiple installations:** register both Shipping and Development builds with distinct IDs and switch with `forma client use <id>` or `--client <id>`.
- **Moved installations / stale entries:** `forma client list`, `forma client info`, and `forma doctor` report missing or moved entries and provide exact `forma client remove <id>` / `forma client register <path>` commands. Re-registering with the same `--id` replaces a missing entry cleanly.
- **Changed binary checksums:** rebuilt binaries fail digest verification before launch and prompt re-registration with an updated receipt.
- **Ordinary launch:** `forma run --client <path>` can launch an explicitly selected executable without opening a developer IPC session.

## Rebuilt clients and shutdown

Use the matching engineering receipt and its independently reviewed SHA-256 for each 09D-compatible rebuild. Never reuse the prior digest for a new executable. Register the same path again to retain its ID or use an explicit ID when replacing a moved installation.

```powershell
forma client register "C:\Forma\Windows" --receipt "C:\Evidence\client-shipping.json" --receipt-sha256 $ReviewedDigest
forma client list
forma client use $Id
forma client info
forma doctor
```

Choose the ID from the list. Selecting it clears an older saved client override. An explicit launch argument or FORMA_CLIENT can still override that default. Remove stale registrations with `forma client remove <id>`. This forgets the registration and leaves the binary alone.

The reviewed IPC 2 game closes through a cancellation with the exact menu-exit message. The CLI requires an active authenticated session and confirms process exit code zero within ten seconds. A crash, unannounced disconnect, other cancellation, malformed frame or unverified exit is an error. A normal session stop leaves the game running. A dedicated shutdown reason would avoid depending on the native English message. No wire fields were added.

## Acceptance procedure (Windows)

1. Extract the Windows engineering kit (`forma-framework-1.0.0-win64-internal`) to a fresh folder outside any project under a non-elevated account and verify `checksums.sha256`.
2. Register the packaged standalone game with `forma client register <packaged-dir> --receipt <file> --receipt-sha256 <digest>`. Confirm `forma client info` reports `status: ok`, `IPC: 2 (base)`, and the expected executable SHA-256.
3. Run `forma new my-game --offline` under a directory containing spaces and `ë`. Enter the project and run `forma doctor --json`. Require the exact SDK fingerprint, matching declarations, a verified standalone client (`"status": "pass"`), and a valid lock.
4. Run `forma dev`. Windows launches the inner executable directly with `"-FormaExperience=<absolute path>"` and `"-FormaDev"` and a preconnected private named pipe as the sole inherited handle. Wait for `session.pending` (up to 90s startup, 120s consent window) and approve the project in Forma. Confirm matching nonzero generations and test `/hello`.
5. Test denial (`consent`, `disabled`, `operator`), timeout (120s), and revocation (`disabled`, `folder`, `policy`, `grants`). Retry in a fresh session.
6. Test the `FormaGame/packs` `fixtures/shop` three-resource experience (`demo.hello`, `demo.catalog`, `demo.shop`). Edit `demo.catalog`, verify one reload of `demo.catalog` with native reverse-dependency restart of `demo.shop`, verify syntax errors preserve installed files, and verify a refused reload rolls back disk and `forma.lock`.
7. Exercise Ctrl+C (`session.stop` leaves the game running), client exit, external `forma.lock` edits, and repeated launch.

For an isolated Windows transport check without the Unreal game, run `cargo test --locked --test windows_pipe -- --required "C:\path\to\verified\sdk\1.0.0"` as a standard user. This registers a test executable via `forma client register` and launches it twice over the actual private inherited pipe. Real Unreal readiness, consent UI, and gameplay execution still require testing against the packaged Windows game.
