use std::path::Path;

use syn::{ReturnType, Signature, Type};

use crate::config::layer;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Action,
    Listener,
    Handler,
    Fetcher,
}

impl Role {
    pub fn from_module(module: &[String], file: &Path) -> Option<Self> {
        match (layer(module)?, module) {
            ("http", [_, action, _, _]) if action == "action" => Some(Self::Action),
            ("listener", [_, _, _, name]) if matches!(name.as_str(), "handler" | "listener") => {
                Some(Self::Listener)
            }
            ("listener", [_, _, _]) if !file.with_extension("").is_dir() => Some(Self::Listener),
            ("command", [_, _, _, name]) if name == "handler" => Some(Self::Handler),
            ("query", [_, _, _, name]) if name == "fetcher" => Some(Self::Fetcher),
            _ => None,
        }
    }

    pub fn entry(self) -> &'static str {
        match self {
            Self::Action | Self::Handler => "handle",
            Self::Listener => "listen",
            Self::Fetcher => "fetch",
        }
    }

    pub fn forbidden_call(self, name: &syn::Ident) -> Option<&'static str> {
        match self {
            Self::Handler if name == "handle" => Some(
                "Handler не вызывает другой Handler. Выполните шаги в handle или вызовите команды из Action либо Listener",
            ),
            Self::Fetcher if name == "fetch" => {
                Some("Fetcher не вызывает другой Fetcher. Объедините чтения в Aggregate")
            }
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Methods {
    pub entry_seen: bool,
    constructor_seen: bool,
}

impl Methods {
    pub fn record(&mut self, role: Role, sig: &Signature, owner: Option<&Type>) -> Option<String> {
        let name = &sig.ident;
        let entry = role.entry();
        if name == entry {
            if std::mem::replace(&mut self.entry_seen, true) {
                return Some(format!("Запрещено повторное объявление {entry}()"));
            }
            return None;
        }
        if name == "new"
            && sig.receiver().is_none()
            && let Some(Type::Path(owner)) = owner
            && let ReturnType::Type(_, output) = &sig.output
            && let Type::Path(output) = output.as_ref()
            && let Some(result) = output.path.segments.last()
            && (result.ident == "Self"
                || owner
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| s.ident == result.ident))
            && !std::mem::replace(&mut self.constructor_seen, true)
        {
            return None;
        }
        Some(format!(
            "Запрещена функция {name}(). Разрешены только {entry}() и один конструктор new(...) -> Self"
        ))
    }
}
