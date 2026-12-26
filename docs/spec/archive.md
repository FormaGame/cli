# Provisional local archive profile

dist/ID-VERSION.forma is a ZIP with stored regular files ordered by relative ASCII path, mode 0644, DOS timestamp 1980-01-01 00:00:00 and no directory entries. Preserve file bytes including manifest comments and line endings. The locked writer and [archive digest test](../../tests/local.rs) define the current byte encoding. The sibling .sha256 file contains lowercase SHA-256 of the finished archive, two spaces, archive basename and LF.

Use forward slashes between nonempty printable ASCII components up to 255 bytes each and 512 bytes total. Reject dot prefixes, trailing spaces or periods, Windows device names and Windows-forbidden punctuation. Reject links, duplicate or case-colliding files and file/directory conflicts. Limit the manifest to 256 KiB, total payload to 64 MiB and entries to 4096 including package.toml. Inspection allows 5 MiB additional ZIP overhead and requires exact reproduction of the input. Other valid ZIP encodings can fail this check.

Build skips hidden paths, dist, target, node_modules, forma.lock, common credential files, native binaries, shell scripts and previous package outputs. See the exact exclusions in src/manifest.rs. Review selected contents before distribution. Output files are individually replaced. If interrupted, rebuild and verify both files.

## Provisional role archives

`forma build PATH --split` writes the existing full archive plus ID-VERSION-client.forma and ID-VERSION-server.forma. Each has a separate SHA-256 sidecar. The command validates both projections before writing. The full build preserves the original manifest. The projected manifests carry top-level artifact_role, a minimal package header, runtime and capabilities, dependency requirements, role-specific scripts and an exact file list. Source comments and optional descriptive metadata stay in the full archive.

Client and server each receive their own declared scripts and assets plus shared entries. Unlisted files, including server configuration, remain out of both projections. Inspection reconstructs the projection and requires canonical contents. Public publishing and static registry installation require full archives. Review all source files for secrets and verify shared content is suitable for players. Credential marker detection is a heuristic. Confirm this format with the Unreal team before use.
