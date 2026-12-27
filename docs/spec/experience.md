# Experience schema 1

Run commands at the experience root. The CLI reads either forma.toml or experience.toml and refuses ambiguous roots. Init retains experience.toml for compatibility. The provisional UTF-8 TOML format requires integer schema 1 and accepts an optional registry string and optional source and dependency tables. Unknown fields are rejected.

```toml
schema = 1

[dependencies]
"studio.roleplay" = "^1"
"studio.chat" = "=1.0.0"

[sources]
"studio.chat" = "../chat"
"studio.common" = "vendor/studio.common-1.0.0.forma"
```

Dependencies are direct requirements. Sources can bind either a direct or transitive ID to one project directory or canonical archive. Paths are interpreted relative to this directory unless absolute. Prefer relative paths for portability. Every bound manifest must declare the expected ID. Treat the experience configuration as trusted local input.

An optional top-level `registry = "https://packages.example.org/"` selects the default static registry for unbound IDs. The alias `official` expands to the provisional GitHub raw root documented in [registry consumption](../registry.md). Explicit sources still take priority. There is no automatic fallback between the registry and local catalog. Use relative path bindings to mix local projects with registry packages.

Without a registry, the packages/ catalog consists of immediate project directories containing package.toml and immediate .forma files. The manifest determines identity and version. Keep this directory dedicated to valid packages since catalog discovery validates all candidates. Multiple versions can reside in separate subdirectories. A configured path excludes other candidates for that ID.

Optional [registries] maps unique local aliases to static registry roots. Optional [bindings] maps package IDs or namespace segments to aliases. Optional [unlisted] maps each package ID to an inline table containing url and sha256. See [source selection](../registry.md) for precedence and trust rules.

The experience manifest limit is 2 MiB (2,097,152 bytes). Explicit source paths must be nonempty local paths without surrounding whitespace, URL schemes or network shares. Bindings and unlisted digests must remain consistent with locked sources, including during offline operations. Absolute URLs require a nonempty authority.
