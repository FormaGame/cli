pub mod archive;
pub mod cache;
pub mod developer;
pub mod governance;
pub mod identity;
pub mod local;
pub mod manifest;
pub mod registry;
mod resolver;
pub mod server;
pub mod signing;
mod transaction;
mod transport;
pub mod version;

use anyhow::{Result, ensure};

pub(crate) fn reserved_file(s: &str) -> bool {
    let stem = s
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_lowercase();
    matches!(
        stem.as_str(),
        "con" | "prn" | "aux" | "nul" | "conin$" | "conout$"
    ) || ["com", "lpt"].iter().any(|p| {
        stem.strip_prefix(p).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    })
}

fn segment(s: &str) -> Result<()> {
    ensure!(
        (1..=63).contains(&s.len())
            && !s.starts_with('-')
            && !s.ends_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !reserved_file(s),
        "invalid identifier segment {s:?}"
    );
    Ok(())
}

pub fn namespace(s: &str) -> Result<()> {
    segment(s)
}

/// Validate the complete ID before returning the publisher segment.
pub fn package_id(id: &str) -> Result<&str> {
    ensure!(
        id.len() <= 128 && id.contains('.'),
        "expected namespace.package (maximum 128 bytes)"
    );
    let (owner, path) = id.split_once('.').unwrap();
    namespace(owner)?;
    path.split('.').try_for_each(segment)?;
    Ok(owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn grammar() {
        for id in ["forma.core", "formagame.test", "3d-lab.sports.car-2"] {
            assert_eq!(package_id(id).unwrap(), id.split('.').next().unwrap());
        }
        for id in [
            "a", "A.b", "x.ä", "a.b ", ".x", "a.", "a..b", "a.-x", "a.b-", "../x.y", "a.b/c",
            "a.b\\c", "con.test", "a.lpt9", "a.b.nul",
        ] {
            assert!(package_id(id).is_err(), "{id}");
        }
        assert!(namespace("a.b").is_err());
        assert!(namespace(&"a".repeat(64)).is_err());
        assert!(package_id(&format!("{}.{}.x", "a".repeat(63), "b".repeat(63))).is_err());
    }
}

#[cfg(test)]
#[path = "../tests/support/identity.rs"]
mod test_identity;
#[cfg(test)]
#[path = "../tests/support/publisher.rs"]
mod test_publisher;
