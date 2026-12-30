use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use crate::Report;

pub type Module = Vec<String>;

#[derive(Default)]
pub struct Graph {
    pub files: BTreeMap<Module, PathBuf>,
    edges: BTreeMap<Module, BTreeMap<Module, usize>>,
}

impl Graph {
    pub fn link(&mut self, from: &Module, path: &[String], line: usize) {
        // The last segments can be a type and its associated function.
        let mut to = path;
        while !to.is_empty() {
            if self.files.contains_key(to) {
                // A reference to a parent's re-export (super::Command) does not
                // identify a dependency on the parent module's implementation.
                if !from.starts_with(to) {
                    self.edges
                        .entry(from.clone())
                        .or_default()
                        .entry(to.to_vec())
                        .or_insert(line);
                }
                break;
            }
            to = &to[..to.len() - 1];
        }
    }

    pub fn cycles(&self, report: &mut Report) {
        let mut seen = BTreeSet::new();
        let mut stack = Vec::new();
        for module in self.edges.keys() {
            self.visit(module, &mut seen, &mut stack, report);
        }
    }

    fn visit<'a>(
        &'a self,
        module: &'a Module,
        seen: &mut BTreeSet<&'a Module>,
        stack: &mut Vec<&'a Module>,
        report: &mut Report,
    ) {
        if !seen.insert(module) {
            return;
        }
        stack.push(module);
        if let Some(targets) = self.edges.get(module) {
            for (to, line) in targets {
                if let Some(start) = stack.iter().position(|m| *m == to) {
                    let cycle = stack[start..]
                        .iter()
                        .copied()
                        .chain([to])
                        .map(|m| m.join("::"))
                        .collect::<Vec<_>>()
                        .join(" → ");
                    report.error(
                        &self.files[module],
                        *line,
                        "ARCH011",
                        format!("Цикл модулей: {cycle}"),
                    );
                } else {
                    self.visit(to, seen, stack, report);
                }
            }
        }
        stack.pop();
    }
}
