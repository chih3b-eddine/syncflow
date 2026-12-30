//! Pairing and syncing through a tunnel, as over a USB cable.
#![cfg(unix)]

mod common;

use std::fs;
use std::os::unix::net::UnixStream;
use std::thread;
use std::time::{Duration, Instant};

use sync_engine::usb::{is_on_usb, Link};
use sync_engine::{
    accept_rule, add_rule, contact, pair_partner, sync_rule, Identity, PeerClientConfig,
    PeerServer, PeerServerConfig,
};

#[test]
fn pairs_and_syncs_through_the_cable() {
    let temp = tempfile::tempdir().unwrap();
    let path = |name: &str| temp.path().join(name);
    let (mac, mac_state) = (path("mac"), path("mac-state"));
    let (phone, phone_state) = (path("phone"), path("phone-state"));
    fs::create_dir_all(&mac).unwrap();
    fs::create_dir_all(&phone).unwrap();
    let large = "0123456789".repeat(200_000);
    fs::write(phone.join("big.bin"), &large).unwrap();
    fs::write(mac.join("from-mac.txt"), "hello").unwrap();

    let server = PeerServer::start(PeerServerConfig {
        host: "127.0.0.1".to_string(),
        port: 0,
        pairing_code: Some("123456".to_string()),
        ..PeerServerConfig::new(&mac_state)
    })
    .unwrap();

    let (a, b) = UnixStream::pair().unwrap();
    let computer = Link::start(a.try_clone().unwrap(), a, server.port(), 1).unwrap();
    let handset = Link::start(b.try_clone().unwrap(), b, 1, 2).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !handset.is_connected() || !computer.is_connected() {
        assert!(Instant::now() < end, "the two ends never met");
        thread::sleep(Duration::from_millis(5));
    }

    let identity = Identity {
        name: "Test Phone".to_string(),
        platform: "android".to_string(),
        port: 1,
    };
    let partner = pair_partner(
        PeerClientConfig::new("127.0.0.1", handset.port(), "Test Phone"),
        "123456",
        &identity,
        &phone_state,
    )
    .unwrap();

    // The template's address is useless: only the cable leads anywhere.
    let template = PeerClientConfig::new("127.0.0.1", 0, "Test Phone");
    let rule = add_rule(&phone_state, &common::choices(&partner.id, &phone)).unwrap();
    contact(&phone_state, &partner.id, &template).unwrap();
    assert!(is_on_usb(&partner.id));
    accept_rule(&mac_state, &rule, mac.to_str().unwrap()).unwrap();
    let report = sync_rule(&phone_state, &rule, &template, &Default::default()).unwrap();
    assert!(report.complete(), "{report:?}");
    assert_eq!(fs::read_to_string(mac.join("big.bin")).unwrap(), large);
    assert_eq!(
        fs::read_to_string(phone.join("from-mac.txt")).unwrap(),
        "hello"
    );

    computer.close();
    handset.close();
    assert!(!is_on_usb(&partner.id));
}
