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
        if let Some(sdk) = sdk::current()? {
            sdk::link(root, &sdk)?;
        }
        println!("Created experience {name}");
        return Ok(());
    }
    let owner = namespace.context("provide --namespace for a package")?;
    crate::namespace(&owner)?;
    let id = format!("{owner}.{name}");
    crate::package_id(&id)?;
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
        match sdk::current().and_then(|s| sdk::link(root, &s.context("no SDK selected")?)) {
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

pub fn starter(name: &str, offline: bool, _non_interactive: bool) -> Result<()> {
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
    fs::write(
        root.join(".gitignore"),
        "/.forma/\n/resources/\n/packages/*/dist/\n",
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
