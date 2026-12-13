use awg_proxy_rust::config::cps::{MAX_TEMPLATE_TEXT_BYTES, TemplateShape, validate_template};
use awg_proxy_rust::config::error::ErrorKind;

#[test]
fn shared_reference_cases() {
    let fixture = include_str!("fixtures/cps_admission.tsv");
    let mut count = 0;
    for line in fixture.lines().skip(1) {
        let row: [&str; 4] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let actual = match validate_template("AWG_I1", row[1]) {
            Ok(shape) => format!(
                "ok|{}|{}|{}",
                shape.segments, shape.output_bytes, shape.static_bytes
            ),
            Err(_) => "reject".to_owned(),
        };
        assert_eq!(actual, row[3], "{}", row[0]);
        count += 1;
    }
    assert_eq!(count, 53);
}

#[test]
fn template_source_is_bounded_even_for_whitespace() {
    let source = " ".repeat(MAX_TEMPLATE_TEXT_BYTES - 3) + "<c>";
    assert_eq!(
        validate_template("AWG_I1", &source),
        Ok(TemplateShape {
            segments: 1,
            output_bytes: 4,
            static_bytes: 0,
        })
    );
    let error = validate_template("AWG_I1", &format!(" {source}")).unwrap_err();
    assert_eq!(error.kind, ErrorKind::OutOfRange);
}

#[test]
fn arbitrary_unicode_and_nested_tags_are_rejected() {
    for input in [
        "<r １>",
        "<b 0xéé>",
        "<t\0>",
        "<<c>>",
        "<c><",
        "<b 0x01>text",
    ] {
        assert!(validate_template("AWG_I1", input).is_err());
    }
}

#[test]
fn outer_and_inner_ascii_whitespace() {
    let shape = validate_template("AWG_I1", "\n\r\t<r\t8>\n<c> ").unwrap();
    assert_eq!(shape.segments, 2);
    assert_eq!(shape.output_bytes, 12);
}
