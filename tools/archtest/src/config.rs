use std::collections::BTreeMap;

use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub project: Project,
    pub shared: Shared,
    pub rules: Rules,
    pub layers: BTreeMap<String, Layer>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub services: Vec<String>,
    pub shared: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub require_dockerfile: bool,
    pub require_handler: bool,
    pub require_fetcher: bool,
    pub forbid_unwrap: bool,
    pub forbid_expect: bool,
    pub forbid_panic: bool,
    pub money_fields: Vec<String>,
    pub infrastructure_only: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny_external: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shared {
    pub deny_services: bool,
}

pub const DOMAIN: &[&str] = &[
    "command",
    "query",
    "aggregate",
    "entity",
    "service",
    "port",
    "error",
];
pub const ROOT: &[&str] = &[
    "http",
    "cli",
    "listener",
    "infrastructure",
    "config",
    "event_register",
];

pub fn layer(module: &[String]) -> Option<&str> {
    let first = module.first()?.as_str();
    if ROOT.contains(&first) || matches!(first, "bootstrap" | "main" | "lib") {
        return Some(first);
    }
    module
        .get(1)
        .map(String::as_str)
        .filter(|name| DOMAIN.contains(name))
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(!self.project.services.is_empty(), "Пустой список сервисов");
        let known = |name: &str| DOMAIN.contains(&name) || ROOT.contains(&name);
        for name in DOMAIN.iter().chain(ROOT) {
            ensure!(self.layers.contains_key(*name), "Отсутствует layers.{name}");
        }
        for (name, policy) in &self.layers {
            ensure!(known(name), "Неизвестный слой {name}");
            for target in &policy.allow {
                ensure!(
                    known(target),
                    "Неизвестный слой {target} в layers.{name}.allow"
                );
            }
        }
        Ok(())
    }
}
