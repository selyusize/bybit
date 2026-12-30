use std::{fs, path::Path};

use anyhow::{Context, Result};
use proc_macro2::Span;
use syn::{
    Attribute, UseTree,
    spanned::Spanned,
    visit::{self, Visit},
};
use walkdir::WalkDir;

use crate::{
    Config, Report,
    config::layer,
    graph::{Graph, Module},
    project::Package,
    role::{Methods, Role},
    structure,
};

pub fn check(package: &Package, config: &Config, report: &mut Report) -> Result<()> {
    let src = package.dir.join("src");
    if !src.try_exists()? {
        report.error(&package.dir, 1, "ARCH010", "Нет каталога src");
        return Ok(());
    }
    let mut graph = Graph::default();
    for entry in WalkDir::new(&src).min_depth(1).sort_by_file_name() {
        let entry = entry?;
        let path = entry.path();
        let relative = path.strip_prefix(&src)?;
        let parts = |p: &Path| {
            p.iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect::<Module>()
        };
        if entry.file_type().is_dir() {
            if !package.shared {
                structure::directory(path, &parts(relative), &config.rules, report);
            }
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let mut module = parts(&relative.with_extension(""));
            if !structure::snake(module.last().unwrap()) {
                report.error(path, 1, "ARCH006", "Имя файла должно быть в snake_case");
            }
            if module.last().is_some_and(|m| m == "mod") {
                module.pop();
                if !package.shared {
                    report.error(
                        path,
                        1,
                        "ARCH010",
                        "Вместо mod.rs используйте соседний файл модуля",
                    );
                }
            }
            if graph.files.insert(module, path.to_owned()).is_some() {
                report.error(path, 1, "ARCH010", "Два файла объявляют один модуль");
            }
        }
    }

    for (module, path) in graph.files.clone() {
        let text = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
        let ast = syn::parse_file(&text).with_context(|| path.display().to_string())?;
        if test_only(&ast.attrs) {
            continue;
        }
        if !package.shared {
            structure::file(&path, &module, &ast.items, &config.rules, report);
        }
        let role = if package.shared {
            None
        } else {
            Role::from_module(&module, &path)
        };
        let mut scanner = Scanner {
            role,
            methods: Methods::default(),
            owner: None,
            module: &module,
            file: &path,
            package,
            config,
            graph: &mut graph,
            report,
        };
        scanner.visit_file(&ast);
        if let Some(role) = role
            && !scanner.methods.entry_seen
        {
            report.error(
                &path,
                1,
                "ARCH012",
                format!("Отсутствует обязательный метод {}()", role.entry()),
            );
        }
    }
    graph.cycles(report);
    Ok(())
}

fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().segments.last().is_some_and(|s| s.ident == "test")
            || (a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
    })
}

struct Scanner<'a> {
    role: Option<Role>,
    methods: Methods,
    owner: Option<&'a syn::Type>,
    module: &'a Module,
    file: &'a Path,
    package: &'a Package,
    config: &'a Config,
    graph: &'a mut Graph,
    report: &'a mut Report,
}

impl Scanner<'_> {
    fn type_name(&mut self, ident: &syn::Ident) {
        let name = ident.to_string();
        if !name.starts_with(|c: char| c.is_ascii_uppercase()) || name.contains('_') {
            self.issue(
                ident.span(),
                "ARCH006",
                "Имя типа или варианта должно быть в UpperCamelCase",
            );
        }
    }

    fn issue(&mut self, span: Span, code: &'static str, message: impl Into<String>) {
        self.report
            .error(self.file, span.start().line, code, message);
    }

    fn import(&mut self, tree: &UseTree, prefix: &mut Module) {
        match tree {
            UseTree::Group(g) => {
                for item in &g.items {
                    self.import(item, prefix);
                }
            }
            UseTree::Path(p) => {
                prefix.push(p.ident.to_string());
                self.import(&p.tree, prefix);
                prefix.pop();
            }
            UseTree::Glob(g) => self.reference(prefix, g.span()),
            other => {
                let name = match other {
                    UseTree::Name(n) => &n.ident,
                    UseTree::Rename(r) => &r.ident,
                    _ => unreachable!(),
                };
                prefix.push(name.to_string());
                self.reference(prefix, name.span());
                prefix.pop();
            }
        }
    }

    fn reference(&mut self, path: &[String], span: Span) {
        let Some(first) = path.first() else {
            return;
        };
        let current = if self.package.shared {
            None
        } else {
            layer(self.module)
        };
        let policy = current.and_then(|name| self.config.layers.get(name));
        let mut target = match first.as_str() {
            "crate" => Vec::new(),
            "self" | "super" => self.module.clone(),
            _ => {
                let external = self.package.aliases.get(first).unwrap_or(first);
                if (current != Some("infrastructure")
                    && self.config.rules.infrastructure_only.contains(external))
                    || policy.is_some_and(|p| p.deny_external.contains(external))
                {
                    self.issue(
                        span,
                        "ARCH001",
                        format!("Крейт {external} запрещён в этом слое"),
                    );
                }
                return;
            }
        };
        for part in path {
            match part.as_str() {
                "crate" | "self" => {}
                "super" => {
                    target.pop();
                }
                _ => target.push(part.clone()),
            }
        }
        self.graph.link(self.module, &target, span.start().line);
        if current == Some("service")
            && layer(&target) == Some("service")
            && self.module.len() >= 3
            && !target.starts_with(self.module)
            && target.len() >= 3
        {
            self.issue(
                span,
                "ARCH013",
                format!(
                    "Доменный сервис не может зависеть от другого сервиса ({})",
                    path.join("::")
                ),
            );
        }
        if let Some(role) = self.role
            && matches!(
                (role, layer(&target)),
                (Role::Handler, Some("command")) | (Role::Fetcher, Some("query"))
            )
            && !target.starts_with(&self.module[..3])
            && target
                .iter()
                .skip(3)
                .any(|s| matches!(s.as_str(), "Handler" | "Fetcher" | "handler" | "fetcher"))
        {
            self.issue(
                span,
                "ARCH013",
                format!(
                    "Недопустимая зависимость от другого сценария ({})",
                    path.join("::")
                ),
            );
        }
        if let (Some(from), Some(policy), Some(to)) = (current, policy, layer(&target))
            && from != to
            && !policy.allow.iter().any(|s| s == to)
        {
            self.issue(
                span,
                "ARCH002",
                format!("Запрещена зависимость {from} → {to} ({})", path.join("::")),
            );
        }
    }

    fn check_call(&mut self, name: &syn::Ident) {
        if let Some(message) = self.role.and_then(|role| role.forbidden_call(name)) {
            self.issue(name.span(), "ARCH013", message);
        }
        let rules = &self.config.rules;
        if (rules.forbid_unwrap && name == "unwrap") || (rules.forbid_expect && name == "expect") {
            self.issue(
                name.span(),
                "ARCH003",
                format!("Вместо {name}() обработайте ошибку явно"),
            );
        }
    }
}

impl<'ast> Visit<'ast> for Scanner<'ast> {
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if test_only(&item.attrs) {
            return;
        }
        // Rust allows extra impl blocks outside the file declaring the type.
        if !self.package.shared
            && self.role.is_none()
            && let syn::Type::Path(ty) = item.self_ty.as_ref()
            && let Some(owner) = ty.path.segments.last()
            && matches!(
                (layer(self.module), owner.ident.to_string().as_str()),
                (Some("command"), "Handler")
                    | (Some("query"), "Fetcher")
                    | (Some("http"), "Action")
                    | (Some("listener"), "Listener" | "Handler")
            )
            && item.items.iter().any(|i| matches!(i, syn::ImplItem::Fn(_)))
        {
            self.issue(
                owner.ident.span(),
                "ARCH012",
                format!(
                    "Все методы {} должны находиться в файле самого компонента",
                    owner.ident
                ),
            );
        }
        let previous = self.owner.replace(&item.self_ty);
        visit::visit_item_impl(self, item);
        self.owner = previous;
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        match item {
            syn::Item::Struct(s) => self.type_name(&s.ident),
            syn::Item::Trait(t) => self.type_name(&t.ident),
            syn::Item::Type(t) => self.type_name(&t.ident),
            syn::Item::Enum(e) => {
                self.type_name(&e.ident);
                for variant in &e.variants {
                    self.type_name(&variant.ident);
                }
            }
            syn::Item::ExternCrate(c) => self.reference(&[c.ident.to_string()], c.ident.span()),
            syn::Item::Const(c)
                if c.ident
                    .to_string()
                    .chars()
                    .any(|ch| ch.is_ascii_lowercase()) =>
            {
                self.issue(
                    c.ident.span(),
                    "ARCH006",
                    "Имя константы должно быть в SCREAMING_SNAKE_CASE",
                );
            }
            _ => {}
        }
        visit::visit_item(self, item);
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        if !test_only(&item.attrs) {
            self.import(&item.tree, &mut Vec::new());
        }
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let parts: Module = path.segments.iter().map(|s| s.ident.to_string()).collect();
        self.reference(&parts, path.span());
        visit::visit_path(self, path);
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if !test_only(&item.attrs) {
            visit::visit_item_mod(self, item);
        }
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !test_only(&item.attrs) {
            let previous = self.owner.take();
            visit::visit_item_fn(self, item);
            self.owner = previous;
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !test_only(&item.attrs) {
            visit::visit_impl_item_fn(self, item);
        }
    }

    fn visit_signature(&mut self, sig: &'ast syn::Signature) {
        if let Some(role) = self.role
            && let Some(message) = self.methods.record(role, sig, self.owner)
        {
            self.issue(sig.ident.span(), "ARCH012", message);
        }
        if !structure::snake(&sig.ident.to_string()) {
            self.issue(
                sig.ident.span(),
                "ARCH006",
                "Имя функции должно быть в snake_case",
            );
        }
        visit::visit_signature(self, sig);
    }

    fn visit_expr_method_call(&mut self, expr: &'ast syn::ExprMethodCall) {
        self.check_call(&expr.method);
        visit::visit_expr_method_call(self, expr);
    }

    fn visit_expr_call(&mut self, expr: &'ast syn::ExprCall) {
        if let syn::Expr::Path(p) = expr.func.as_ref()
            && let Some(s) = p.path.segments.last()
        {
            self.check_call(&s.ident);
        }
        visit::visit_expr_call(self, expr);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if self.config.rules.forbid_panic
            && mac.path.segments.last().is_some_and(|s| s.ident == "panic")
        {
            self.issue(mac.span(), "ARCH003", "Запрещён panic! в рабочем коде");
        }
        visit::visit_macro(self, mac);
    }

    fn visit_field(&mut self, field: &'ast syn::Field) {
        if let Some(name) = &field.ident {
            let text = name.to_string();
            if !structure::snake(&text) {
                self.issue(name.span(), "ARCH006", "Имя поля должно быть в snake_case");
            }
            if text
                .split('_')
                .any(|part| self.config.rules.money_fields.iter().any(|f| f == part))
            {
                let mut floats = FloatType(false);
                floats.visit_type(&field.ty);
                if floats.0 {
                    self.issue(
                        name.span(),
                        "ARCH008",
                        format!("Для {name} используйте Decimal или целые единицы"),
                    );
                }
            }
        }
        visit::visit_field(self, field);
    }
}

struct FloatType(bool);
impl<'ast> Visit<'ast> for FloatType {
    fn visit_type_path(&mut self, ty: &'ast syn::TypePath) {
        self.0 |= ty
            .path
            .segments
            .last()
            .is_some_and(|s| s.ident == "f32" || s.ident == "f64");
        visit::visit_type_path(self, ty);
    }
}
