use std::collections::BTreeMap;

use awg_proxy_rust::config::compatibility::CompatibilityInputs;
use awg_proxy_rust::config::error::ErrorKind;
use awg_proxy_rust::config::fallback::FallbackChain;
use awg_proxy_rust::config::input::ConfigInput;
use awg_proxy_rust::config::number::NumberRange;
use awg_proxy_rust::config::templates::TemplateInputs;

fn snapshot(items: &[(&str, &str)]) -> BTreeMap<String, String> {
    items
        .iter()
        .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
        .collect()
}

fn add_stage(values: &mut BTreeMap<String, String>, prefix: &str) {
    for (suffix, value) in [
        ("H1", "1-10"),
        ("H2", "20"),
        ("H3", "30"),
        ("H4", "40"),
        ("S1", "12"),
        ("S2", "12"),
    ] {
        values.insert(format!("{prefix}_{suffix}"), value.to_owned());
    }
}

#[test]
fn no_fallback_stages_by_default() {
    let values = snapshot(&[]);
    let chain = FallbackChain::parse(&ConfigInput::new(&values)).unwrap();
    assert!(chain.stages.iter().all(Option::is_none));
}

#[test]
fn all_three_stages_are_distinct() {
    let mut values = snapshot(&[]);
    for prefix in ["AWG_FB", "AWG_FB2", "AWG_FB3"] {
        add_stage(&mut values, prefix);
    }
    values.insert("AWG_FB2_S3".to_owned(), "24".to_owned());
    values.insert("AWG_FB3_HP".to_owned(), "1".to_owned());
    values.insert("AWG_FB_RANDOM_TRAILERS".to_owned(), "on".to_owned());
    values.insert("AWG_FB3_I5".to_owned(), "raw-template-marker".to_owned());
    let chain = FallbackChain::parse(&ConfigInput::new(&values)).unwrap();
    let first = chain.stages[0].as_ref().unwrap();
    let second = chain.stages[1].as_ref().unwrap();
    let third = chain.stages[2].as_ref().unwrap();
    assert_eq!(first.headers[0], NumberRange { low: 1, high: 10 });
    assert_eq!(first.padding, [12, 12, 0, 0]);
    assert!(first.random_trailers);
    assert_eq!(second.padding, [12, 12, 24, 0]);
    assert!(!second.header_protection_requested);
    assert!(third.header_protection_requested);
    assert_eq!(third.templates.values[4], Some("raw-template-marker"));
    assert!(!format!("{chain:?}").contains("raw-template-marker"));
}

#[test]
fn inactive_stage_and_gap_are_errors() {
    let values = snapshot(&[("AWG_FB_S1", "1")]);
    let error = FallbackChain::parse(&ConfigInput::new(&values)).unwrap_err();
    assert_eq!(error.field, "AWG_FB_H1");
    assert_eq!(error.kind, ErrorKind::Missing);
    let mut values = snapshot(&[]);
    add_stage(&mut values, "AWG_FB2");
    let error = FallbackChain::parse(&ConfigInput::new(&values)).unwrap_err();
    assert_eq!(error.field, "AWG_FB_H1");
}

#[test]
fn active_stage_requires_all_mandatory_fields() {
    for field in [
        "AWG_FB_S1",
        "AWG_FB_S2",
        "AWG_FB_H2",
        "AWG_FB_H3",
        "AWG_FB_H4",
    ] {
        let mut values = snapshot(&[]);
        add_stage(&mut values, "AWG_FB");
        values.remove(field);
        let error = FallbackChain::parse(&ConfigInput::new(&values)).unwrap_err();
        assert_eq!(error.field, field);
        assert_eq!(error.kind, ErrorKind::Missing);
    }
}

#[test]
fn primary_templates_are_captured_not_executed() {
    let values = snapshot(&[("AWG_I1", "template-marker"), ("AWG_I3", "")]);
    let templates = TemplateInputs::primary(&ConfigInput::new(&values));
    assert_eq!(
        templates.values,
        [Some("template-marker"), None, None, None, None]
    );
    assert!(!format!("{templates:?}").contains("template-marker"));
}

#[test]
fn compatibility_inputs_report_presence_only() {
    let values = snapshot(&[
        ("AWG_REKEY_AFTER", "secret-marker"),
        ("AWG_CONTENT_PADDING", "secret-marker"),
        ("AWG_REJECT_AFTER", "149-200"),
    ]);
    let flags = CompatibilityInputs::parse(&ConfigInput::new(&values));
    assert_eq!(flags.not_emulated, [true, false, false, false, true]);
    assert!(flags.reject_after_present);
    assert!(flags.reject_after_below_reference_warning);
    assert!(!format!("{flags:?}").contains("secret-marker"));
    for value in ["150", "not-a-number", ""] {
        let values = snapshot(&[("AWG_REJECT_AFTER", value)]);
        let flags = CompatibilityInputs::parse(&ConfigInput::new(&values));
        assert!(!flags.reject_after_below_reference_warning);
        assert_eq!(flags.reject_after_present, !value.is_empty());
    }
}
