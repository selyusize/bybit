use std::path::Path;
use syn::{FnArg, ImplItem, Item, ReturnType, Type};

use crate::{
    Report,
    config::{self, Rules},
};

pub fn snake(name: &str) -> bool {
    name.chars()
        .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_')
        && !name.contains("__")
}

pub fn directory(path: &Path, parts: &[String], rules: &Rules, report: &mut Report) {
    if !snake(parts.last().unwrap()) {
        report.error(path, 1, "ARCH006", "Имя каталога должно быть в snake_case");
    }
    if let [_, kind, name] = parts
        && config::layer(parts) == Some(kind)
    {
        let required = match kind.as_str() {
            "command" if rules.require_handler => &["command.rs", "handler.rs"][..],
            "query" if rules.require_fetcher => &["fetcher.rs"][..],
            "entity" => {
                if !path.join(format!("{name}.rs")).is_file() {
                    report.error(path, 1, "ARCH010", format!("Нет файла сущности {name}.rs"));
                }
                return;
            }
            _ => return,
        };
        for file in required {
            if !path.join(file).is_file() {
                report.error(path, 1, "ARCH010", format!("Отсутствует {file}"));
            }
        }
    }
}

fn type_name(ty: &Type, name: &str) -> bool {
    matches!(ty, Type::Path(path) if path.path.segments.last().is_some_and(|s| s.ident == name))
}

fn method(items: &[Item], owner: &str, name: &str, input: Option<&str>) -> bool {
    items.iter().any(|item| {
        let Item::Impl(block) = item else { return false; };
        type_name(&block.self_ty, owner) && block.items.iter().any(|item| {
            let ImplItem::Fn(f) = item else { return false; };
            let args = &f.sig.inputs;
            f.sig.ident == name
                && matches!(args.first(), Some(FnArg::Receiver(r)) if r.reference.is_some() && r.mutability.is_none() && r.colon_token.is_none())
                && match input {
                    Some(ty) => args.len() == 2 && matches!(&args[1], FnArg::Typed(arg) if type_name(&arg.ty, ty)),
                    None => args.len() == 1,
                }
                && matches!(&f.sig.output, ReturnType::Type(_, ty) if type_name(ty, "Result"))
        })
    })
}

pub fn file(path: &Path, module: &[String], items: &[Item], rules: &Rules, report: &mut Report) {
    if config::layer(module).is_none() && module.len() > 1 {
        report.error(path, 1, "ARCH010", "Неизвестный слой сервиса");
    }
    let Some(kind) = config::layer(module) else {
        return;
    };
    if let [_, _, _] = module
        && matches!(kind, "command" | "query" | "entity")
        && !path.with_extension("").is_dir()
    {
        report.error(
            path,
            1,
            "ARCH010",
            "Ожидается отдельный каталог для сценария или сущности",
        );
    }
    let [_, _, _, file] = module else {
        return;
    };
    let has_struct = |name: &str| {
        items
            .iter()
            .any(|item| matches!(item, Item::Struct(s) if s.ident == name))
    };
    match (kind, file.as_str()) {
        ("command", "command") if rules.require_handler && !has_struct("Command") => {
            report.error(path, 1, "ARCH004", "Ожидается struct Command")
        }
        ("command", "handler") if rules.require_handler => {
            if !has_struct("Handler") || !method(items, "Handler", "handle", Some("Command")) {
                report.error(
                    path,
                    1,
                    "ARCH004",
                    "Ожидается Handler::handle(&self, command: Command) -> Result<…>",
                );
            }
        }
        ("query", "query") if rules.require_fetcher && !has_struct("Query") => {
            report.error(path, 1, "ARCH005", "Ожидается struct Query")
        }
        ("query", "fetcher") if rules.require_fetcher => {
            let input = path.with_file_name("query.rs").is_file().then_some("Query");
            if !has_struct("Fetcher") || !method(items, "Fetcher", "fetch", input) {
                report.error(
                    path,
                    1,
                    "ARCH005",
                    if input.is_some() {
                        "Ожидается Fetcher::fetch(&self, query: Query) -> Result<…>"
                    } else {
                        "Ожидается Fetcher::fetch(&self) -> Result<…>"
                    },
                );
            }
        }
        _ => {}
    }
}
