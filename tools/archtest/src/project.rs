use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use walkdir::WalkDir;

use crate::{Config, Report};

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Manifest>,
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    manifest_path: PathBuf,
    dependencies: Vec<Dependency>,
}

#[derive(Deserialize)]
struct Dependency {
    name: String,
    rename: Option<String>,
    path: Option<PathBuf>,
}

pub struct Package {
    pub dir: PathBuf,
    pub shared: bool,
    pub aliases: BTreeMap<String, String>,
    manifest: Manifest,
}

impl Package {
    fn load(dir: PathBuf, shared: bool) -> Result<Self> {
        // Cargo resolves inherited workspace settings, renamed and target-specific dependencies.
        let path = dir.join("Cargo.toml").canonicalize()?;
        let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args([
                "metadata",
                "--offline",
                "--no-deps",
                "--format-version",
                "1",
                "--manifest-path",
            ])
            .arg(&path)
            .output()?;
        ensure!(
            output.status.success(),
            "cargo metadata: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let metadata: Metadata = serde_json::from_slice(&output.stdout)?;
        let manifest = metadata
            .packages
            .into_iter()
            .find(|m| m.manifest_path == path)
            .context("Ожидался самостоятельный пакет Cargo")?;
        let aliases = manifest
            .dependencies
            .iter()
            .map(|dep| {
                (
                    dep.rename.as_ref().unwrap_or(&dep.name).replace('-', "_"),
                    dep.name.replace('-', "_"),
                )
            })
            .collect();
        Ok(Self {
            dir,
            shared,
            aliases,
            manifest,
        })
    }

    pub fn dependencies(&self, packages: &[Self], config: &Config, report: &mut Report) {
        if self.shared && !config.shared.deny_services {
            return;
        }
        for dep in &self.manifest.dependencies {
            for other in packages
                .iter()
                .filter(|other| !other.shared && other.dir != self.dir)
            {
                let by_path = dep.path.as_deref().is_some_and(|path| {
                    path.starts_with(other.manifest.manifest_path.parent().unwrap())
                });
                if by_path || other.manifest.name == dep.name {
                    report.error(
                        &self.dir.join("Cargo.toml"),
                        1,
                        "ARCH007",
                        format!(
                            "Запрещена зависимость от сервиса {} ({})",
                            other.dir.display(),
                            dep.name
                        ),
                    );
                }
            }
        }
    }
}

pub fn discover(config: &Config, report: &mut Report) -> Result<Vec<Package>> {
    let mut services = BTreeSet::new();
    for pattern in &config.project.services {
        let mut matched = false;
        for entry in glob::glob(pattern)? {
            let path = entry?;
            if path.is_dir() {
                services.insert(path);
                matched = true;
            }
        }
        ensure!(
            matched,
            "Не найдены каталоги по шаблону {pattern}. Проверьте конфигурацию и Git-подмодули"
        );
    }

    let mut packages = vec![];
    for dir in services {
        if !dir.join("Cargo.toml").is_file() {
            let files = fs::read_dir(&dir)?.collect::<std::io::Result<Vec<_>>>()?;
            if dir.join(".gitkeep").is_file()
                && files
                    .iter()
                    .all(|f| f.file_name() == ".git" || f.file_name() == ".gitkeep")
            {
                eprintln!("Пропуск {} (только .gitkeep)", dir.display());
                continue;
            }
            report.error(
                &dir,
                1,
                "ARCH010",
                "Нет Cargo.toml. Проверьте инициализацию подмодуля",
            );
            continue;
        }
        if config.rules.require_dockerfile && !dir.join("Dockerfile").is_file() {
            report.error(&dir, 1, "ARCH009", "У сервиса отсутствует Dockerfile");
        }
        if !dir.join("src/main.rs").is_file() {
            report.error(&dir, 1, "ARCH010", "У сервиса отсутствует src/main.rs");
        }
        packages
            .push(Package::load(dir.clone(), false).with_context(|| dir.display().to_string())?);
    }

    let shared = Path::new(&config.project.shared);
    if shared.try_exists()? {
        for entry in WalkDir::new(shared)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| e.file_name() != "target" && e.file_name() != ".git")
        {
            let entry = entry?;
            if entry.file_name() == "Cargo.toml" {
                let dir = entry.path().parent().unwrap();
                packages.push(
                    Package::load(dir.to_owned(), true)
                        .with_context(|| dir.display().to_string())?,
                );
            }
        }
    }
    Ok(packages)
}
