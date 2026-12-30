# Standalone game integration

## Installer handoff for 06

The CLI reads installer-owned `framework-1/clients.json` in the Forma data directory. Defaults are `%LOCALAPPDATA%\Forma` on Windows, `~/Library/Application Support/Forma` on Mac, and `$XDG_DATA_HOME/forma` or `~/.local/share/forma` on Linux. A test profile can set an absolute `FORMA_DATA_DIR` outside any project. The installer must protect this directory, validate its build provenance and record each supported inner executable. The metadata format below is local to the CLI pending installer integration. Never copy it from a game project or ask players to author it.

```json
{
  "schema": 1,
  "clients": [{
    "executable": "C:\\Forma\\Forma\\Binaries\\Win64\\Forma.exe",
    "sha256": "<lowercase SHA-256 of this exact inner executable>",
    "contract": "1.0.0",
    "fingerprint": "ad046f15d70cdcfa1028c1be59e0c8ca17897354c8ab6a79292c47a3414921cc",
    "role": "standalone",
    "build": "development",
    "ipc": [2]
  }]
}
```

List only verified implementations. The reviewed game source at `13f7f5adffac074961407f5c6e1a9e76da0619dd` implements the prior IPC 1 envelope. It cannot serve as evidence for this IPC 2 example. A shipping entry requires separate native approval, supported developer operation and the inner `Forma-Win64-Shipping.exe`. No multiplayer client or host is eligible. Optional `diagnostics` and `diagnostics_sha256` must match the mutually deployed SDK 02 profile and schema. Leave both absent for base IPC 2.

Explicit `--client`, saved `forma config set client`, then `FORMA_CLIENT` select among trusted builds. Without a selection exactly one entry must exist. The Windows bootstrap path selects a verified inner image. No selection can grant native access. An ordinary `forma run` can launch an explicitly selected executable without developer control.

## Acceptance procedure

1. Extract the CLI kit in a fresh folder and use a non-elevated account. Check the inner binary digest against the reviewed build record. Run `forma new my-game` under a directory containing spaces and ë. Enter the project and run `forma doctor --json`. Require the exact SDK fingerprint, matching declarations, a verified standalone client and valid lock. A warning about a missing profile blocks this check.
2. Run `forma dev`. Windows passes the absolute experience argument and `-FormaDev` separately, with a preconnected private pipe as the sole inherited handle. The CLI checks the image and child token. The client must validate the launcher and clear inheritance before spawning children. Confirm that no grandchildren inherit the stream.
3. Test denial, expiry and revocation in the native UI. Retry by launching a fresh session. Confirm the digest of the exact lock bytes. Require a matching nonzero generation and checksum for every resource before testing `/hello`.
4. Change the greeting with an editor that replaces files on save. Expect one reload of the changed root and its native reverse dependency closure. Verify a syntax error preserves the installed files and a refused reload restores the journal. Independent changed roots require a fresh launch. An uncertain response requires checking client state before relaunch.
5. Exercise Ctrl+C, client exit, stale lock and repeated launch. Stopping ends developer control and leaves the game running. On Mac use `forma dev --watch-only` and manually issue `/dev resources reload demo.hello` in a compatible development client after disk refresh.

For an isolated Windows transport check run `cargo test --locked --test windows_pipe -- --required "C:\path to verified SDK extraction"` as a standard user. This launches a test executable twice through the actual private pipe. Game readiness, permission handling and lifecycle cleanup still require a real native peer.
