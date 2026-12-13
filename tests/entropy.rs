use awg_proxy_rust::crypto::entropy::{fill_system_random, system_seed};

#[test]
fn system_entropy_smoke() {
    let mut buffer = [0; 32];
    fill_system_random(&mut buffer).unwrap();
    let seed = system_seed().unwrap();
    assert_eq!(seed.as_bytes().len(), 32);
}
