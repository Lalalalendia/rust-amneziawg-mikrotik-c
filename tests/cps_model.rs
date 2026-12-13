//! Synthetic offline tests only. No sockets or production entropy assumptions.

use awg_proxy_rust::config::cps::{compile_template, validate_template};
use awg_proxy_rust::config::cps_render::{RenderContext, RenderError, render_into};

const CONTEXT: RenderContext = RenderContext {
    timestamp: 0x1234_5678,
    counter: 0x1020_3040,
};

fn sequence() -> impl FnMut(&mut [u8]) -> Result<(), ()> {
    let mut source = (0..=u8::MAX).cycle();
    move |output| {
        for byte in output {
            *byte = source.next().unwrap();
        }
        Ok(())
    }
}

#[test]
fn compilation_and_validation_share_all_fixture_decisions() {
    for line in include_str!("fixtures/cps_admission.tsv").lines().skip(1) {
        let row: [&str; 4] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let checked = validate_template("AWG_I1", row[1]);
        let compiled = compile_template("AWG_I1", row[1]);
        assert_eq!(compiled.map(|value| value.shape()), checked, "{}", row[0]);
    }
}

#[test]
fn static_and_integer_fields_have_exact_byte_order() {
    let compiled = compile_template("AWG_I1", "<b 0xaAbB><t><c><dz 3>").unwrap();
    let mut output = [0xff; 16];
    let length = render_into(&compiled, CONTEXT, &mut output, sequence()).unwrap();
    assert_eq!(length, 13);
    assert_eq!(
        &output[..length],
        &[
            0xaa, 0xbb, 0x12, 0x34, 0x56, 0x78, 0x40, 0x30, 0x20, 0x10, 0, 0, 0
        ]
    );
    assert_eq!(&output[length..], &[0xff; 3]);
    assert!(!format!("{compiled:?}").contains("aAbB"));
}

#[test]
fn static_content_at_maximum_size() {
    let source = format!("<b 0x{}>", "Ab".repeat(1500));
    let compiled = compile_template("AWG_I1", &source).unwrap();
    let mut output = [0; 1500];
    assert_eq!(
        render_into(&compiled, CONTEXT, &mut output, sequence()),
        Ok(1500)
    );
    assert_eq!(output, [0xab; 1500]);
}

#[test]
fn mixed_fields_respect_lengths_and_character_sets() {
    let compiled = compile_template("AWG_I1", "<b 0xDEAD><rc 8><t><rd 4>").unwrap();
    let mut output = [0; 18];
    assert_eq!(
        render_into(&compiled, CONTEXT, &mut output, sequence()),
        Ok(18)
    );
    assert_eq!(output[..2], [0xde, 0xad]);
    assert!(output[2..10].iter().all(u8::is_ascii_alphabetic));
    assert_eq!(output[10..14], CONTEXT.timestamp.to_be_bytes());
    assert!(output[14..18].iter().all(u8::is_ascii_digit));
}

#[test]
fn empty_source_fields_and_raw_bytes() {
    let compiled = compile_template("AWG_I1", "<b 0xAABB><d><ds><r 4><c>").unwrap();
    let mut output = [0; 10];
    assert_eq!(
        render_into(&compiled, CONTEXT, &mut output, sequence()),
        Ok(10)
    );
    assert_eq!(compiled.shape().segments, 3);
    assert_eq!(output[..6], [0xaa, 0xbb, 0, 1, 2, 3]);
    assert_eq!(output[6..], CONTEXT.counter.to_le_bytes());
}

#[test]
fn letters_and_digits_cover_their_complete_alphabets() {
    let compiled = compile_template("AWG_I1", "<rc 1000><rd 400>").unwrap();
    let mut output = [0; 1400];
    render_into(&compiled, CONTEXT, &mut output, sequence()).unwrap();
    assert!(output[..1000].iter().all(u8::is_ascii_alphabetic));
    assert!(output[1000..].iter().all(u8::is_ascii_digit));
    for byte in b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ" {
        assert!(output[..1000].contains(byte));
    }
    for byte in b"0123456789" {
        assert!(output[1000..].contains(byte));
    }
}

#[test]
fn entropy_is_taken_from_the_supplied_source() {
    let compiled = compile_template("AWG_I1", "<r 16><rc 8><rd 8><t><c>").unwrap();
    let mut first = [0; 40];
    let mut second = [0; 40];
    let mut source = sequence();
    render_into(&compiled, CONTEXT, &mut first, &mut source).unwrap();
    render_into(&compiled, CONTEXT, &mut second, &mut source).unwrap();
    assert_ne!(first[..32], second[..32]);
    assert_eq!(first[32..], second[32..]);
    render_into(&compiled, CONTEXT, &mut second, sequence()).unwrap();
    assert_eq!(first, second);
}

#[test]
fn insufficient_buffer_does_not_modify_output() {
    let compiled = compile_template("AWG_I1", "<b 0xAABB><r 4>").unwrap();
    let mut output = [0x55; 5];
    assert_eq!(
        render_into(&compiled, CONTEXT, &mut output, sequence()),
        Err(RenderError::BufferTooSmall)
    );
    assert_eq!(output, [0x55; 5]);
}

#[test]
fn failed_entropy_clears_the_intended_region() {
    let compiled = compile_template("AWG_I1", "<b 0xAABB><r 4><c>").unwrap();
    let mut output = [0x55; 12];
    let result = render_into(&compiled, CONTEXT, &mut output, |buffer| {
        buffer[0] = 0xff;
        Err::<(), ()>(())
    });
    assert_eq!(result, Err(RenderError::EntropyUnavailable));
    assert_eq!(output[..10], [0; 10]);
    assert_eq!(output[10..], [0x55; 2]);
}

#[test]
fn unusable_entropy_source_cannot_loop_forever() {
    let compiled = compile_template("AWG_I1", "<rc 8>").unwrap();
    let mut calls = 0;
    let mut output = [0x55; 8];
    let result = render_into(&compiled, CONTEXT, &mut output, |buffer| {
        calls += 1;
        buffer.fill(255);
        Ok::<(), ()>(())
    });
    assert_eq!(result, Err(RenderError::EntropyBudgetExceeded));
    assert_eq!(calls, 12);
    assert_eq!(output, [0; 8]);
}

#[test]
fn large_static_content_preserves_each_byte() {
    let source = format!("<b 0x{}>", "0123456789ABCDEF".repeat(25));
    let compiled = compile_template("AWG_I1", &source).unwrap();
    let mut output = [0; 200];
    render_into(&compiled, CONTEXT, &mut output, sequence()).unwrap();
    for chunk in output.chunks_exact(8) {
        assert_eq!(chunk, &[1, 35, 69, 103, 137, 171, 205, 239]);
    }
}
