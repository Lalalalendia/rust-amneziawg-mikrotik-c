//! Shared bounded syntax admission and immutable compiled template model.

use std::fmt;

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

#[derive(Clone, Copy)]
pub(super) enum Segment<'a> {
    Empty,
    StaticHex(&'a str),
    RandomBytes(usize),
    RandomLetters(usize),
    RandomDigits(usize),
    Zeros(usize),
    Timestamp,
    Counter,
}

impl Segment<'_> {
    pub(super) fn output_bytes(self) -> usize {
        match self {
            Self::Empty => 0,
            Self::StaticHex(hex) => hex.len() / 2,
            Self::RandomBytes(size)
            | Self::RandomLetters(size)
            | Self::RandomDigits(size)
            | Self::Zeros(size) => size,
            Self::Timestamp | Self::Counter => 4,
        }
    }

    fn static_bytes(self) -> usize {
        match self {
            Self::StaticHex(hex) => hex.len() / 2,
            _ => 0,
        }
    }
}

/// A checked, immutable model borrowing its static text. No heap allocation.
/// Raw segment contents are not exposed through Debug.
pub struct CompiledTemplate<'a> {
    segments: [Segment<'a>; MAX_TEMPLATE_TAGS],
    shape: TemplateShape,
}

impl fmt::Debug for CompiledTemplate<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledTemplate")
            .field("shape", &self.shape)
            .finish_non_exhaustive()
    }
}

impl<'a> CompiledTemplate<'a> {
    pub const fn shape(&self) -> TemplateShape {
        self.shape
    }

    pub(super) fn segments(&self) -> &[Segment<'a>] {
        &self.segments[..self.shape.segments]
    }
}

fn static_hex(value: &str) -> Option<&str> {
    let value = value.trim_start_matches([' ', '\t']);
    let hex = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))?;
    if hex.is_empty() || hex.len() % 2 != 0 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(hex)
}

fn numeric_size(value: &str) -> Option<usize> {
    let digits = value.trim_start_matches([' ', '\t']);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let size = digits.parse::<usize>().ok()?;
    (size > 0).then_some(size)
}

fn segment(tag: &str) -> Option<Segment<'_>> {
    match tag {
        "t" => return Some(Segment::Timestamp),
        "c" => return Some(Segment::Counter),
        "d" | "ds" => return Some(Segment::Empty),
        _ => {}
    }
    if let Some(value) = tag.strip_prefix('b') {
        return static_hex(value).map(Segment::StaticHex);
    }
    if let Some(value) = tag.strip_prefix("rc") {
        return numeric_size(value).map(Segment::RandomLetters);
    }
    if let Some(value) = tag.strip_prefix("rd") {
        return numeric_size(value).map(Segment::RandomDigits);
    }
    if let Some(value) = tag.strip_prefix("dz") {
        return numeric_size(value).map(Segment::Zeros);
    }
    numeric_size(tag.strip_prefix('r')?).map(Segment::RandomBytes)
}

fn parse_template<'a>(
    field: &'static str,
    input: &'a str,
    mut visit: impl FnMut(Segment<'a>),
) -> Result<TemplateShape, ConfigError> {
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
        let segment = segment(tag).ok_or(invalid)?;
        let bytes = segment.output_bytes();
        shape.output_bytes = shape.output_bytes.checked_add(bytes).ok_or(bounds)?;
        if shape.output_bytes > MAX_TEMPLATE_OUTPUT_BYTES {
            return Err(bounds);
        }
        shape.static_bytes += segment.static_bytes();
        if bytes != 0 {
            visit(segment);
            shape.segments += 1;
        }
        remaining = rest;
    }
    if shape.segments == 0 {
        return Err(invalid);
    }
    Ok(shape)
}

/// Validate without storing segments or generating bytes.
pub fn validate_template(field: &'static str, input: &str) -> Result<TemplateShape, ConfigError> {
    parse_template(field, input, |_| {})
}

/// Compile through the same parser as startup validation. No duplicate grammar.
pub fn compile_template<'a>(
    field: &'static str,
    input: &'a str,
) -> Result<CompiledTemplate<'a>, ConfigError> {
    let mut segments = [Segment::Empty; MAX_TEMPLATE_TAGS];
    let mut count = 0;
    let shape = parse_template(field, input, |segment| {
        segments[count] = segment;
        count += 1;
    })?;
    Ok(CompiledTemplate { segments, shape })
}
