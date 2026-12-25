//! Prüft die zyklomatische Komplexität (McCabe-CC) produktiver Rust-Funktionen
//! analog `ai-batch-ui/tests/test_complexity.py` mit `syn` v3 (volle Rust-2024-Unterstützung).
//!
//! Grenzwerte:
//! - Einzelne Funktion/Methode: höchstens 7 (`MAX_BLOCK_CC`).
//! - Gesamtdurchschnitt über alle produktiven Funktionen: höchstens 2,11 (`MAX_AVERAGE_CC`).
//! - Moduldurchschnitt je Quelldatei mit Funktionen: höchstens 3,40 (`MAX_MODULE_AVERAGE_CC`).
//!
//! Hinweise zur Zählweise:
//! - `#[cfg(test)]`-Module und Testfunktionen werden ausgeschlossen.
//! - `?` (`Expr::Try`) wird analog zu Exceptions in Python/Radon bewusst nicht als
//!   Verzweigung gezählt.
//! - Closures zählen innerhalb der umschließenden Funktion mit; verschachtelte
//!   `fn`/`impl`/`mod`/`trait`-Definitionen werden als eigene Blöcke gemessen.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use syn::visit::{self, Visit};
use syn::{
    Attribute, BinOp, Block, Expr, ImplItemFn, ItemFn, ItemImpl, ItemMod, ItemTrait, PatGuard,
    TraitItemFn, Type,
};

const MAX_BLOCK_CC: usize = 7;
const MAX_AVERAGE_CC: f64 = 2.11;
const MAX_MODULE_AVERAGE_CC: f64 = 3.40;

#[derive(Debug, Clone)]
struct FunctionMetric {
    file: String,
    line: usize,
    name: String,
    cc: usize,
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn source_roots(root: &Path) -> Vec<PathBuf> {
    vec![
        root.join("crates/aibui-core/src"),
        root.join("apps/desktop/src-tauri/src"),
    ]
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let entries = fs::read_dir(dir).unwrap_or_else(|err| {
        panic!("Quellverzeichnis {} nicht lesbar: {err}", dir.display());
    });
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|s| s.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}

fn is_cfg_test(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|attr| {
        if !attr.path().is_ident("cfg") {
            return false;
        }
        let mut matched = false;
        let _ = attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("test") {
                matched = true;
            }
            Ok(())
        });
        matched
    })
}

fn type_label(ty: &Type) -> String {
    match ty {
        Type::Path(type_path) => type_path
            .path
            .segments
            .last()
            .map(|seg| seg.ident.to_string())
            .unwrap_or_else(|| "impl".to_string()),
        _ => "impl".to_string(),
    }
}

struct CcCounter {
    cc: usize,
}

impl CcCounter {
    fn of_block(block: &Block) -> usize {
        let mut counter = Self { cc: 1 };
        counter.visit_block(block);
        counter.cc
    }
}

impl<'ast> Visit<'ast> for CcCounter {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        match expr {
            Expr::If(_) | Expr::While(_) | Expr::ForLoop(_) | Expr::Loop(_) => {
                self.cc += 1;
                visit::visit_expr(self, expr);
            }
            Expr::Binary(bin) => {
                if matches!(bin.op, BinOp::And(_) | BinOp::Or(_)) {
                    self.cc += 1;
                }
                visit::visit_expr(self, expr);
            }
            Expr::Match(expr_match) => {
                self.cc += expr_match.arms.len().saturating_sub(1);
                visit::visit_expr_match(self, expr_match);
            }
            _ => visit::visit_expr(self, expr),
        }
    }

    fn visit_pat_guard(&mut self, pat_guard: &'ast PatGuard) {
        self.cc += 1;
        visit::visit_pat_guard(self, pat_guard);
    }

    fn visit_item_fn(&mut self, _node: &'ast ItemFn) {}
    fn visit_item_impl(&mut self, _node: &'ast ItemImpl) {}
    fn visit_item_mod(&mut self, _node: &'ast ItemMod) {}
    fn visit_item_trait(&mut self, _node: &'ast ItemTrait) {}
}

struct FileCollector {
    file: String,
    scope: Vec<String>,
    metrics: Vec<FunctionMetric>,
}

impl FileCollector {
    fn qualified_name(&self, leaf: &str) -> String {
        if self.scope.is_empty() {
            leaf.to_string()
        } else {
            format!("{}::{leaf}", self.scope.join("::"))
        }
    }

    fn record(&mut self, name: &str, line: usize, block: &Block) {
        self.metrics.push(FunctionMetric {
            file: self.file.clone(),
            line,
            name: self.qualified_name(name),
            cc: CcCounter::of_block(block),
        });
    }
}

impl<'ast> Visit<'ast> for FileCollector {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        self.scope.push(node.ident.to_string());
        visit::visit_item_mod(self, node);
        self.scope.pop();
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        self.scope.push(type_label(&node.self_ty));
        visit::visit_item_impl(self, node);
        self.scope.pop();
    }

    fn visit_item_trait(&mut self, node: &'ast ItemTrait) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        self.scope.push(node.ident.to_string());
        visit::visit_item_trait(self, node);
        self.scope.pop();
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        let name = node.sig.ident.to_string();
        let line = node.sig.ident.span().start().line;
        self.record(&name, line, &node.block);
        self.scope.push(name);
        visit::visit_block(self, &node.block);
        self.scope.pop();
    }

    fn visit_impl_item_fn(&mut self, node: &'ast ImplItemFn) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        let name = node.sig.ident.to_string();
        let line = node.sig.ident.span().start().line;
        self.record(&name, line, &node.block);
        self.scope.push(name);
        visit::visit_block(self, &node.block);
        self.scope.pop();
    }

    fn visit_trait_item_fn(&mut self, node: &'ast TraitItemFn) {
        if is_cfg_test(&node.attrs) {
            return;
        }
        if let Some(ref block) = node.default {
            let name = node.sig.ident.to_string();
            let line = node.sig.ident.span().start().line;
            self.record(&name, line, block);
            self.scope.push(name);
            visit::visit_block(self, block);
            self.scope.pop();
        }
    }
}

fn measure_workspace() -> Vec<FunctionMetric> {
    let root = workspace_root();
    let mut files = Vec::new();
    for src_dir in source_roots(&root) {
        if src_dir.exists() {
            collect_rs_files(&src_dir, &mut files);
        }
    }
    files.sort();
    assert!(!files.is_empty(), "Keine Rust-Quelldateien gefunden");

    let mut all_metrics = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let content = fs::read_to_string(&path).unwrap_or_else(|err| {
            panic!("Datei {rel} nicht lesbar: {err}");
        });
        let syntax = syn::parse_file(&content).unwrap_or_else(|err| {
            panic!("Syntaxfehler beim Parsen von {rel}: {err}");
        });
        let mut collector = FileCollector {
            file: rel,
            scope: Vec::new(),
            metrics: Vec::new(),
        };
        collector.visit_file(&syntax);
        all_metrics.extend(collector.metrics);
    }
    assert!(!all_metrics.is_empty(), "Keine Funktionen gemessen");
    all_metrics
}

fn module_averages(metrics: &[FunctionMetric]) -> BTreeMap<String, f64> {
    let mut grouped: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for item in metrics {
        let entry = grouped.entry(item.file.clone()).or_insert((0, 0));
        entry.0 += item.cc;
        entry.1 += 1;
    }
    grouped
        .into_iter()
        .map(|(file, (sum, count))| (file, sum as f64 / count as f64))
        .collect()
}

#[test]
fn no_function_exceeds_max_cyclomatic_complexity() {
    let metrics = measure_workspace();
    let offenders: Vec<String> = metrics
        .iter()
        .filter(|m| m.cc > MAX_BLOCK_CC)
        .map(|m| {
            format!(
                "{}:{}: {} — CC {} (erlaubt bis {MAX_BLOCK_CC})",
                m.file, m.line, m.name, m.cc
            )
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "Zyklomatische Komplexität zu hoch:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn average_and_module_cyclomatic_complexity_stay_low() {
    let metrics = measure_workspace();
    let total_cc: usize = metrics.iter().map(|m| m.cc).sum();
    let overall = total_cc as f64 / metrics.len() as f64;
    assert!(
        overall <= MAX_AVERAGE_CC,
        "Gesamtdurchschnitt CC {overall:.2} übersteigt {MAX_AVERAGE_CC:.2}"
    );

    let offenders: Vec<String> = module_averages(&metrics)
        .into_iter()
        .filter(|(_, avg)| *avg > MAX_MODULE_AVERAGE_CC)
        .map(|(file, avg)| {
            format!("{file}: Durchschnitt CC {avg:.2} (erlaubt bis {MAX_MODULE_AVERAGE_CC:.2})")
        })
        .collect();
    assert!(
        offenders.is_empty(),
        "Moduldurchschnitt der zyklomatischen Komplexität zu hoch:\n{}",
        offenders.join("\n")
    );
}

#[test]
fn complexity_report() {
    let mut metrics = measure_workspace();
    let total_cc: usize = metrics.iter().map(|m| m.cc).sum();
    let overall = total_cc as f64 / metrics.len() as f64;
    let averages = module_averages(&metrics);
    let (worst_file, worst_avg) = averages
        .iter()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .expect("mindestens ein Modul");

    metrics.sort_by(|a, b| {
        b.cc.cmp(&a.cc)
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
    });

    println!(
        "Funktionen gesamt: {} | Einzelmax: {} (Grenze {MAX_BLOCK_CC})",
        metrics.len(),
        metrics[0].cc
    );
    println!("Top 8 Funktionen:");
    for item in metrics.iter().take(8) {
        println!(
            "  CC {:2}  {}:{} {}",
            item.cc, item.file, item.line, item.name
        );
    }
    println!("Gesamtdurchschnitt: {overall:.2} (Grenze {MAX_AVERAGE_CC:.2})");
    println!(
        "Schlechtestes Modul: {worst_avg:.2} in {worst_file} (Grenze {MAX_MODULE_AVERAGE_CC:.2})"
    );
}

#[test]
fn counts_match_arm_guards_and_guard_boolean_ops() {
    let item: ItemFn = syn::parse_str(
        r#"
        fn sample(x: Option<i32>) -> i32 {
            match x {
                Some(v) if v > 0 && v < 10 => v,
                Some(v) if v == 0 => 1,
                _ => 0,
            }
        }
        "#,
    )
    .expect("synthetische Testfunktion muss parsbar sein");
    // 1 Basis + 2 zusätzliche Arms + 1 Guard + 1 `&&` im Guard + 1 Guard = 6
    assert_eq!(CcCounter::of_block(&item.block), 6);
}
