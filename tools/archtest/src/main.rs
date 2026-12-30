mod config;
mod graph;
mod project;
mod role;
mod source;
mod structure;

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

use anyhow::{Context, Result};
use clap::Parser;
use config::Config;

#[derive(Parser)]
#[command(
    version,
    about = "Проверка архитектуры Rust-сервисов и общих библиотек"
)]
struct Args {
    /// Пути в конфигурации считаются от каталога файла.
    #[arg(long, default_value = "archtest.toml")]
    config: PathBuf,
}

#[derive(Default)]
struct Report {
    issues: Vec<(PathBuf, usize, &'static str, String)>,
}

impl Report {
    fn error(&mut self, path: &Path, line: usize, code: &'static str, message: impl Into<String>) {
        self.issues
            .push((path.to_owned(), line, code, message.into()));
    }

    fn finish(mut self) -> ExitCode {
        self.issues.sort();
        self.issues.dedup();
        for (path, line, code, msg) in &self.issues {
            let section = match *code {
                "ARCH001" | "ARCH002" | "ARCH007" | "ARCH012" | "ARCH013" => 1,
                "ARCH003" | "ARCH006" | "ARCH008" => 10,
                "ARCH004" => 4,
                "ARCH005" => 5,
                "ARCH009" => 13,
                _ => 2,
            };
            eprintln!(
                "ERROR [{code}] {}:{line}  {msg} (docs/guide-microservice-arch.md §{section})",
                path.display()
            );
        }
        println!("Нарушений архитектуры: {}", self.issues.len());
        ExitCode::from(u8::from(!self.issues.is_empty()))
    }
}

fn run(path: PathBuf) -> Result<ExitCode> {
    let path = path
        .canonicalize()
        .with_context(|| format!("Конфигурация {}", path.display()))?;
    let config: Config = toml::from_str(&fs::read_to_string(&path)?)?;
    config.validate()?;
    env::set_current_dir(path.parent().context("Нет каталога конфигурации")?)?;
    let mut report = Report::default();
    let packages = project::discover(&config, &mut report)?;
    for package in &packages {
        println!("Проверка {}", package.dir.display());
        package.dependencies(&packages, &config, &mut report);
        source::check(package, &config, &mut report)?;
    }
    println!("Проверено пакетов: {}", packages.len());
    Ok(report.finish())
}

fn main() -> ExitCode {
    run(Args::parse().config).unwrap_or_else(|err| {
        eprintln!("Проверка не завершена: {err:#}");
        ExitCode::from(2)
    })
}
