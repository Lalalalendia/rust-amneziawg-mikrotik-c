//! Syntax facts, not a Rust type checker. Adapted from the owner's FUUL audit.
//! The Python policy resolves paths and enforces a zero-debt gate.
#![forbid(unsafe_code)]
use proc_macro2::{Span, TokenStream, TokenTree};
use serde_json::{Value, json};
use std::io::{self, BufRead};
use syn::{Attribute, Expr, Item, Path, UseTree, spanned::Spanned, visit::Visit};

mod source_boundary;

fn identifiers(path: &Path) -> Vec<String> {
    path.segments.iter().map(|s| s.ident.to_string()).collect()
}

fn test_only(attrs: &[Attribute]) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg") && a.parse_args::<syn::Ident>().is_ok_and(|i| i == "test"))
    })
}

#[derive(Default)]
struct Complexity(usize);

impl<'ast> Visit<'ast> for Complexity {
    fn visit_expr(&mut self, expr: &'ast Expr) {
        self.0 += match expr {
            Expr::If(_) | Expr::ForLoop(_) | Expr::While(_) | Expr::Loop(_) | Expr::Try(_) => 1,
            Expr::Match(e) => {
                e.arms.len().saturating_sub(1) + e.arms.iter().filter(|a| a.guard.is_some()).count()
            }
            Expr::Binary(e) if matches!(e.op, syn::BinOp::And(_) | syn::BinOp::Or(_)) => 1,
            _ => 0,
        };
        syn::visit::visit_expr(self, expr);
    }

    fn visit_item_fn(&mut self, _: &'ast syn::ItemFn) {}
}

#[derive(Default)]
struct Facts {
    paths: Vec<Value>,
    functions: Vec<Value>,
    wildcards: Vec<Value>,
    public_api: usize,
    scope: Vec<String>,
    prefix: Vec<String>,
}

impl Facts {
    fn record_path(&mut self, path: Vec<String>, kind: &str, span: Span) {
        if path.len() > 1 || (kind != "path" && kind != "macro" && !path.is_empty()) {
            self.paths.push(json!({
                "path": path, "scope": self.scope,
                "kind": kind, "line": span.start().line,
            }));
        }
    }

    fn use_tree(&mut self, prefix: &[String], tree: &UseTree) {
        match tree {
            UseTree::Path(p) => {
                let mut next = prefix.to_vec();
                next.push(p.ident.to_string());
                self.use_tree(&next, &p.tree);
            }
            UseTree::Name(n) => {
                let mut path = prefix.to_vec();
                if n.ident != "self" {
                    path.push(n.ident.to_string());
                }
                self.record_path(path, "use", n.span());
            }
            UseTree::Rename(n) => {
                let mut path = prefix.to_vec();
                if n.ident != "self" {
                    path.push(n.ident.to_string());
                }
                self.record_path(path, "use", n.span());
            }
            UseTree::Glob(g) => {
                self.wildcards.push(json!({
                    "scope": self.scope, "path": prefix,
                    "line": g.span().start().line,
                }));
                self.record_path(prefix.to_vec(), "glob", g.span());
            }
            UseTree::Group(g) => {
                for item in &g.items {
                    self.use_tree(prefix, item);
                }
            }
        }
    }

    fn function(&mut self, name: String, span: Span, body: &syn::Block, public: bool) {
        let mut complexity = Complexity(1);
        complexity.visit_block(body);
        let mut full = self.scope.clone();
        full.extend(self.prefix.clone());
        full.push(name);
        self.functions.push(json!({
            "name": full.join("::"),
            "line": span.start().line,
            "lines": span.end().line.saturating_sub(span.start().line) + 1,
            "complexity": complexity.0,
        }));
        self.public_api += usize::from(public);
    }

    // Macro bodies are opaque to syn's AST. Scan explicit qualified paths in
    // token trees, including nested groups, without pretending to expand macros.
    fn macro_paths(&mut self, tokens: TokenStream) {
        let items: Vec<_> = tokens.into_iter().collect();
        let mut i = 0;
        while i < items.len() {
            if let TokenTree::Group(g) = &items[i] {
                self.macro_paths(g.stream());
            }
            if let TokenTree::Ident(first) = &items[i] {
                let mut path = vec![first.to_string()];
                let mut j = i + 1;
                while j + 2 < items.len() {
                    if !matches!(&items[j], TokenTree::Punct(p) if p.as_char() == ':')
                        || !matches!(&items[j + 1], TokenTree::Punct(p) if p.as_char() == ':')
                    {
                        break;
                    }
                    let TokenTree::Ident(next) = &items[j + 2] else {
                        break;
                    };
                    path.push(next.to_string());
                    j += 3;
                }
                self.record_path(path, "macro", first.span());
                i = j;
            } else {
                i += 1;
            }
        }
    }
}

impl<'ast> Visit<'ast> for Facts {
    fn visit_item(&mut self, item: &'ast Item) {
        let attrs = match item {
            Item::Fn(i) => &i.attrs,
            Item::Mod(i) => &i.attrs,
            Item::Use(i) => &i.attrs,
            Item::Impl(i) => &i.attrs,
            _ => return syn::visit::visit_item(self, item),
        };
        if !test_only(attrs) {
            syn::visit::visit_item(self, item);
        }
    }

    fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
        if let Some((_, items)) = &item.content {
            self.scope.push(item.ident.to_string());
            for item in items {
                self.visit_item(item);
            }
            self.scope.pop();
        }
    }

    fn visit_item_use(&mut self, item: &'ast syn::ItemUse) {
        self.use_tree(&[], &item.tree);
        if matches!(item.vis, syn::Visibility::Public(_)) {
            self.public_api += 1;
        }
    }

    fn visit_path(&mut self, path: &'ast Path) {
        self.record_path(identifiers(path), "path", path.span());
        syn::visit::visit_path(self, path);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.record_path(identifiers(&mac.path), "macro", mac.path.span());
        self.macro_paths(mac.tokens.clone());
    }

    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        self.function(
            item.sig.ident.to_string(),
            item.span(),
            &item.block,
            matches!(item.vis, syn::Visibility::Public(_)),
        );
        syn::visit::visit_item_fn(self, item);
    }

    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        let typ = match item.self_ty.as_ref() {
            syn::Type::Path(p) => identifiers(&p.path).join("::"),
            _ => String::from("<impl>"),
        };
        let name = item
            .trait_
            .as_ref()
            .map(|(_, p, _)| format!("{typ} as {}", identifiers(p).join("::")))
            .unwrap_or(typ);
        self.prefix.push(name);
        syn::visit::visit_item_impl(self, item);
        self.prefix.pop();
    }

    fn visit_trait_item_fn(&mut self, item: &'ast syn::TraitItemFn) {
        if test_only(&item.attrs) {
            return;
        }
        if let Some(body) = &item.default {
            self.function(item.sig.ident.to_string(), item.span(), body, false);
        }
        syn::visit::visit_trait_item_fn(self, item);
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if test_only(&item.attrs) {
            return;
        }
        self.function(
            item.sig.ident.to_string(),
            item.span(),
            &item.block,
            matches!(item.vis, syn::Visibility::Public(_)),
        );
        syn::visit::visit_impl_item_fn(self, item);
    }
}

fn inspect(source: &str) -> syn::Result<Value> {
    let file = syn::parse_file(source)?;
    let mut facts = Facts::default();
    facts.visit_file(&file);
    Ok(json!({
        "paths": facts.paths, "functions": facts.functions,
        "wildcards": facts.wildcards, "public_api": facts.public_api,
        "source_boundaries": source_boundary::inspect(&file),
    }))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let line = line?;
        let source: String = serde_json::from_str(&line)?;
        let result = match inspect(&source) {
            Ok(facts) => json!({"ok": true, "facts": facts}),
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        };
        println!("{result}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_imports_and_direct_paths() {
        let result = inspect("use crate::{a::{Thing, other::Item}, b as alias}; pub use super::c::*; fn run(){crate::d::call(); m!(crate::e::call());}").unwrap();
        let paths = result["paths"].as_array().unwrap();
        for wanted in ["a", "b", "c", "d", "e"] {
            assert!(paths.iter().any(|p| p["path"][1] == wanted), "{wanted}");
        }
        assert_eq!(result["wildcards"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn ignores_test_only_dependency_and_counts_branches() {
        let result = inspect("#[cfg(test)] mod tests { use crate::hidden::*; } fn run(a:bool) { if a && a { loop { break; } } }").unwrap();
        assert_eq!(result["wildcards"], json!([]));
        assert_eq!(result["functions"][0]["complexity"], 4);
    }
}
