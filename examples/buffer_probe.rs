//! Offline resource measurements over ordinary synthetic storage.

use std::hint::black_box;
use std::time::Instant;

use awg_proxy_rust::buffer::{BufferError, PacketWindow};

const SIZES: [usize; 4] = [64, 512, 1756, 4096];

#[derive(Clone, Copy)]
enum Operation {
    Trim,
    Edit,
    Reset,
}

impl Operation {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "trim" => Some(Self::Trim),
            "edit" => Some(Self::Edit),
            "reset" => Some(Self::Reset),
            _ => None,
        }
    }

    fn sample(self, storage: &mut [u8]) -> Result<usize, BufferError> {
        let size = storage.len();
        let body = size - 32;
        let mut window = PacketWindow::new(storage, 16, body, size)?;
        match self {
            Self::Trim => window.trim_back(body)?,
            Self::Reset => window.reset_for_reuse(16)?,
            Self::Edit => {
                window.prepend(black_box(&[0x11; 8]))?;
                window.append(black_box(&[0x22; 8]))?;
                let view = black_box(window.as_bytes());
                let checksum =
                    view.len() + usize::from(view[0]) + usize::from(view[view.len() - 1]);
                window.trim_front(8)?;
                window.trim_back(8)?;
                return Ok(checksum);
            }
        }
        Ok(window.len() + window.headroom() + window.tailroom())
    }
}

fn measure(
    operation: Operation,
    size: usize,
    count: u32,
) -> Result<(u128, u64), Box<dyn std::error::Error>> {
    let mut storage = [0x55; 4096];
    let storage = &mut storage[..size];
    let mut checksum = 0u64;
    let start = Instant::now();
    for _ in 0..count {
        let value = operation.sample(black_box(storage))?;
        checksum += u64::try_from(black_box(value))?;
        black_box(&*storage);
    }
    let elapsed = start.elapsed().as_nanos();
    if matches!(operation, Operation::Reset) && storage.iter().any(|byte| *byte != 0) {
        return Err("reset left nonzero storage".into());
    }
    Ok((elapsed, checksum))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [mode, name, size, count] = args.as_slice() else {
        return Err("invalid measurement arguments".into());
    };
    let operation = Operation::parse(name).ok_or("unsupported operation")?;
    let size: usize = size.parse()?;
    if !SIZES.contains(&size) {
        return Err("unsupported measurement size".into());
    }
    let count = match (mode.as_str(), count.as_str()) {
        ("--alloc", "0001") => 1,
        ("--alloc", "1000") => 1000,
        ("--time", "100000") => 100_000,
        _ => return Err("unsupported measurement mode or count".into()),
    };
    let (elapsed, checksum) = measure(operation, size, count)?;
    println!("{name}\t{size}\t{count}\t{elapsed}\t{checksum}");
    Ok(())
}
