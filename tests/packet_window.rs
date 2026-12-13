use awg_proxy_rust::buffer::{BufferError, PacketWindow};
use awg_proxy_rust::protocol::native::{MessageError, MessageKind, NativeMessage};

const INITIAL: [u8; 8] = [10, 11, 12, 13, 14, 15, 16, 17];

#[test]
fn constructor_checks_every_small_layout_and_overflow() {
    let mut cases = 0;
    for start in 0..=9 {
        for length in 0..=9 {
            for limit in 0..=9 {
                let mut storage = INITIAL;
                let result = PacketWindow::new(&mut storage, start, length, limit);
                if start + length > INITIAL.len() {
                    assert_eq!(result.unwrap_err(), BufferError::InvalidLayout);
                } else if length > limit {
                    assert_eq!(result.unwrap_err(), BufferError::LimitExceeded);
                } else {
                    let window = result.unwrap();
                    assert_eq!(window.as_bytes(), &INITIAL[start..start + length]);
                    assert_eq!(window.headroom(), start);
                    assert_eq!(window.tailroom(), INITIAL.len() - start - length);
                    assert_eq!(window.max_bytes(), limit);
                    assert_eq!(window.is_empty(), length == 0);
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 1000);
    for (start, length) in [(usize::MAX, 1), (1, usize::MAX), (usize::MAX, usize::MAX)] {
        let mut storage = INITIAL;
        assert_eq!(
            PacketWindow::new(&mut storage, start, length, usize::MAX).unwrap_err(),
            BufferError::InvalidLayout
        );
    }
}

#[derive(Clone, Copy, Debug)]
enum Edit {
    Prepend,
    Append,
    Front,
    Back,
}

impl Edit {
    fn apply(self, window: &mut PacketWindow<'_>, count: usize) -> Result<(), BufferError> {
        let input = [0xa5; 9];
        match self {
            Self::Prepend => window.prepend(&input[..count]),
            Self::Append => window.append(&input[..count]),
            Self::Front => window.trim_front(count),
            Self::Back => window.trim_back(count),
        }
    }
}

fn model(
    edit: Edit,
    start: usize,
    length: usize,
    limit: usize,
    count: usize,
) -> Result<(usize, usize), BufferError> {
    match edit {
        Edit::Prepend | Edit::Append if length + count > limit => Err(BufferError::LimitExceeded),
        Edit::Prepend if count > start => Err(BufferError::InsufficientSpace),
        Edit::Append if start + length + count > INITIAL.len() => Err(BufferError::InsufficientSpace),
        Edit::Front | Edit::Back if count > length => Err(BufferError::InvalidTrim),
        Edit::Prepend => Ok((start - count, length + count)),
        Edit::Append => Ok((start, length + count)),
        Edit::Front => Ok((start + count, length - count)),
        Edit::Back => Ok((start, length - count)),
    }
}

fn check_edit(edit: Edit, start: usize, length: usize, limit: usize, count: usize) {
    let mut storage = INITIAL;
    let mut expected = INITIAL;
    let expected_result = model(edit, start, length, limit, count);
    let (next_start, next_length) = expected_result.unwrap_or((start, length));
    if expected_result.is_ok() {
        match edit {
            Edit::Prepend => expected[next_start..start].fill(0xa5),
            Edit::Append => expected[start + length..start + next_length].fill(0xa5),
            Edit::Front | Edit::Back => {}
        }
    }
    {
        let mut window = PacketWindow::new(&mut storage, start, length, limit).unwrap();
        assert_eq!(edit.apply(&mut window, count), expected_result.map(|_| ()));
        assert_eq!(window.headroom(), next_start);
        assert_eq!(window.len(), next_length);
        assert_eq!(window.tailroom(), INITIAL.len() - next_start - next_length);
        assert_eq!(
            window.as_bytes(),
            &expected[next_start..next_start + next_length]
        );
    }
    assert_eq!(storage, expected);
}

#[test]
fn exhaustive_small_window_edits_match_model_and_preserve_backing_bytes() {
    let mut cases = 0;
    for start in 0..=INITIAL.len() {
        for length in 0..=INITIAL.len() - start {
            for limit in length..=INITIAL.len() {
                for count in 0..=9 {
                    for edit in [Edit::Prepend, Edit::Append, Edit::Front, Edit::Back] {
                        check_edit(edit, start, length, limit, count);
                        cases += 1;
                    }
                }
            }
        }
    }
    assert_eq!(cases, 11_400);
}

#[test]
fn chained_edits_do_not_move_original_bytes() {
    let mut storage = [0x55; 16];
    storage[4..8].copy_from_slice(&[1, 2, 3, 4]);
    {
        let mut window = PacketWindow::new(&mut storage, 4, 4, 12).unwrap();
        let original = window.as_bytes().as_ptr();
        window.prepend(&[0x11, 0x22]).unwrap();
        window.append(&[0x33, 0x44]).unwrap();
        assert_eq!(
            window.as_bytes(),
            &[0x11, 0x22, 1, 2, 3, 4, 0x33, 0x44]
        );
        assert_eq!(window.as_bytes()[2..].as_ptr(), original);
        window.trim_front(2).unwrap();
        window.trim_back(2).unwrap();
        assert_eq!(window.as_bytes().as_ptr(), original);
        window.as_mut_bytes()[0] = 9;
    }
    assert_eq!(&storage[4..8], &[9, 2, 3, 4]);
    assert_eq!(&storage[..2], &[0x55; 2]);
    assert_eq!(&storage[10..], &[0x55; 6]);
}

#[test]
fn empty_and_zero_budget_windows_are_explicit() {
    let mut storage = [0; 8];
    let mut window = PacketWindow::new(&mut storage, 4, 0, 0).unwrap();
    assert!(window.is_empty());
    assert_eq!(window.prepend(&[]), Ok(()));
    assert_eq!(window.append(&[]), Ok(()));
    assert_eq!(window.trim_front(0), Ok(()));
    assert_eq!(window.trim_back(0), Ok(()));
    assert_eq!(window.append(&[1]), Err(BufferError::LimitExceeded));
    assert_eq!(window.trim_front(usize::MAX), Err(BufferError::InvalidTrim));
    assert_eq!(window.trim_back(usize::MAX), Err(BufferError::InvalidTrim));
}

#[test]
fn native_parser_uses_only_the_active_window() {
    let mut storage = [0xff; 64];
    storage[8..40].fill(0);
    storage[8..12].copy_from_slice(&4u32.to_le_bytes());
    let mut window = PacketWindow::new(&mut storage, 8, 32, 32).unwrap();
    let message = NativeMessage::parse_window(&window).unwrap();
    assert_eq!(message.kind(), MessageKind::Transport);
    assert_eq!(message.as_bytes().as_ptr(), window.as_bytes().as_ptr());
    assert_eq!(window.append(&[0]), Err(BufferError::LimitExceeded));
    window.trim_back(1).unwrap();
    assert_eq!(
        NativeMessage::parse_window(&window).unwrap_err(),
        MessageError::WrongLength
    );
}

#[test]
fn diagnostics_are_structural_only() {
    let mut storage = [0x5a; 32];
    let window = PacketWindow::new(&mut storage, 4, 16, 24).unwrap();
    assert_eq!(
        format!("{window:?}"),
        "PacketWindow { length: 16, headroom: 4, tailroom: 12, max_bytes: 24, .. }"
    );
}
