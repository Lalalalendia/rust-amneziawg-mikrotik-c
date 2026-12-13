//! Offline resource measurements using only synthetic static text.

use std::hint::black_box;
use std::time::Instant;

use awg_proxy_rust::config::cps::{compile_template, validate_template};
use awg_proxy_rust::config::cps_render::{RenderContext, render_into};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [flag, operation, size, count] = args.as_slice() else {
        return Err("invalid measurement arguments".into());
    };
    if flag != "--alloc" {
        return Err("invalid measurement mode".into());
    }
    let size: usize = size.parse()?;
    if ![64, 1500].contains(&size) {
        return Err("unsupported measurement size".into());
    }
    let count = match count.as_str() {
        "0001" => 1,
        "1000" => 1000,
        _ => return Err("unsupported measurement count".into()),
    };
    let source = format!("<b 0x{}>", "ab".repeat(size));
    let compiled = compile_template("AWG_I1", &source)?;
    let mut output = [0; 1500];
    let context = RenderContext {
        timestamp: 0,
        counter: 0,
    };
    let mut checksum = 0u64;
    let start = Instant::now();
    for _ in 0..count {
        let value = match operation.as_str() {
            "validate" => validate_template("AWG_I1", black_box(&source))?.output_bytes,
            "compile" => {
                compile_template("AWG_I1", black_box(&source))?
                    .shape()
                    .output_bytes
            }
            "render" => {
                let length = render_into(
                    black_box(&compiled),
                    context,
                    black_box(&mut output),
                    |_| Ok::<(), ()>(()),
                )?;
                length + usize::from(black_box(output[0]))
            }
            _ => return Err("unsupported operation".into()),
        };
        checksum += u64::try_from(black_box(value))?;
    }
    let elapsed = start.elapsed().as_nanos();
    println!("{operation}\t{size}\t{count}\t{elapsed}\t{checksum}");
    Ok(())
}
