use super::sdk;
use anyhow::{Context, Result, ensure};
use std::{fs, path::Path};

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
            Template::Command => {
                r#"local result = Forma.Commands.Register("hello", {
    description = "Say hello",
    execute = function(ctx)
        return {success = true, code = "ok", message = "Hello from Forma!", data = {resource = ctx.resource}}
    end
})
if not result.success then error(result.message) end
"#
            }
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
            Err(e) => eprintln!("LuaLS: {e}. Select an SDK and run forma sdk link"),
        }
        manifest.push_str("[scripts]\nshared = [\"shared/config.lua\"]\nclient = [\"client/main.lua\"]\n\n[files]\ninclude = [\"client/**\", \"server/**\", \"shared/**\", \"ui/**\", \"README.md\", \"LICENSE\"]\nexclude = [\"tests/**\", \"**/*.tmp\"]\n\n");
    }
    manifest.push_str("[dependencies]\n");
    fs::write(root.join("package.toml"), manifest)?;
    println!("Created {id}");
    Ok(())
}
