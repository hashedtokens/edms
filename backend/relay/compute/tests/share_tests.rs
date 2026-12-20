//! A real sender and receiver on this machine, without TURN.

use relay_compute::share::{check_session, receive, send, ShareRequest};
use std::path::Path;

fn request(work_dir: &Path, file: Option<&str>) -> ShareRequest {
    ShareRequest {
        session: "t1".into(),
        work_dir: work_dir.to_path_buf(),
        file: file.map(str::to_string),
        turn: None,
        relay_only: false,
        cloud: None,
        room: None,
        stun: Vec::new(),
        meta: None,
        max_bytes: None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_whole() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path();
    std::fs::create_dir_all(work.join("outbox")).unwrap();
    let data: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(work.join("outbox/data.zip"), &data).unwrap();

    let (sender, receiver) = (request(work, Some("data.zip")), request(work, None));
    let (sent, received) = tokio::join!(send(&sender), receive(&receiver));
    let (sent, received) = (sent.unwrap(), received.unwrap());

    assert_eq!(sent.sha256, received.sha256);
    assert_eq!(received.bytes, data.len() as u64);
    assert_eq!(std::fs::read(work.join("import/t1/data.zip")).unwrap(), data);
    assert!(!work.join("tmp/t1").exists());
    assert!(!work.join("signal/t1").exists());
    assert!(!work.join("outbox/data.zip").exists(), "sent, so removed from the outbox");
}

#[tokio::test]
async fn only_files_in_the_outbox_can_be_sent() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("secret.txt"), "x").unwrap();
    for name in ["../secret.txt", "..", "a/b", "C:secret", "missing.zip"] {
        assert!(send(&request(dir.path(), Some(name))).await.is_err(), "{name}");
    }
    assert!(check_session("../x").is_err());
    assert!(check_session("ok-1_2").is_ok());
}
