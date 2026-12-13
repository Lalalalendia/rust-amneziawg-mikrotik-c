use std::io::{self, ErrorKind, Write};

use awg_proxy_rust::metrics::diagnostics::{Event, MAX_RECORD_BYTES, Severity, emit};

const EVENTS: [(Event, Severity, &str, &[u8]); 8] = [
    (
        Event::RuntimeUnavailable,
        Severity::Error,
        "runtime_unavailable",
        b"AWG runtime not implemented; refusing to start\n",
    ),
    (
        Event::ConfigurationRejected,
        Severity::Error,
        "configuration_rejected",
        b"ERROR: configuration_rejected\n",
    ),
    (
        Event::ResourceLimit,
        Severity::Error,
        "resource_limit",
        b"ERROR: resource_limit\n",
    ),
    (
        Event::IoFailure,
        Severity::Error,
        "io_failure",
        b"ERROR: io_failure\n",
    ),
    (
        Event::ShutdownStarted,
        Severity::Info,
        "shutdown_started",
        b"INFO: shutdown_started\n",
    ),
    (
        Event::ShutdownCompleted,
        Severity::Info,
        "shutdown_completed",
        b"INFO: shutdown_completed\n",
    ),
    (
        Event::StorageReset,
        Severity::Debug,
        "storage_reset",
        b"DEBUG: storage_reset\n",
    ),
    (
        Event::ComponentFailed,
        Severity::Error,
        "component_failed",
        b"ERROR: component_failed\n",
    ),
];

#[test]
fn every_record_has_a_stable_code_and_bounded_static_line() {
    for (event, level, code, record) in EVENTS {
        assert_eq!(event.severity(), level);
        assert_eq!(event.code(), code);
        let mut output = Vec::new();
        assert!(emit(&mut output, Some(Severity::Debug), event).unwrap());
        assert_eq!(output, record);
        assert!(output.len() <= MAX_RECORD_BYTES);
        assert_eq!(output.last(), Some(&b'\n'));
        assert!(
            output[..output.len() - 1]
                .iter()
                .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
        );
    }
}

#[test]
fn all_verbosity_levels_match_the_expected_event_matrix() {
    let matrix = [
        (None, [false; 8]),
        (
            Some(Severity::Error),
            [true, true, true, true, false, false, false, true],
        ),
        (
            Some(Severity::Info),
            [true, true, true, true, true, true, false, true],
        ),
        (Some(Severity::Debug), [true; 8]),
    ];
    for (level, expected) in matrix {
        for ((event, _, _, record), enabled) in EVENTS.into_iter().zip(expected) {
            let mut output = Vec::new();
            assert_eq!(emit(&mut output, level, event).unwrap(), enabled);
            if enabled {
                assert_eq!(output, record);
            } else {
                assert!(output.is_empty());
            }
        }
    }
}

struct ShortWriter {
    bytes: Vec<u8>,
    interrupt_once: bool,
}

impl Write for ShortWriter {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if self.interrupt_once {
            self.interrupt_once = false;
            return Err(ErrorKind::Interrupted.into());
        }
        let count = input.len().min(3);
        self.bytes.extend_from_slice(&input[..count]);
        Ok(count)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("flush is caller-owned"))
    }
}

#[test]
fn partial_writes_and_single_interruption_preserve_record() {
    let mut output = ShortWriter {
        bytes: Vec::new(),
        interrupt_once: true,
    };
    assert!(emit(&mut output, Some(Severity::Error), Event::IoFailure).unwrap());
    assert_eq!(output.bytes, b"ERROR: io_failure\n");
    assert!(!output.interrupt_once);
}

struct FailedWriter {
    calls: usize,
    kind: Option<ErrorKind>,
}

impl Write for FailedWriter {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        match self.kind {
            Some(kind) => Err(kind.into()),
            None => Ok(0),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("flush is caller-owned"))
    }
}

#[test]
fn suppressed_events_do_not_access_failed_writer() {
    let mut writer = FailedWriter {
        calls: 0,
        kind: Some(ErrorKind::BrokenPipe),
    };
    assert!(!emit(&mut writer, None, Event::IoFailure).unwrap());
    assert!(!emit(&mut writer, Some(Severity::Error), Event::StorageReset).unwrap());
    assert_eq!(writer.calls, 0);
}

#[test]
fn writer_failures_and_zero_progress_are_propagated() {
    for (kind, expected) in [
        (Some(ErrorKind::BrokenPipe), ErrorKind::BrokenPipe),
        (
            Some(ErrorKind::PermissionDenied),
            ErrorKind::PermissionDenied,
        ),
        (None, ErrorKind::WriteZero),
    ] {
        let mut writer = FailedWriter { calls: 0, kind };
        let error = emit(&mut writer, Some(Severity::Error), Event::IoFailure).unwrap_err();
        assert_eq!(error.kind(), expected);
        assert_eq!(writer.calls, 1);
    }
}

#[test]
fn facade_preserves_refusal_and_returns_io_errors() {
    let mut output = Vec::new();
    awg_proxy_rust::write_startup_refusal(&mut output).unwrap();
    assert_eq!(output, EVENTS[0].3);
    let mut writer = FailedWriter {
        calls: 0,
        kind: Some(ErrorKind::BrokenPipe),
    };
    assert_eq!(
        awg_proxy_rust::write_startup_refusal(&mut writer)
            .unwrap_err()
            .kind(),
        ErrorKind::BrokenPipe
    );
}
