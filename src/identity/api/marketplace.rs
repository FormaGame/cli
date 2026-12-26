use super::{Client, Role};
use crate::{namespace, package_id};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(clap::Subcommand)]
pub enum Marketplace {
    /// Search approved free client listings
    Search {
        #[arg(default_value = "")]
        query: String,
    },
    /// Read license terms and included packages
    Info { id: String },
    /// Accept the listed license and grant the current account client access
    Acquire {
        id: String,
        #[arg(long)]
        accept_license: String,
    },
    /// Show this account's entitlements
    Library,
    /// Install a signed client graph from the library
    Install {
        id: String,
        destination: PathBuf,
        #[arg(long)]
        locked: Option<PathBuf>,
    },
    /// Give up this account's client entitlement
    Release { id: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Listing {
    id: String,
    name: String,
    publisher: String,
    description: String,
    category: String,
    license: String,
    terms: String,
    price: u64,
    role: String,
    includes: Vec<String>,
}
impl Listing {
    fn check(&self) -> Result<()> {
        ensure!(
            package_id(&self.id)? == self.publisher && self.price == 0 && self.role == "client",
            "unsupported marketplace offer"
        );
        namespace(&self.license)?;
        namespace(&self.category)?;
        for value in [&self.name, &self.terms, &self.description] {
            ensure!(
                !value.trim().is_empty()
                    && value.len() <= 2048
                    && !value.chars().any(char::is_control),
                "invalid listing text"
            );
        }
        ensure!(
            self.includes.len() <= 256 && self.includes.contains(&self.id),
            "invalid listing contents"
        );
        for id in &self.includes {
            ensure!(package_id(id)? == self.publisher, "unexpected publisher");
        }
        Ok(())
    }
    fn show(&self) {
        println!(
            "{}  {}  {}  Free client edition",
            self.id, self.name, self.category
        );
        println!(
            "{}\nPublisher {}\nLicense {}  {}\nIncludes {}",
            self.description,
            self.publisher,
            self.license,
            self.terms,
            self.includes.join(", ")
        );
    }
}
impl Client {
    fn listing(&self, id: &str) -> Result<Listing> {
        package_id(id)?;
        let listing: Listing = self.get(&format!("marketplace/{id}"))?;
        listing.check()?;
        ensure!(listing.id == id, "unexpected marketplace listing");
        Ok(listing)
    }
    fn listings(&self, path: &str) -> Result<Vec<Listing>> {
        let items: Vec<Listing> = self.get(path)?;
        for item in &items {
            item.check()?;
        }
        Ok(items)
    }
    pub(super) fn marketplace(&self, cmd: Marketplace) -> Result<()> {
        match cmd {
            Marketplace::Search { query } => {
                let term = query.to_lowercase();
                for item in self.listings("marketplace")? {
                    if [&item.id, &item.name, &item.description, &item.category]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&term))
                    {
                        item.show();
                    }
                }
            }
            Marketplace::Info { id } => self.listing(&id)?.show(),
            Marketplace::Library => {
                for item in self.listings("marketplace/library")? {
                    item.show();
                }
            }
            Marketplace::Acquire { id, accept_license } => {
                let offer = self.listing(&id)?;
                ensure!(
                    offer.license == accept_license,
                    "license changed or not accepted. Review the listing"
                );
                self.request(
                    "POST",
                    &format!("marketplace/{id}/acquire/{accept_license}"),
                    1024,
                )?;
                println!("Added {id} to your local library");
            }
            Marketplace::Release { id } => {
                package_id(&id)?;
                self.request("DELETE", &format!("marketplace/{id}"), 1024)?;
                println!("Released marketplace access to {id}");
            }
            Marketplace::Install {
                id,
                destination,
                locked,
            } => {
                package_id(&id)?;
                let offer = self
                    .listings("marketplace/library")?
                    .into_iter()
                    .find(|v| v.id == id)
                    .context("package is not in your library")?;
                self.install(
                    &id,
                    &destination,
                    Role::Client,
                    locked.as_deref(),
                    Some(&offer.includes),
                )?;
            }
        }
        Ok(())
    }
}
