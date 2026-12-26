pub const CONFIG: &str = r#"schema = 1
[registry]
id = "fixture"
name = "Local fixture"
description = "Schema examples only"
[policy]
require_namespace = true
require_checksum = true
require_review = true
immutable_versions = true
[namespaces]
reserved = ["forma", "formagame"]
"#;
pub const RECORD: &str = r#"schema = 1
[namespace]
id = "test"
display_name = "Example Studio"
status = "active"
[owner]
provider = "github"
account_id = "12345678"
username = "example-owner"
[[maintainers]]
provider = "github"
account_id = "87654321"
username = "example-maintainer"
[[contributors]]
provider = "github"
account_id = "13579"
username = "example-contributor"
"#;
