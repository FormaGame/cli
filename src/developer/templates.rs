use super::sdk;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

const HELLO: &str = r#"local result = Forma.Commands.Register("hello", {
    description = "Say hello",
    execute = function(ctx)
        return {success = true, code = "ok", message = "Hello from Forma!", data = {resource = ctx.resource}}
    end
})
if not result.success then error(result.message) end
"#;

#[derive(clap::ValueEnum, Clone, Copy, PartialEq)]
pub enum Template {
    /// SDK hello experience with the /hello command
    Minimal,
    /// Hello experience plus the SDK two-player resource
    Multiplayer,
    /// Hello experience plus the SDK Greybox deployment recipe
    Greybox,
    /// Local WebUI example, optionally a standalone package with --namespace
    #[value(alias = "web-ui")]
    Webui,
    #[value(alias = "lua", alias = "package")]
    Resource,
    Bundle,
    Command,
    Lifecycle,
    Experience,
}
pub fn create(name: String, namespace: Option<String>, template: Template) -> Result<()> {
    let root = Path::new(&name);
    if template == Template::Experience {
        ensure!(namespace.is_none(), "experiences do not take a namespace");
        crate::namespace(&name)?;
        fs::create_dir(root)?;
        fs::write(
            root.join("experience.toml"),
            "schema = 1\n\n[dependencies]\n\n[sources]\n",
        )?;
        fs::write(root.join(".gitignore"), "/.forma/\n/resources/\n")?;
        if let Some(sdk) = sdk::local_sdk()? {
            sdk::link(root, &sdk)?;
        }
        println!("Created experience {name}");
        return Ok(());
    }
    let owner = namespace.context("provide --namespace for a package")?;
    crate::namespace(&owner)?;
    let id = format!("{owner}.{name}");
    crate::package_id(&id)?;
    if template == Template::Webui {
        let stage = tempfile::tempdir_in(".")?;
        let panel = stage.path().join(&name);
        webui(&panel, &id)?;
        if let Some(sdk) = sdk::local_sdk()? {
            sdk::link(&panel, &sdk)?;
        }
        ensure!(
            !root.try_exists()? && !root.is_symlink(),
            "project already exists"
        );
        fs::rename(panel, root)?;
        println!("Created {id}");
        return Ok(());
    }
    let bundle = template == Template::Bundle;
    let kind = if bundle { "bundle" } else { "resource" };
    fs::create_dir(root)?;
    fs::create_dir(root.join("dist"))?;
    fs::write(root.join(".gitignore"), "/dist/\n/.forma/\n")?;
    fs::write(
        root.join("README.md"),
        format!("# {name}\n\nRun `forma check` and `forma build` from this directory.\n"),
    )?;
    let mut manifest = format!(
        "schema = 1\n\n[package]\nid = \"{id}\"\nname = \"{name}\"\nversion = \"1.0.0\"\ntype = \"{kind}\"\n\n"
    );
    if !bundle {
        manifest.push_str("runtime = \"^1.0.0\"\n");
        manifest.push_str(match template {
            Template::Command => "capabilities = [\"commands\"]\n",
            Template::Lifecycle => "capabilities = [\"resources\", \"log\"]\n",
            _ => "capabilities = [\"log\"]\n",
        });
        fs::create_dir(root.join("client"))?;
        fs::create_dir(root.join("shared"))?;
        fs::write(
            root.join("shared/config.lua"),
            "-- Shared initialization runs before client scripts.\n",
        )?;
        let script = match template {
            Template::Command => HELLO,
            Template::Lifecycle => {
                r#"assert(Forma.Resources.OnStart(function() Forma.Log.Info("Started") end).success)
assert(Forma.Resources.OnStop(function() Forma.Log.Info("Stopped") end).success)
"#
            }
            _ => "Forma.Log.Info(\"Resource loaded\")\n",
        };
        fs::write(root.join("client/main.lua"), script)?;
        fs::write(
            root.join(".luarc.json"),
            "{\n  \"runtime.version\": \"Lua 5.4\",\n  \"workspace.library\": [\".forma/forma.lua\"]\n}\n",
        )?;
        match sdk::local_sdk().and_then(|s| sdk::link(root, &s.context("no SDK selected")?)) {
            Ok(()) => (),
            Err(e) => eprintln!("LuaLS: {e}. Run forma sdk install"),
        }
        manifest.push_str("[scripts]\nshared = [\"shared/config.lua\"]\nclient = [\"client/main.lua\"]\n\n[files]\ninclude = [\"client/**\", \"server/**\", \"shared/**\", \"ui/**\", \"README.md\", \"LICENSE\"]\nexclude = [\"tests/**\", \"**/*.tmp\"]\n\n");
    }
    manifest.push_str("[dependencies]\n");
    fs::write(root.join("package.toml"), manifest)?;
    println!("Created {id}");
    Ok(())
}

pub fn starter(name: &str, offline: bool, template: Template) -> Result<()> {
    crate::namespace(name)?;
    let dest = Path::new(name);
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "project already exists"
    );
    let sdk = sdk::required(offline)?;
    let stage = tempfile::Builder::new()
        .prefix(".forma-new-")
        .tempdir_in(".")?;
    let root = stage.path();
    let hello = root.join("packages/hello");
    fs::create_dir_all(hello.join("client"))?;
    for (n, pin) in [
        (
            "experience.toml",
            "7003cd55ee8e9d495b97fecadca23c714f0a27a7f9f4a3c79a55d751a4d9052b",
        ),
        (
            "packages/hello/package.toml",
            "309a34d2d46c551bbb8146c5164e7bb67c005303cd8ba2aaeb2122d2732e5cb6",
        ),
        (
            "packages/hello/client/main.lua",
            "9dde619a4b5b15c28977265d720b04a32642b7e06c87cd6468c0f4181cac53cd",
        ),
    ] {
        let bytes = sdk::archive::file(&sdk.root, &format!("examples/first-project/{n}"))?;
        ensure!(
            crate::cache::digest(&bytes) == pin,
            "starter {n} differs from reviewed SDK"
        );
        fs::write(root.join(n), bytes)?;
    }
    let mut manifest =
        fs::read_to_string(root.join("experience.toml"))?.parse::<toml_edit::DocumentMut>()?;
    let mut bind = |id: &str, path: &str| {
        manifest["dependencies"][id] = toml_edit::value("=1.0.0");
        manifest["sources"][id] = toml_edit::value(path);
    };
    match template {
        Template::Greybox => {
            let recipe = sdk::archive::file(&sdk.root, "fixtures/server/deployment/greybox.json")?;
            ensure!(
                crate::cache::digest(&recipe)
                    == "86193932634afe89b4ab9123c0503f88530e91aa8fa8308c399fed6955ca1627",
                "Unreviewed Greybox recipe"
            );
            fs::write(root.join("greybox.json"), recipe)?;
        }
        Template::Multiplayer => {
            let echo = root.join("packages/echo");
            for (name, pin) in [
                (
                    "client/main.lua",
                    "294cda2a1b7fdb9a7026c43d599ba914288b68f74748624292e7c4be89a48236",
                ),
                (
                    "package.toml",
                    "11cefebe008367b2720afafadd021235fc81dd60658bd594eb7a4bb8c39aba5f",
                ),
                (
                    "server/main.lua",
                    "ce0e7b0c1527c48e6776664c8511e1cac87d0c6f16c96785e477a7b2c1f8bb96",
                ),
                (
                    "shared/topic.lua",
                    "4873afb5e4444ca8fe7dafbbbc0ed8c9baead75207439f8530aacee7feabff62",
                ),
            ] {
                let bytes = sdk::archive::file(
                    &sdk.root,
                    &format!("fixtures/server/two-player/experience/packages/echo/{name}"),
                )?;
                ensure!(
                    crate::cache::digest(&bytes) == pin,
                    "Unreviewed SDK echo resource"
                );
                let path = echo.join(name);
                fs::create_dir_all(path.parent().unwrap())?;
                fs::write(path, bytes)?;
            }
            bind("demo.echo", "packages/echo");
        }
        Template::Webui => {
            webui(&root.join("packages/panel"), "demo.panel")?;
            bind("demo.panel", "packages/panel");
        }
        _ => {}
    }
    fs::write(root.join("experience.toml"), manifest.to_string())?;
    fs::write(
        root.join(".gitignore"),
        "/.forma/\n/resources/\n/dist/\n/packages/*/dist/\n",
    )?;
    fs::write(
        root.join("README.md"),
        format!(
            "# {name}\n\nRun `forma dev` and enter `/hello` in a Forma Development world. Edit `packages/hello/client/main.lua`, then wait for the reload acknowledgement. For manual sessions use `/dev resources reload demo.hello` after disk refresh. The CLI manages `resources/`. Install a LuaLS extension for autocomplete.\n"
        ),
    )?;
    sdk::link(root, &sdk)?;
    // Use the standard installer in a child so the process working directory
    // and the user's project remain untouched if resolution fails.
    let status = std::process::Command::new(std::env::current_exe()?)
        .current_dir(root)
        .args(["install", "--offline"])
        .status()?;
    ensure!(status.success(), "starter dependency installation failed");
    ensure!(
        std::process::Command::new(std::env::current_exe()?)
            .current_dir(root)
            .args(["install", "--frozen"])
            .status()?
            .success(),
        "starter lock verification failed"
    );
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "project already exists"
    );
    fs::rename(root, dest)?;
    println!(
        "Created {name} with demo.hello, managed dependencies and LuaLS settings.\n\n  cd {name}\n  forma dev\n\nIn Forma, enter /hello"
    );
    Ok(())
}

fn webui(root: &Path, id: &str) -> Result<()> {
    fs::create_dir(root)?;
    fs::create_dir(root.join("client"))?;
    fs::create_dir(root.join("ui"))?;
    fs::write(
        root.join("package.toml"),
        format!(
            r#"schema = 1
[package]
id = "{id}"
name = "Welcome panel"
version = "1.0.0"
type = "resource"
runtime = "^1.0.0"
capabilities = ["webui.create", "resources"]
[scripts]
client = ["client/main.lua"]
[files]
include = ["client/**", "ui/**"]
"#
        ),
    )?;
    fs::write(
        root.join("client/main.lua"),
        r#"local created = Forma.WebUI.Create("ui/index.html")
assert(created.success, created.message)
local panel = created.data
assert(Forma.Resources.OnStop(function()
    Forma.WebUI.Destroy(panel)
end).success)
assert(Forma.WebUI.Open(panel, true).success)
"#,
    )?;
    fs::write(
        root.join("ui/index.html"),
        "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Forma</title><main>Welcome to Forma!</main></html>\n",
    )?;
    Ok(())
}
