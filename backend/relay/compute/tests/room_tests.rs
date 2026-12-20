//! Two Relays meeting in a room on a stand-in signaling server, on this machine.

mod common {
    pub mod signaling_server;
}

use relay_compute::share::{receive, send, RoomSignal, ShareMeta, ShareRequest};
use std::path::Path;
use std::time::Duration;

const ROOM: &str = "0123456789abcdef0123456789abcdef";

async fn server() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(common::signaling_server::run(listener));
    format!("ws://{address}")
}

fn request(work: &Path, server: &str, room: &str, file: Option<&str>) -> ShareRequest {
    ShareRequest {
        session: "r1".into(),
        work_dir: work.to_path_buf(),
        file: file.map(str::to_string),
        turn: None,
        relay_only: false,
        cloud: None,
        room: Some(RoomSignal { server: server.into(), room: room.into() }),
        meta: file.map(|_| ShareMeta { kind: "collection".into(), name: "My coll".into() }),
        stun: Vec::new(),
        max_bytes: None,
    }
}

fn sender_dir(data: &[u8]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("outbox")).unwrap();
    std::fs::write(dir.path().join("outbox/data.zip"), data).unwrap();
    dir
}

/// Plays the user who compares the codes: when both have one, answers `go` or `stop`.
async fn compare_codes(sender: &Path, receiver: &Path, same_code: bool) {
    let (a, b) = (sender.join("signal/r1"), receiver.join("signal/r1"));
    for _ in 0..200 {
        if let (Ok(x), Ok(y)) = (std::fs::read_to_string(a.join("code")), std::fs::read_to_string(b.join("code"))) {
            assert_eq!(x, y, "both sides show the same code");
            std::fs::write(a.join(if same_code { "go" } else { "stop" }), "").unwrap();
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("no code appeared");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_through_a_room_once_the_codes_match() {
    let url = server().await;
    let data: Vec<u8> = (0..2_000_000u32).map(|i| (i % 249) as u8).collect();
    let (from, to) = (sender_dir(&data), tempfile::tempdir().unwrap());
    let (s, r) = (request(from.path(), &url, ROOM, Some("data.zip")), request(to.path(), &url, ROOM, None));
    let (sent, received, _) = tokio::join!(send(&s), receive(&r), compare_codes(from.path(), to.path(), true));
    let (sent, received) = (sent.unwrap(), received.unwrap());
    assert_eq!(sent.sha256, received.sha256);
    assert_eq!(std::fs::read(to.path().join("import/r1/data.zip")).unwrap(), data);
    let meta = received.meta.expect("the receiver is told what it is");
    assert_eq!((meta.kind.as_str(), meta.name.as_str()), ("collection", "My coll"));
    assert!(!from.path().join("signal/r1").exists() && !to.path().join("signal/r1").exists());
    assert!(!from.path().join("outbox/data.zip").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_sent_when_the_codes_are_refused() {
    let url = server().await;
    let (from, to) = (sender_dir(&[7u8; 100_000]), tempfile::tempdir().unwrap());
    let (s, r) = (request(from.path(), &url, ROOM, Some("data.zip")), request(to.path(), &url, ROOM, None));
    let (sent, received, _) = tokio::join!(send(&s), receive(&r), compare_codes(from.path(), to.path(), false));
    assert!(sent.unwrap_err().to_string().contains("check code"));
    assert!(received.is_err());
    assert!(!to.path().join("import/r1/data.zip").exists());
    assert!(from.path().join("outbox/data.zip").exists(), "a refused file stays to be sent again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_over_the_limit_is_refused_by_the_receiver() {
    let url = server().await;
    let (from, to) = (sender_dir(&[1u8; 500_000]), tempfile::tempdir().unwrap());
    let s = request(from.path(), &url, ROOM, Some("data.zip"));
    let mut r = request(to.path(), &url, ROOM, None);
    r.max_bytes = Some(100_000);
    let (sent, received, _) = tokio::join!(send(&s), receive(&r), compare_codes(from.path(), to.path(), true));
    assert!(sent.unwrap_err().to_string().contains("rejected"));
    assert!(received.unwrap_err().to_string().contains("more than"));
    assert!(!to.path().join("import/r1/data.zip").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_third_one_cannot_join_and_a_bad_room_is_refused() {
    let url = server().await;
    let (a, b, c) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    // two receivers waiting in the same room: the third is told it is full
    let wait = |dir: &tempfile::TempDir| {
        let req = request(dir.path(), &url, ROOM, None);
        tokio::spawn(async move { receive(&req).await })
    };
    let (_one, _two) = (wait(&a), wait(&b));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let error = receive(&request(c.path(), &url, ROOM, None)).await.unwrap_err().to_string();
    assert!(error.contains("room is full"), "{error}");
    let error = receive(&request(c.path(), &url, "UPPER", None)).await.unwrap_err().to_string();
    assert!(error.contains("6 to 32"), "{error}");
    let error = receive(&request(c.path(), "ws://127.0.0.1:1", "abcdef12", None)).await.unwrap_err().to_string();
    assert!(error.contains("couldn't reach"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_stops_the_wait() {
    let url = server().await;
    let from = sender_dir(&[1u8; 1000]);
    let s = request(from.path(), &url, ROOM, Some("data.zip"));
    let stopper = async {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        std::fs::write(from.path().join("signal/r1/stop"), "").unwrap();
    };
    let (sent, _) = tokio::join!(send(&s), stopper);
    assert!(sent.unwrap_err().to_string().contains("cancelled"));
}
