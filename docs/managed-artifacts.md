# Signed storage and marketplace walkthrough

This local Phase G prototype uses six approved studio archives, a filesystem object store and one free client listing. It has no payment provider, external mirror or hosted service. The mock accepts synthetic tokens only. Run `cargo test --locked --offline --test api` to exercise the full workflow locally.

## Store approved client archives

The [test harness](../tests/api.rs) generates the package sources, signs all six archives with a temporary key and starts a loopback service with either empty or seeded storage. It also tests restarting with the same objects.

For an equivalent running mock, set `FORMA_API_ORIGIN` to its loopback URL and `FORMA_API_TRUST_DIR` to an absolute directory you control. Provide an independently trusted raw 32-byte Ed25519 public key in `<namespace>.pub` for each publisher, including dependencies. Keep this directory outside downloaded packages. Missing or mismatched keys block uploads and installs.

For example, from a directory with approved base and game builds, the owner can upload the client archives.

```sh
export FORMA_API_ORIGIN FORMA_API_TRUST_DIR
export FORMA_API_TOKEN=forma_mock_alice
forma api upload base/dist/studio.base-1.0.0-client.forma --registry "$FORMA_API_ORIGIN"
forma api upload game/dist/studio.game-1.0.0-client.forma --registry "$FORMA_API_ORIGIN"
```

The service checks the approved size and SHA-256 independently on writes and reads. It stages each object and creates a link named by the digest without replacing an existing file. Retrying identical bytes succeeds. Missing objects fail on download. Corruption or replacement fails closed. For recovery, restore trusted copies into a fresh store. Uploading does not register versions, grant rights or mirror external content. Third-party hosting alone cannot ensure permanent availability.

## Acquire a client entitlement

The mock account eve starts outside studio. Review the listing returned by `marketplace info` before accepting its terms. Acquisition is free, repeatable and scoped to the authenticated account.

```sh
export FORMA_API_TOKEN=forma_mock_eve
lab=$(mktemp -d)
forma api marketplace search games --registry "$FORMA_API_ORIGIN"
forma api marketplace info studio.game --registry "$FORMA_API_ORIGIN"
forma api marketplace acquire studio.game --accept-license fixture-v1 --registry "$FORMA_API_ORIGIN"
forma api marketplace library --registry "$FORMA_API_ORIGIN"
forma api marketplace install studio.game "$lab/player" --registry "$FORMA_API_ORIGIN"
forma api marketplace install studio.game "$lab/replay" --locked "$lab/player/forma.lock" --registry "$FORMA_API_ORIGIN"
forma api marketplace release studio.game --registry "$FORMA_API_ORIGIN"
unset FORMA_API_TOKEN FORMA_API_ORIGIN
```

Marketplace installation resolves only the client graph within the listing's included package IDs. The grant lets eve download studio.game and studio.base client archives through the API. Organization membership, server access and full access remain unchanged. Releasing the entitlement removes that grant for future requests. It cannot erase installed copies or revoke access separately provided by membership. Stop the service with Ctrl+C when finished.

## Sign and verify locally

These commands are independent of the mock service. Use disposable test keys outside the package directory. Keep signing.key private. Share the public key through a trusted channel.

```sh
work=$(mktemp -d)
(cd "$work" && forma new game --namespace example && forma build game)
cp "$work/game/dist/example.game-1.0.0.forma" "$work/game.forma"
forma keygen "$work/keys"
forma sign "$work/game.forma" --key "$work/keys/signing.key"
forma verify "$work/game.forma" --public-key "$work/keys/signing.pub"
```

Key generation creates a new directory containing a PKCS#8 Ed25519 private key and a raw 32-byte public key. On Unix, signing rejects private keys readable by a group or others. The signer checks the canonical archive and runs the distribution credential scan. It refuses to replace an existing .forma.sig. Verification defaults to the adjacent sidecar. The supplied public key must be independently trusted.

### Signature profile

The signed message contains six UTF-8 lines, each terminated by LF, in this order.

1. Literal `forma.artifact.v1`
2. Package ID
3. Exact version
4. Role of full, client or server
5. Decimal byte count
6. Lowercase hexadecimal SHA-256 of the entire archive

The detached JSON contains integer schema 1, algorithm Ed25519, key_id as the lowercase SHA-256 of the raw public key and signature as standard padded Base64. The key ID identifies the configured key. A signature alone cannot authorize an upload.

The private API installer requires a valid signature for every archive, including dependencies and locked replays. A signature authenticates artifact contents. It does not establish gameplay safety, rights to redistribute or a current entitlement. The public GitHub release and static registry flows retain their previous checksum contract. Production trust provisioning, key rotation and revocation remain open decisions.

### Local v1 routes

| Method | Path relative to /v1/ |
|---|---|
| GET | signatures/ID/VERSION/ROLE |
| PUT, GET | artifacts/ID/VERSION/ROLE |
| GET | marketplace, marketplace/ID, marketplace/library |
| POST | marketplace/ID/acquire/LICENSE |
| DELETE | marketplace/ID |
