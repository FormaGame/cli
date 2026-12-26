pub const SOURCE: &str = r#"schema = 1

[package]
id = "test.vehicles.sports"
name = "Sports Cars"
version = "1.0.0"
type = "resource"
description = "Local compatibility sample"
authors = ["Example Studio"]
license = "Proprietary"
repository = "https://example.org/sports"
homepage = "https://example.org"
documentation = "https://example.org/docs"
issues = "https://example.org/issues"
keywords = ["cars"]
categories = ["vehicles"]
runtime = "^1.0"
capabilities = ["vehicle.spawn"]

[scripts]
client = ["client/main.lua"]

[dependencies]
"acme.physics" = "~1.2.0"
"forma.example" = "^2.0.0"

[files]
include = ["client/**"]
exclude = ["**/*.tmp"]
"#;
pub const SCRIPT: &str = r#"error("fixture scripts must never run")
"#;
