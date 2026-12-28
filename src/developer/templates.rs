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

pub fn starter(name: &str, offline: bool, non_interactive: bool) -> Result<()> {
    use std::io::{self, IsTerminal, Write};
    crate::namespace(name)?;
    let dest = Path::new(name);
    ensure!(
        !dest.try_exists()? && !dest.is_symlink(),
        "project already exists"
    );
    let sdk = match sdk::current()? {
        Some(s) if s.stable() => s,
        _ => {
            ensure!(
                !non_interactive && io::stdin().is_terminal() && io::stderr().is_terminal(),
                "run forma sdk install to select a stable SDK first"
            );
            eprint!("Install the compatible stable Forma SDK? [y/N] ");
            io::stderr().flush()?;
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            ensure!(
                matches!(line.trim().to_lowercase().as_str(), "y" | "yes"),
                "run forma sdk install before creating a starter"
            );
            sdk::install_stable(offline)?
        }
    };
    let stage = tempfile::Builder::new()
        .prefix(".forma-new-")
        .tempdir_in(".")?;
    let root = stage.path();
    let hello = root.join("packages/hello");
    fs::create_dir_all(hello.join("client"))?;
    fs::write(hello.join("client/main.lua"), HELLO)?;
    fs::write(
        hello.join("package.toml"),
        r#"schema = 1
[package]
id = "demo.hello"
name = "hello"
version = "1.0.0"
type = "resource"
runtime = "^0.1"
capabilities = ["commands"]

[scripts]
client = ["client/main.lua"]

[files]
include = ["client/**"]

[dependencies]
"#,
    )?;
    fs::write(
        root.join("experience.toml"),
        r#"schema = 1

[dependencies]
"demo.hello" = "=1.0.0"

[sources]
"demo.hello" = "packages/hello"
"#,
    )?;
    fs::write(
        root.join(".gitignore"),
        "/.forma/\n/resources/\n/packages/*/dist/\n",
    )?;
    fs::write(
        root.join("README.md"),
        format!(
            "# {name}\n\nRun `forma dev` and enter `/hello` in a Forma Development world. Edit `packages/hello/client/main.lua`, then enter `/dev resources reload demo.hello` after refresh. The CLI manages `resources/`. Install a LuaLS extension for autocomplete.\n"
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
        !dest.try_exists()? && !dest.is_symlink(),
        "project already exists"
    );
    fs::rename(root, dest)?;
    println!(
        "Created {name} with demo.hello, managed dependencies and LuaLS settings.\n\n  cd {name}\n  forma dev\n\nIn Forma, enter /hello"
    );
    Ok(())
}
