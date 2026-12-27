use anyhow::{Result, bail, ensure};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// A complete CLI version means exact. Bare versions in TOML retain SemVer range syntax.
pub(crate) fn request(spec: &str) -> Result<(&str, String)> {
    let (id, req) = spec.split_once('@').unwrap_or((spec, "*"));
    crate::package_id(id)?;
    let req = if Version::parse(req).is_ok() {
        format!("={req}")
    } else if req == "latest" {
        "*".to_owned()
    } else {
        req.to_owned()
    };
    VersionReq::parse(&req)?;
    Ok((id, req))
}

pub type Requirements = BTreeMap<String, String>;
pub type Catalog = BTreeMap<String, Vec<Candidate>>;
pub struct Candidate {
    pub version: Version,
    pub pin: Pin,
    pub requires: Requirements,
}
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub id: String,
    pub version: String,
    pub source: String,
    pub origin: String,
    pub checksum: String,
    pub dependencies: Vec<String>,
    pub kind: String,
}
#[derive(Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Lock {
    pub schema: u32,
    pub roots: Requirements,
    #[serde(deserialize_with = "read_pins")]
    pub package: Vec<Pin>,
}

// Derived struct deserializers also accept positional arrays. Lock pins
// require named fields, including when written inline.
fn read_pins<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Pin>, D::Error> {
    let values = Vec::<toml::Table>::deserialize(d)?;
    if values.len() > 256 {
        return Err(serde::de::Error::custom("too many packages"));
    }
    values
        .into_iter()
        .map(|value| value.try_into().map_err(serde::de::Error::custom))
        .collect()
}

fn exact_build(req: &str) -> Option<&str> {
    req.trim()
        .strip_prefix('=')
        .map(str::trim)
        .filter(|s| s.contains('+') && Version::parse(s).is_ok())
}
pub(crate) fn satisfies(req: &str, version: &str) -> Result<bool> {
    Ok(VersionReq::parse(req)?.matches(&Version::parse(version)?)
        && exact_build(req).is_none_or(|v| v == version))
}

impl Lock {
    // Only a complete, reachable graph may serve as the prior installation.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.schema == 1 && self.package.len() <= 256,
            "unsupported or oversized lock"
        );
        let mut pins = BTreeMap::new();
        for pin in &self.package {
            crate::package_id(&pin.id)?;
            Version::parse(&pin.version)?;
            ensure!(
                pins.insert(pin.id.as_str(), pin).is_none()
                    && matches!(pin.kind.as_str(), "resource" | "bundle")
                    && crate::cache::valid(&pin.checksum)
                    && !pin.source.is_empty()
                    && !pin.origin.is_empty()
                    && pin.dependencies.windows(2).all(|pair| pair[0] < pair[1]),
                "invalid pin for {}",
                pin.id
            );
        }
        fn traverse<'a>(
            id: &'a str,
            pins: &BTreeMap<&str, &'a Pin>,
            active: &mut BTreeSet<&'a str>,
            finished: &mut BTreeSet<&'a str>,
        ) -> Result<()> {
            if finished.contains(id) {
                return Ok(());
            }
            ensure!(active.insert(id), "cyclic lockfile");
            let pin = pins
                .get(id)
                .ok_or_else(|| anyhow::anyhow!("missing lockfile dependency"))?;
            for dep in &pin.dependencies {
                traverse(dep, pins, active, finished)?;
            }
            active.remove(id);
            finished.insert(id);
            Ok(())
        }
        let mut finished = BTreeSet::new();
        for (id, req) in &self.roots {
            traverse(id, &pins, &mut BTreeSet::new(), &mut finished)?;
            ensure!(
                satisfies(req, &pins[id.as_str()].version)?,
                "inconsistent root requirement"
            );
        }
        ensure!(finished.len() == pins.len(), "unreachable lockfile pin");
        Ok(())
    }
}

// Suspend the pure search when a candidate set has not been loaded yet.
// An empty set is distinct from an unknown set.
#[derive(Debug)]
struct Need(String);
impl std::fmt::Display for Need {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "missing metadata for {}", self.0)
    }
}
impl std::error::Error for Need {}

type Selection<'a> = BTreeMap<String, &'a Candidate>;

fn visit<'a>(
    id: &'a str,
    selected: &'a Selection,
    stack: &mut Vec<&'a str>,
    seen: &mut BTreeSet<&'a str>,
) -> Result<()> {
    if let Some(i) = stack.iter().position(|s| *s == id) {
        bail!("dependency cycle: {} -> {id}", stack[i..].join(" -> "));
    }
    if seen.insert(id)
        && let Some(c) = selected.get(id)
    {
        stack.push(id);
        for dep in c.requires.keys() {
            visit(dep, selected, stack, seen)?;
        }
        stack.pop();
    }
    Ok(())
}

// Recompute constraints from the current branch so rejected choices leave no edges.
fn search<'a>(
    roots: &Requirements,
    catalog: &'a Catalog,
    selected: Selection<'a>,
    budget: &mut usize,
) -> Result<Selection<'a>> {
    ensure!(
        selected.len() <= 256 && *budget > 0,
        "resolution limit exceeded"
    );
    *budget -= 1;
    let mut seen = BTreeSet::new();
    for root in roots.keys() {
        visit(root, &selected, &mut vec![], &mut seen)?;
    }
    type Constraint<'a> = (&'a str, VersionReq, Option<&'a str>);
    let mut constraints: BTreeMap<&str, Vec<Constraint<'_>>> = BTreeMap::new();
    for (parent, deps) in std::iter::once(("experience", roots))
        .chain(selected.iter().map(|(k, v)| (k.as_str(), &v.requires)))
    {
        for (id, req) in deps {
            constraints.entry(id).or_default().push((
                parent,
                VersionReq::parse(req)?,
                exact_build(req),
            ));
        }
    }
    let mut next = None;
    for (id, reqs) in constraints {
        let matches = |c: &Candidate| {
            reqs.iter().all(|(_, r, exact)| {
                r.matches(&c.version) && exact.is_none_or(|v| v == c.pin.version)
            })
        };
        let options: Vec<_> = if let Some(c) = selected.get(id) {
            if matches(c) {
                continue;
            }
            vec![]
        } else {
            catalog
                .get(id)
                .ok_or_else(|| Need(id.to_owned()))?
                .iter()
                .filter(|c| matches(c))
                .collect()
        };
        // A build-qualified exact constraint can disambiguate equal-precedence candidates.
        let mut versions = BTreeSet::new();
        for c in &options {
            let mut version = c.version.clone();
            version.build = semver::BuildMetadata::EMPTY;
            ensure!(
                versions.insert(version),
                "ambiguous local sources for {id}@{}",
                c.pin.version
            );
        }
        if options.is_empty() {
            let why = reqs
                .iter()
                .map(|(parent, r, _)| format!("{parent} requires {id} {r}"))
                .collect::<Vec<_>>()
                .join(", ");
            bail!("no compatible version: {why}");
        }
        if next
            .as_ref()
            .is_none_or(|(_, v): &(&str, Vec<&Candidate>)| options.len() < v.len())
        {
            next = Some((id, options));
        }
    }
    let Some((id, choices)) = next else {
        return Ok(selected);
    };
    let mut last = None;
    for c in choices {
        let mut branch = selected.clone();
        branch.insert(id.to_owned(), c);
        match search(roots, catalog, branch, budget) {
            Ok(result) => return Ok(result),
            Err(err) if err.is::<Need>() => return Err(err),
            Err(err) => last = Some(err),
        }
        ensure!(*budget > 0, "resolution limit exceeded");
    }
    Err(last.unwrap())
}

fn order(id: &str, choices: &mut [Candidate], preferred: &[Pin]) {
    let previous = preferred.iter().find(|p| p.id == id);
    choices.sort_by_cached_key(|c| {
        (
            previous.is_none_or(|p| p.version != c.pin.version),
            std::cmp::Reverse(c.version.clone()),
        )
    });
}
pub fn resolve(
    roots: Requirements,
    catalog: &mut Catalog,
    preferred: &[Pin],
    mut fetch: impl FnMut(&str) -> Result<Vec<Candidate>>,
) -> Result<Lock> {
    for (id, choices) in catalog.iter_mut() {
        order(id, choices, preferred);
    }
    let mut budget = 100_000;
    let selected = loop {
        match search(&roots, catalog, BTreeMap::new(), &mut budget) {
            Ok(selected) => break selected,
            Err(e) => match e.downcast::<Need>() {
                Ok(Need(id)) => {
                    let mut choices = fetch(&id)?;
                    order(&id, &mut choices, preferred);
                    catalog.insert(id, choices);
                }
                Err(e) => return Err(e),
            },
        }
    };
    Ok(Lock {
        schema: 1,
        roots,
        package: selected.values().map(|c| c.pin.clone()).collect(),
    })
}
