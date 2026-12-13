use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use awg_proxy_rust::config::endpoint::RemoteEndpoint;
use awg_proxy_rust::dns::state::{Hints, History, Persistence, load, save};

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("awg-history-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("state")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn old_and_current_formats_roundtrip_and_restart() {
    let temp = Temp::new("formats");
    let file = temp.file();
    assert!(load(&file).unwrap() == Hints::default());
    for bytes in [
        b"6".as_slice(),
        b"4",
        b"6\n2408 192.0.2.1\n",
        b"4\n500 2001:db8::1\n",
    ] {
        let hints = Hints::parse(bytes);
        save(&file, hints).unwrap();
        assert_eq!(fs::read(&file).unwrap(), bytes);
        let reopened = History::open(&file).unwrap();
        assert!(reopened.current() == hints);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn corrupt_or_oversized_state_is_never_used_for_dialing() {
    for raw in [
        b"".as_slice(),
        b"x",
        b"46",
        b"6garbage",
        b"6\n443 127.0.0.1",
        b"6\n443 192.0.2.1\nmore\n",
        b"6\n0 127.0.0.1\n",
        b"4\n65536 ::1\n",
        b"6\n53 \xff\n",
        b"6\n123 0.0.0.0\n",
        b"6\n443 fe80::1%12\n",
    ] {
        assert!(Hints::parse(raw) == Hints::default());
    }
    let temp = Temp::new("oversize");
    fs::write(temp.file(), [b'6'; 8192]).unwrap();
    assert!(load(&temp.file()).unwrap() == Hints::default());
    let info = Hints::parse(b"6\n2408 192.0.2.1\n");
    let valid = RemoteEndpoint::parse("records.test:443,2400-2410").unwrap();
    let changed = RemoteEndpoint::parse("records.test:443").unwrap();
    assert_eq!(
        info.allowed_hint(&valid),
        Some("192.0.2.1:2408".parse().unwrap())
    );
    assert_eq!(info.allowed_hint(&changed), None);
}

#[test]
fn live_preference_and_flash_throttling_are_independent() {
    let temp = Temp::new("limits");
    let file = temp.file();
    let mut history = History::open(&file).unwrap();
    let now = Instant::now();
    let first = "192.0.2.1:443".parse().unwrap();
    let second = "[2001:db8::3]:1234".parse().unwrap();
    assert_eq!(history.learn_family(false), Persistence::Skipped);
    assert_eq!(history.learn_endpoint(first, now), Persistence::Saved);
    assert_eq!(history.learn_family(true), Persistence::Saved);
    assert_eq!(history.learn_family(false), Persistence::Skipped);
    assert!(!history.current().prefer_ipv6);
    assert_eq!(
        history.learn_endpoint(second, now + Duration::from_secs(3599)),
        Persistence::Skipped
    );
    assert_eq!(load(&file).unwrap().endpoint, Some(first));
    assert_eq!(
        history.learn_endpoint(second, now + Duration::from_secs(3600)),
        Persistence::Saved
    );
    let restart = History::open(&file).unwrap().current();
    assert!(restart.prefer_ipv6);
    assert_eq!(restart.endpoint, Some(second));
}

#[test]
fn disabled_and_failed_writes_do_not_retry_on_every_change() {
    let empty = Path::new("");
    let mut disabled = History::open(empty).unwrap();
    assert_eq!(disabled.learn_family(true), Persistence::Skipped);
    assert!(disabled.current().prefer_ipv6);
    assert!(save(empty, Hints::default()).is_err());
    let temp = Temp::new("missing-parent");
    let file = temp.0.join("missing/state");
    let mut history = History::open(&file).unwrap();
    assert_eq!(
        history.learn_family(true),
        Persistence::Failed(ErrorKind::NotFound)
    );
    fs::create_dir(temp.0.join("missing")).unwrap();
    assert_eq!(history.learn_family(false), Persistence::Skipped);
    assert!(!file.exists());
}

#[test]
fn failed_replacement_preserves_old_data_and_unrelated_temporary() {
    let temp = Temp::new("failed");
    let file = temp.file();
    let unrelated = temp.0.join(format!("state.{}.0.tmp", std::process::id()));
    fs::write(&unrelated, b"unrelated").unwrap();
    save(&file, Hints::default()).unwrap();
    let invalid = Hints {
        prefer_ipv6: true,
        endpoint: Some("127.0.0.1:0".parse().unwrap()),
    };
    assert_eq!(
        save(&file, invalid).unwrap_err().kind(),
        ErrorKind::InvalidInput
    );
    assert_eq!(fs::read(file).unwrap(), b"4");
    assert_eq!(fs::read(unrelated).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(&temp.0).unwrap().count(), 2);
}

#[cfg(unix)]
#[test]
fn nonregular_paths_are_not_opened() {
    let temp = Temp::new("link");
    let file = temp.file();
    let target = temp.0.join("target");
    fs::write(&target, b"unrelated").unwrap();
    std::os::unix::fs::symlink(&target, &file).unwrap();
    for path in [&temp.0, &file] {
        assert!(load(path).is_err());
        assert!(save(path, Hints::default()).is_err());
    }
    assert_eq!(fs::read(target).unwrap(), b"unrelated");
}
