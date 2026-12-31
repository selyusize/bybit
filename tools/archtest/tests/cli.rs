use std::{fs, path::Path, process::Command};

const CONFIG: &str = include_str!("../../../archtest.toml");
struct Repo(tempfile::TempDir);

impl Repo {
    fn new() -> Self {
        let repo = Repo(tempfile::tempdir().unwrap());
        repo.put("archtest.toml", CONFIG);
        repo.put("hunters/whales/.gitkeep", "");
        repo.put("stopper/.gitkeep", "");
        repo.put("futures-lab/.gitkeep", "");
        repo
    }

    fn put(&self, path: &str, text: &str) {
        let path = self.0.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn package(&self, dir: &str, deps: &str) {
        let name = Path::new(dir).file_name().unwrap().to_str().unwrap();
        self.put(
            &format!("{dir}/Cargo.toml"),
            &format!(
                "[package]\nname='{name}'\nversion='0.1.0'\nedition='2024'\n[dependencies]\n{deps}"
            ),
        );
        self.put(&format!("{dir}/src/lib.rs"), "");
        if !dir.starts_with("shared/") {
            self.put(&format!("{dir}/src/main.rs"), "fn main() {}");
            self.put(&format!("{dir}/Dockerfile"), "FROM scratch");
        }
    }

    fn compile_stopper(&self) {
        let check = Command::new(env!("CARGO"))
            .args(["check", "--offline"])
            .current_dir(self.0.path().join("stopper"))
            .output()
            .unwrap();
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    fn run(&self, expected: i32) -> String {
        let output = Command::new(env!("CARGO_BIN_EXE_archtest"))
            .arg("--config")
            .arg(self.0.path().join("archtest.toml"))
            .output()
            .unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(output.status.code(), Some(expected), "{log}");
        log
    }
}

#[test]
fn distinguishes_placeholders_from_broken_services() {
    let r = Repo::new();
    assert!(r.run(0).contains("Пропуск stopper"));
    r.put("stopper/src/main.rs", "fn main() {}");
    assert!(r.run(1).contains("[ARCH010]"));
    r.put(
        "stopper/Cargo.toml",
        "[package]\nname='stopper'\nversion='0.1.0'",
    );
    assert!(r.run(1).contains("[ARCH009]"));
}

#[test]
fn valid_command_and_both_query_signatures() {
    let r = Repo::new();
    r.package(
        "stopper",
        "telemetry={path='../shared/telemetry'}\nbybit-api={path='../infra/bybit-sdk'}",
    );
    r.package("shared/telemetry", "");
    r.put(
        "infra/bybit-sdk/Cargo.toml",
        "[package]\nname='bybit-api'\nversion='0.1.0'\nedition='2024'",
    );
    r.put("infra/bybit-sdk/src/lib.rs", "pub struct Client;");
    for (file, modules) in [
        ("lib", "mod risk; mod http; mod infrastructure;"),
        ("infrastructure", "mod bybit;"),
        ("http", "mod action;"),
        ("http/action", "mod risk;"),
        ("http/action/risk", "mod stop;"),
        ("risk", "pub(crate) mod command; mod query;"),
        ("risk/command", "pub(crate) mod stop;"),
        ("risk/query", "mod all; mod one;"),
        ("risk/query/all", "mod fetcher;"),
        ("risk/query/one", "mod query; mod fetcher;"),
    ] {
        r.put(&format!("stopper/src/{file}.rs"), modules);
    }
    r.put(
        "stopper/src/risk/command/stop.rs",
        "mod handler; mod command; pub(crate) use self::{handler::Handler,command::Command};",
    );
    r.put(
        "stopper/src/risk/command/stop/command.rs",
        "pub struct Command;",
    );
    r.put("stopper/src/risk/command/stop/handler.rs",
          "use super::Command; pub struct Handler; impl Handler { pub async fn handle(&self, _: Command) -> Result<(), ()> { Ok(()) } }");
    r.put(
        "stopper/src/risk/query/all/fetcher.rs",
        "struct Fetcher; impl Fetcher { fn fetch(&self) -> Result<Vec<u8>, ()> { Ok(vec![]) } }",
    );
    r.put("stopper/src/risk/query/one/query.rs", "pub struct Query;");
    r.put("stopper/src/risk/query/one/fetcher.rs",
          "struct Fetcher; impl Fetcher { fn fetch(&self, _: super::query::Query) -> Result<(), ()> { Ok(()) } }");
    r.put(
        "stopper/src/http/action/risk/stop.rs",
        "use crate::risk::command::stop::Handler; async fn handle(handler: Handler) {}",
    );
    r.put(
        "stopper/src/infrastructure/bybit.rs",
        "use bybit_api::Client;",
    );
    assert!(r.run(0).contains("Проверено пакетов: 2"));
    r.compile_stopper();
}

#[test]
fn detects_missing_files_and_wrong_signatures() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put(
        "stopper/src/risk/command/start/command.rs",
        "struct Command;",
    );
    r.put("stopper/src/risk/command/stop/handler.rs", "struct Handler; impl Handler { fn handle(&mut self, _: Command) -> Result<(), ()> { Ok(()) } }");
    r.put("stopper/src/risk/query/one/query.rs", "struct Query;");
    r.put(
        "stopper/src/risk/query/all/fetcher.rs",
        "struct Fetcher; impl Fetcher { fn fetch(&self) {} }",
    );
    r.put("stopper/src/risk/entity/signal/repository.rs", "");
    r.put("stopper/src/risk/misc/foo.rs", "");
    let log = r.run(1);
    for marker in [
        "Отсутствует handler.rs",
        "Отсутствует command.rs",
        "Отсутствует fetcher.rs",
        "[ARCH004]",
        "[ARCH005]",
        "signal.rs",
        "Неизвестный слой",
    ] {
        assert!(log.contains(marker), "{log}");
    }
}

#[test]
fn checks_imports_relative_paths_and_renamed_drivers() {
    let r = Repo::new();
    r.package("stopper", "db={package='sqlx', version='1'}");
    r.put("stopper/src/risk/service/evaluate.rs", "use super::super::query::one::Fetcher;\nuse db::{Pool as Storage};\nfn bad() { bybit_api::Client::new(); }");
    r.put(
        "stopper/src/http/action/risk/create.rs",
        "use crate::risk::{command::start::Handler, entity::key::Repository as Keys}; fn handle() {}",
    );
    r.put("stopper/src/risk/error.rs", "use axum::http::StatusCode;");
    let log = r.run(1);
    for marker in [
        "service → query",
        "http → entity",
        "evaluate.rs:2",
        "sqlx",
        "bybit_api",
        "axum",
    ] {
        assert!(log.contains(marker), "{log}");
    }
    assert_eq!(log.matches("ERROR [").count(), 5, "{log}");
}

#[test]
fn blocks_renamed_dependencies_between_packages() {
    let r = Repo::new();
    r.package("hunters/whales", "");
    r.package(
        "stopper",
        "fish={package='whales',path='../hunters/whales'}",
    );
    r.package("shared/telemetry", "stopper={path='../../stopper'}");
    let log = r.run(1);
    assert_eq!(log.matches("ARCH007").count(), 2, "{log}");
}

#[test]
fn catches_cycles_across_siblings() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put("stopper/src/risk/service/a.rs", "use super::b::Thing;");
    r.put(
        "stopper/src/risk/service/b.rs",
        "use crate::risk::service::a::Other;",
    );
    assert!(r.run(1).contains("[ARCH011]"));
}

#[test]
fn checks_production_ast_and_honors_flags() {
    let r = Repo::new();
    r.package("shared/telemetry", "");
    r.put(
        "shared/telemetry/src/lib.rs",
        r#"
        // panic!("comment")
        #[cfg(test)] mod tests { fn test() { Some(3).unwrap(); } }
        #[test] fn can_panic() { panic!() }
        fn ok() { let _s = ".unwrap()"; }
        struct Stats { latency: f64 }
    "#,
    );
    r.run(0);
    r.put(
        "shared/telemetry/src/BadFile.rs",
        r#"
        struct Trade { trade_price: Option<f64> }
        fn bad() {
            Ok(1).unwrap();
            value.expect("missing");
            std::panic!("fail");
        }
    "#,
    );
    let log = r.run(1);
    assert_eq!(log.matches("ARCH003").count(), 3, "{log}");
    assert!(log.contains("ARCH006") && log.contains("ARCH008"), "{log}");
    r.put(
        "archtest.toml",
        &CONFIG.replace("forbid_unwrap = true", "forbid_unwrap = false"),
    );
    assert_eq!(r.run(1).matches("ARCH003").count(), 2);
}

#[test]
fn refuses_invalid_settings_and_unparseable_sources() {
    let r = Repo::new();
    r.put(
        "archtest.toml",
        &CONFIG.replace("forbid_panic", "forbid_panics"),
    );
    assert!(r.run(2).contains("forbid_panics"));
    r.put("archtest.toml", CONFIG);
    r.package("stopper", "");
    r.put("stopper/src/lib.rs", "struct {");
    assert!(r.run(2).contains("stopper/src/lib.rs"));
}

#[test]
fn checks_names_and_configured_layer_boundaries() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put(
        "stopper/src/http/routes.rs",
        "use crate::risk::entity::Order;",
    );
    assert!(r.run(1).contains("http → entity"));
    r.put(
        "archtest.toml",
        &CONFIG.replace(
            "[layers.http]\nallow = [",
            "[layers.http]\nallow = [\"entity\", ",
        ),
    );
    r.run(0);
    r.put(
        "stopper/src/lib.rs",
        "struct my_type;\nconst myId: i32 = 1;\nfn badName() {}",
    );
    assert_eq!(r.run(1).matches("[ARCH006]").count(), 3);
}

#[test]
fn allows_optional_constructors_and_composition_at_the_boundary() {
    let r = Repo::new();
    r.package("stopper", "");
    for (file, modules) in [
        ("lib", "mod risk; mod http; mod listener;"),
        ("http", "mod action;"),
        ("http/action", "mod risk;"),
        ("http/action/risk", "mod stop;"),
        ("listener", "mod risk;"),
        ("listener/risk", "mod observe;"),
        ("listener/risk/observe", "mod handler;"),
        ("risk", "pub mod command; pub mod query; pub mod aggregate;"),
        ("risk/command", "pub mod stop; pub mod record;"),
        ("risk/query", "pub mod signal; pub mod status;"),
        ("risk/aggregate", "pub mod dashboard;"),
    ] {
        r.put(&format!("stopper/src/{file}.rs"), modules);
    }
    for name in ["stop", "record"] {
        let base = format!("stopper/src/risk/command/{name}");
        r.put(
            &format!("{base}.rs"),
            "mod command; mod handler; pub use command::Command; pub use handler::Handler;",
        );
        r.put(&format!("{base}/command.rs"), "pub struct Command;");
        r.put(
            &format!("{base}/handler.rs"),
            "
            use super::Command;
            pub struct Handler;
            impl Handler { pub fn new() -> Self { Self } }
            impl Handler { pub fn handle(&self, _: Command) -> Result<(), ()> { Ok(()) } }
            #[cfg(test)] mod tests { fn helper() {} }
        ",
        );
    }
    for name in ["signal", "status"] {
        let base = format!("stopper/src/risk/query/{name}");
        r.put(
            &format!("{base}.rs"),
            "mod fetcher; pub use fetcher::Fetcher;",
        );
        r.put(
            &format!("{base}/fetcher.rs"),
            "
            pub struct Fetcher;
            impl Fetcher {
                pub fn new() -> Fetcher { Self }
                pub fn fetch(&self) -> Result<(), ()> { Ok(()) }
            }
        ",
        );
    }
    r.put(
        "stopper/src/risk/aggregate/dashboard.rs",
        "
        use crate::risk::query::{signal, status};
        pub struct Aggregate { a: signal::Fetcher, b: status::Fetcher }
        impl Aggregate { pub fn fetch(&self) -> Result<(), ()> { self.a.fetch()?; self.b.fetch() } }
    ",
    );
    r.put(
        "stopper/src/http/action/risk/stop.rs",
        "
        use crate::risk::{aggregate::dashboard::Aggregate, command::{stop, record}};
        struct Action { dashboard: Aggregate, first: stop::Handler, second: record::Handler }
        impl Action {
            fn new(dashboard: Aggregate, first: stop::Handler, second: record::Handler) -> Self {
                Self { dashboard, first, second }
            }
            fn handle(&self) -> Result<(), ()> {
                self.dashboard.fetch()?;
                self.first.handle(stop::Command)?;
                self.second.handle(record::Command)
            }
        }
    ",
    );
    r.put(
        "stopper/src/listener/risk/observe/handler.rs",
        "
        use crate::risk::command::{stop, record};
        struct Listener { first: stop::Handler, second: record::Handler }
        impl Listener {
            fn new(first: stop::Handler, second: record::Handler) -> Self { Self { first, second } }
            async fn listen(&self) -> Result<(), ()> {
                self.first.handle(stop::Command)?;
                self.second.handle(record::Command)
            }
        }
    ",
    );
    r.run(0);
    r.compile_stopper();
}

#[test]
fn rejects_private_free_nested_and_duplicate_methods_and_fake_constructors() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put(
        "stopper/src/risk/command/stop/extra.rs",
        "impl super::handler::Handler { fn extra(&self) {} }",
    );
    r.put(
        "stopper/src/risk/command/stop/command.rs",
        "struct Command;",
    );
    r.put(
        "stopper/src/risk/command/stop/handler.rs",
        "
        struct Handler;
        impl Handler { fn handle(&self, _: Command) -> Result<(), ()> { Ok(()) } }
        impl Handler { fn helper(&self) {} }
    ",
    );
    r.put(
        "stopper/src/risk/query/all/fetcher.rs",
        "
        struct Fetcher;
        impl Fetcher { fn fetch(&self) -> Result<(), ()> { fn nested() {} Ok(()) } }
        fn normalize() {}
    ",
    );
    r.put(
        "stopper/src/http/action/risk/stop.rs",
        "
        struct Action;
        impl Action { fn new(&self) {} fn handle(&self) {} }
        impl Other for Action { fn handle(&self) {} }
    ",
    );
    r.put(
        "stopper/src/listener/risk/observe/handler.rs",
        "struct Listener; impl Listener { fn handle(&self) {} }",
    );
    let log = r.run(1);
    for marker in [
        "ARCH012",
        "extra.rs",
        "helper",
        "nested",
        "normalize",
        "new",
        "listen",
        "повтор",
    ] {
        assert!(log.contains(marker), "{log}");
    }
}

#[test]
fn rejects_calls_between_peers_even_without_a_cycle() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put(
        "stopper/src/risk/command/stop/command.rs",
        "struct Command;",
    );
    r.put(
        "stopper/src/risk/command/stop/handler.rs",
        "
        struct Handler;
        impl Handler { fn handle(&self, c: Command) -> Result<(), ()> { self.other.handle(c) } }
    ",
    );
    r.put(
        "stopper/src/risk/query/all/fetcher.rs",
        "
        struct Fetcher;
        impl Fetcher { fn fetch(&self) -> Result<(), ()> { Other::fetch(&self.other) } }
    ",
    );
    r.put(
        "stopper/src/risk/service/a.rs",
        "use super::b::Pricing as Alias; fn run() { Alias::calculate(); }",
    );
    r.put("stopper/src/risk/service/b.rs", "struct Pricing;");
    r.put(
        "stopper/src/risk/service/c.rs",
        "use crate::market::service::Rate;",
    );
    let log = r.run(1);
    for file in ["handler.rs", "fetcher.rs", "service/a.rs", "service/c.rs"] {
        assert!(
            log.lines()
                .any(|line| line.contains("ARCH013") && line.contains(file)),
            "{log}"
        );
    }
}

#[test]
fn aggregate_is_read_only_and_cannot_be_called_from_a_fetcher() {
    let r = Repo::new();
    r.package("stopper", "");
    r.put(
        "stopper/src/risk/aggregate/view.rs",
        "use crate::risk::command::stop::Handler;",
    );
    r.put(
        "stopper/src/risk/query/all/fetcher.rs",
        "
        use crate::risk::aggregate::view::Aggregate;
        struct Fetcher;
        impl Fetcher { fn fetch(&self) -> Result<(), ()> { Ok(()) } }
    ",
    );
    let log = r.run(1);
    assert!(
        log.contains("aggregate → command") && log.contains("query → aggregate"),
        "{log}"
    );
}

#[test]
fn manifest_list_is_machine_readable_and_excludes_placeholders() {
    let r = Repo::new();
    r.package("stopper", "");
    r.package("shared/telemetry", "");
    let list = || {
        Command::new(env!("CARGO_BIN_EXE_archtest"))
            .current_dir(r.0.path())
            .arg("--list-manifests")
            .output()
            .unwrap()
    };
    let output = list();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "stopper/Cargo.toml\nshared/telemetry/Cargo.toml\n"
    );
    r.package("futures-lab", "");
    let included = list();
    assert!(included.status.success());
    assert_eq!(
        String::from_utf8(included.stdout).unwrap(),
        "futures-lab/Cargo.toml\nstopper/Cargo.toml\nshared/telemetry/Cargo.toml\n"
    );
    r.put("hunters/whales/src/main.rs", "fn main() {}");
    let broken = list();
    assert!(!broken.status.success());
    assert!(broken.stdout.is_empty());
}
