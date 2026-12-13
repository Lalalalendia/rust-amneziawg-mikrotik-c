//! Validate CPS input and compute its size only; no byte generation or I/O.

use super::error::{ConfigError, ErrorKind};

pub const MAX_TEMPLATE_TEXT_BYTES: usize = 8192;
pub const MAX_TEMPLATE_TAGS: usize = 32;
pub const MAX_TEMPLATE_OUTPUT_BYTES: usize = 1500;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TemplateShape {
    pub segments: usize,
    pub output_bytes: usize,
    pub static_bytes: usize,
}

fn static_size(value: &str) -> Option<usize> {
    let value = value.trim_start_matches([' ', '\t']);
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    if hex.is_empty() || hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(hex.len() / 2)
}

fn numeric_size(value: &str) -> Option<usize> {
    let digits = value.trim_start_matches([' ', '\t']);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let size = digits.parse::<usize>().ok()?;
    (size > 0).then_some(size)
}

fn segment_shape(tag: &str) -> Option<(usize, usize)> {
    match tag {
        "t" | "c" => return Some((4, 0)),
        "d" | "ds" => return Some((0, 0)),
        _ => {}
    }
    if let Some(value) = tag.strip_prefix('b') {
        return static_size(value).map(|size| (size, size));
    }
    let value = tag
        .strip_prefix("rc")
        .or_else(|| tag.strip_prefix("rd"))
        .or_else(|| tag.strip_prefix("dz"))
        .or_else(|| tag.strip_prefix('r'))?;
    numeric_size(value).map(|size| (size, 0))
}

/// Pure admission of a template's syntax and prospective output size.
/// Never allocate or generate output bytes from the template.
pub fn validate_template(field: &'static str, input: &str) -> Result<TemplateShape, ConfigError> {
    let invalid = ConfigError::new(field, ErrorKind::Invalid);
    let bounds = ConfigError::new(field, ErrorKind::OutOfRange);
    if input.len() > MAX_TEMPLATE_TEXT_BYTES {
        return Err(bounds);
    }
    let mut remaining = input;
    let mut tags = 0;
    let mut shape = TemplateShape::default();
    loop {
        remaining = remaining.trim_start_matches([' ', '\t', '\r', '\n']);
        if remaining.is_empty() {
            break;
        }
        let (tag, rest) = remaining
            .strip_prefix('<')
            .and_then(|value| value.split_once('>'))
            .ok_or(invalid)?;
        tags += 1;
        if tags > MAX_TEMPLATE_TAGS {
            return Err(bounds);
        }
        let (bytes, fixed) = segment_shape(tag).ok_or(invalid)?;
        shape.output_bytes = shape.output_bytes.checked_add(bytes).ok_or(bounds)?;
        if shape.output_bytes > MAX_TEMPLATE_OUTPUT_BYTES {
            return Err(bounds);
        }
        shape.static_bytes += fixed;
        shape.segments += usize::from(bytes != 0);
        remaining = rest;
    }
    if shape.segments == 0 {
        return Err(invalid);
    }
    Ok(shape)
}
