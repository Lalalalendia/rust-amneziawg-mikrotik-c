//! Detect source redirection that the file-module graph does not model.

use serde_json::{Value, json};
use syn::{Attribute, Macro, Meta, Token, punctuated::Punctuated, spanned::Spanned, visit::Visit};

#[derive(Default)]
struct Boundaries {
    findings: Vec<Value>,
}

impl Boundaries {
    fn record(&mut self, kind: &str, line: usize) {
        self.findings.push(json!({"kind": kind, "line": line}));
    }

    fn check_meta(&mut self, meta: &Meta) {
        if meta.path().is_ident("path") {
            self.record("custom-module-path", meta.span().start().line);
            return;
        }
        if !meta.path().is_ident("cfg_attr") {
            return;
        }
        let Meta::List(list) = meta else {
            self.record("unparsed-cfg-attr", meta.span().start().line);
            return;
        };
        let parser = Punctuated::<Meta, Token![,]>::parse_terminated;
        match list.parse_args_with(parser) {
            Ok(items) if items.len() >= 2 => {
                // The first meta is the condition, not an applied attribute.
                for attribute in items.iter().skip(1) {
                    self.check_meta(attribute);
                }
            }
            _ => self.record("unparsed-cfg-attr", meta.span().start().line),
        }
    }
}

impl<'ast> Visit<'ast> for Boundaries {
    fn visit_attribute(&mut self, attribute: &'ast Attribute) {
        self.check_meta(&attribute.meta);
        syn::visit::visit_attribute(self, attribute);
    }

    fn visit_macro(&mut self, item: &'ast Macro) {
        if item
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "include")
        {
            self.record("source-include", item.span().start().line);
        }
        syn::visit::visit_macro(self, item);
    }
}

pub(crate) fn inspect(file: &syn::File) -> Vec<Value> {
    let mut boundaries = Boundaries::default();
    // Visit all syntactically present items, including inactive cfg branches.
    // The dependency metric visitor has a different test-only filtering rule.
    boundaries.visit_file(file);
    boundaries.findings
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(source: &str) -> Vec<String> {
        inspect(&syn::parse_file(source).unwrap())
            .iter()
            .map(|finding| finding["kind"].as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn direct_and_nested_conditional_paths_are_found() {
        let source = r#"
#[path = "elsewhere.rs"] mod a;
#[cfg_attr(unix, path = "other.rs")] mod b;
#[cfg_attr(test, cfg_attr(unix, path = "nested.rs"))] mod c;
"#;
        assert_eq!(
            kinds(source),
            [
                "custom-module-path",
                "custom-module-path",
                "custom-module-path"
            ]
        );
    }

    #[test]
    fn direct_include_calls_are_found_even_in_test_only_items() {
        let source = r#"
include!("external.rs");
#[cfg(test)] mod tests {
    fn f() { let _ = core::include!("sample.rs"); }
}
"#;
        assert_eq!(kinds(source), ["source-include", "source-include"]);
    }

    #[test]
    fn ordinary_modules_attributes_and_data_includes_are_allowed() {
        let source = r#"
#[cfg_attr(unix, allow(dead_code))] mod normal;
const TEXT: &str = include_str!("notes.txt");
const BYTES: &[u8] = include_bytes!("fixture.bin");
const MESSAGE: &str = "path and include!()";
"#;
        assert!(kinds(source).is_empty());
    }
}
