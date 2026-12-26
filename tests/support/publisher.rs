pub const MANIFEST: &str = r#"schema = 1

[package]
id = "test.inventory"
name = "Fixture Inventory"
type = "resource"
version = "1.0.0"
description = "Local publication test fixture"
repository = "https://github.com/example-owner/fixture-inventory"
license = "Proprietary"
runtime = "^1.0"
capabilities = ["inventory.read"]

[scripts]
client = ["client/main.lua"]
"#;
pub const SCRIPT: &str = r#"error('never execute package scripts')
"#;
