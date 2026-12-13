//! Offline checks of reuse isolation and sequences of storage edits.

use awg_proxy_rust::buffer::{BufferError, PacketWindow};

const CAPACITY: usize = 32;
const LIMIT: usize = 20;

#[test]
fn reset_clears_active_trimmed_and_inactive_bytes() {
    let mut storage = [0x55; CAPACITY];
    {
        let mut window = PacketWindow::new(&mut storage, 8, 12, LIMIT).unwrap();
        window.as_mut_bytes().fill(0xa5);
        window.trim_front(3).unwrap();
        window.trim_back(2).unwrap();
        window.reset_for_reuse(6).unwrap();
        assert!(window.is_empty());
        assert_eq!(window.headroom(), 6);
        assert_eq!(window.tailroom(), CAPACITY - 6);
        assert_eq!(window.max_bytes(), LIMIT);
    }
    assert_eq!(storage, [0; CAPACITY]);
}

#[test]
fn reused_storage_contains_only_newly_supplied_bytes() {
    let mut storage = [0x55; CAPACITY];
    let mut window = PacketWindow::new(&mut storage, 8, 12, LIMIT).unwrap();
    window.reset_for_reuse(4).unwrap();
    window.append(&[1, 2, 3]).unwrap();
    window.prepend(&[4, 5]).unwrap();
    assert_eq!(window.as_bytes(), &[4, 5, 1, 2, 3]);
    assert_eq!(window.append(&[0; LIMIT]), Err(BufferError::LimitExceeded));
    assert_eq!(&storage[..2], &[0; 2]);
    assert_eq!(&storage[2..7], &[4, 5, 1, 2, 3]);
    assert_eq!(&storage[7..], &[0; CAPACITY - 7]);
}

#[test]
fn invalid_reset_is_atomic() {
    for start in [CAPACITY + 1, usize::MAX] {
        let mut storage = [0x55; CAPACITY];
        let mut window = PacketWindow::new(&mut storage, 7, 9, LIMIT).unwrap();
        assert_eq!(
            window.reset_for_reuse(start),
            Err(BufferError::InvalidLayout)
        );
        assert_eq!(window.headroom(), 7);
        assert_eq!(window.len(), 9);
        assert_eq!(window.max_bytes(), LIMIT);
        assert_eq!(window.as_bytes(), &[0x55; 9]);
        assert_eq!(storage, [0x55; CAPACITY]);
    }
}

#[test]
fn reset_accepts_both_storage_endpoints_and_empty_storage() {
    for start in [0, CAPACITY] {
        let mut storage = [0xff; CAPACITY];
        let mut window = PacketWindow::new(&mut storage, 8, 12, LIMIT).unwrap();
        window.reset_for_reuse(start).unwrap();
        assert_eq!(window.headroom(), start);
        assert_eq!(window.tailroom(), CAPACITY - start);
        assert!(window.is_empty());
        assert_eq!(storage, [0; CAPACITY]);
    }
    let mut storage = [];
    let mut window = PacketWindow::new(&mut storage, 0, 0, 0).unwrap();
    assert_eq!(window.reset_for_reuse(0), Ok(()));
    assert!(window.is_empty());
    assert_eq!(window.reset_for_reuse(1), Err(BufferError::InvalidLayout));
}

#[derive(Clone, Copy)]
enum Edit {
    Prepend,
    Append,
    Front,
    Back,
    Reset,
    Replace,
}

struct Model {
    bytes: [u8; CAPACITY],
    start: usize,
    end: usize,
}

impl Model {
    fn new() -> Self {
        Self {
            bytes: [0x55; CAPACITY],
            start: 8,
            end: 12,
        }
    }

    fn len(&self) -> usize {
        self.end - self.start
    }

    fn apply(&mut self, edit: Edit, value: usize) -> Result<(), BufferError> {
        match edit {
            Edit::Prepend | Edit::Append => {
                if self.len() + value > LIMIT {
                    return Err(BufferError::LimitExceeded);
                }
                if matches!(edit, Edit::Prepend) {
                    if value > self.start {
                        return Err(BufferError::InsufficientSpace);
                    }
                    self.bytes[self.start - value..self.start].fill(0xab);
                    self.start -= value;
                } else {
                    if self.end + value > CAPACITY {
                        return Err(BufferError::InsufficientSpace);
                    }
                    self.bytes[self.end..self.end + value].fill(0xab);
                    self.end += value;
                }
            }
            Edit::Front | Edit::Back => {
                if value > self.len() {
                    return Err(BufferError::InvalidTrim);
                }
                if matches!(edit, Edit::Front) {
                    self.start += value;
                } else {
                    self.end -= value;
                }
            }
            Edit::Reset => {
                if value > CAPACITY {
                    return Err(BufferError::InvalidLayout);
                }
                self.bytes.fill(0);
                self.start = value;
                self.end = value;
            }
            Edit::Replace => self.bytes[self.start..self.end].fill(0x31),
        }
        Ok(())
    }
}

fn apply(window: &mut PacketWindow<'_>, edit: Edit, value: usize) -> Result<(), BufferError> {
    let bytes = [0xab; CAPACITY + 2];
    match edit {
        Edit::Prepend => window.prepend(&bytes[..value]),
        Edit::Append => window.append(&bytes[..value]),
        Edit::Front => window.trim_front(value),
        Edit::Back => window.trim_back(value),
        Edit::Reset => window.reset_for_reuse(value),
        Edit::Replace => {
            window.as_mut_bytes().fill(0x31);
            Ok(())
        }
    }
}

fn next(state: &mut u32) -> u32 {
    // Reproducible test schedule only; not a production random source.
    *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
    *state
}

#[test]
fn chained_edits_and_reuse_match_independent_storage_model() {
    let edits = [
        Edit::Prepend,
        Edit::Append,
        Edit::Front,
        Edit::Back,
        Edit::Reset,
        Edit::Replace,
    ];
    let mut cases = 0;
    for seed in 0..256 {
        let mut state = seed;
        let mut model = Model::new();
        let mut storage = model.bytes;
        {
            let mut window = PacketWindow::new(&mut storage, 8, 4, LIMIT).unwrap();
            for _ in 0..256 {
                let edit = edits[usize::try_from(next(&mut state) % 6).unwrap()];
                let value = usize::try_from((next(&mut state) >> 16) % 34).unwrap();
                assert_eq!(apply(&mut window, edit, value), model.apply(edit, value));
                assert_eq!(window.headroom(), model.start);
                assert_eq!(window.tailroom(), CAPACITY - model.end);
                assert_eq!(window.len(), model.len());
                assert_eq!(window.as_bytes(), &model.bytes[model.start..model.end]);
                cases += 1;
            }
        }
        assert_eq!(storage, model.bytes);
    }
    assert_eq!(cases, 65_536);
}
