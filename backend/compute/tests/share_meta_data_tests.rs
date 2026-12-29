use compute::share_meta_data::{describe_share, ShareMetaRequest, ShareType};
use edms::core::EdmsCore;
use edms::ops::collection_membership_ops::CollectionMembershipOps;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

fn run(core: &EdmsCore, sql: &str, args: &[&str]) {
    let args: Vec<&dyn rusqlite::ToSql> = args.iter().map(|a| a as &dyn rusqlite::ToSql).collect();
    core.proc(sql, &args).unwrap();
}

fn central(root: &Path) -> (EdmsCore, PathBuf) {
    let db = root.join("edms.db");
    let core = EdmsCore::new(&db.display().to_string());
    core.connect().unwrap();
    run(&core, "CREATE TABLE endpoints (endpoint_id TEXT PRIMARY KEY, endpoint_str TEXT NOT NULL, annotation TEXT, method TEXT)", &[]);
    run(&core, "CREATE TABLE tags (endpoint_id TEXT, tag TEXT)", &[]);
    for table in ["collections", "repoview", "webview"] {
        run(&core, &format!("CREATE TABLE {table} (name TEXT PRIMARY KEY, file_path TEXT, annotation TEXT)"), &[]);
    }
    (core, db)
}

fn membership(path: &Path, eids: &[&str]) -> CollectionMembershipOps {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let ops = CollectionMembershipOps::new(&path.display().to_string());
    ops.initialize().unwrap();
    for eid in eids {
        ops.add(eid).unwrap();
    }
    ops
}

fn qp_file(root: &Path, eid: &str, bytes: usize) {
    let dir = root.join("storage").join("globalEQPData").join(eid);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(format!("{eid}-request-1.json")), vec![b'x'; bytes]).unwrap();
}

fn request(root: &Path, db: &Path, share_type: ShareType, name: &str) -> ShareMetaRequest {
    ShareMetaRequest {
        db_path: db.display().to_string(),
        storage_root: root.to_path_buf(),
        share_type,
        name: name.to_string(),
    }
}

#[test]
fn a_collection_is_described_from_the_live_tables() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let (core, db) = central(root);
    for (eid, url, method) in [
        ("e1", "https://x.com/users/:id?a=1", "GET"),
        ("e2", "https://x.com/users", "PUT"),
        ("e3", "https://x.com/other", "GET"),
    ] {
        run(&core, "INSERT INTO endpoints (endpoint_id, endpoint_str, method) VALUES (?, ?, ?)", &[eid, url, method]);
    }
    run(&core, "INSERT INTO tags VALUES ('e1', 'auth')", &[]);
    run(&core, "INSERT INTO tags VALUES ('e3', 'not-shared')", &[]);

    let file = root.join("storage/collections/c.sqlite");
    let ops = membership(&file, &["e1", "e2"]);
    ops.add_tag("e2", "carried").unwrap();
    run(&core, "INSERT INTO collections VALUES ('c', ?, 'my notes')", &[&file.display().to_string()]);
    qp_file(root, "e1", 1000);
    qp_file(root, "e2", 2000);
    qp_file(root, "e3", 9000);

    let meta = describe_share(&request(root, &db, ShareType::Collection, "c")).unwrap();
    assert_eq!(meta.size_bytes, 3000);
    assert_eq!(meta.size, "2.93 KB");
    assert_eq!(meta.meta_data.annotation, "my notes");
    assert_eq!(meta.meta_data.tags, ["auth", "carried"]);
    assert_eq!(meta.meta_data.segments, [":id", "users"]);
    assert_eq!(meta.meta_data.stats.get("GET"), Some(&1));
    assert_eq!(meta.meta_data.stats.get("PUT"), Some(&1));

    let json = serde_json::to_value(&meta).unwrap();
    assert_eq!(json["type"], "collection");
    assert!(json["meta-data"]["stats"].is_object());
}

#[test]
fn a_repo_is_described_from_its_snapshot_and_sized_without_sqlite() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let (core, db) = central(root);
    // The live URL has changed since the RepoView was created.
    run(&core, "INSERT INTO endpoints (endpoint_id, endpoint_str, method) VALUES ('e1', 'https://x.com/new', 'POST')", &[]);

    let folder = root.join("storage/repoview/r");
    let index = folder.join("repoview.sqlite");
    let ops = membership(&index, &["e1"]);
    ops.add_tag("e1", "snap").unwrap();
    run(&ops.core, "CREATE TABLE endpoint_snapshot (endpoint_id TEXT PRIMARY KEY, endpoint_str TEXT NOT NULL, method TEXT)", &[]);
    run(&ops.core, "INSERT INTO endpoint_snapshot VALUES ('e1', 'https://x.com/old', 'GET')", &[]);
    run(&core, "INSERT INTO repoview VALUES ('r', ?, NULL)", &[&index.display().to_string()]);
    std::fs::write(folder.join("Tables-001.md"), vec![b't'; 500]).unwrap();
    qp_file(root, "e1", 1000);

    let meta = describe_share(&request(root, &db, ShareType::Repo, "r")).unwrap();
    assert_eq!(meta.size_bytes, 1500);
    assert_eq!(meta.meta_data.annotation, "");
    assert_eq!(meta.meta_data.tags, ["snap"]);
    assert_eq!(meta.meta_data.segments, ["old"]);
    assert_eq!(meta.meta_data.stats.get("GET"), Some(&1));
}

#[test]
fn an_empty_collection_is_zero_and_an_unknown_name_is_an_error() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let (core, db) = central(root);
    run(&core, "CREATE TABLE bookmarks (folder TEXT, endpoint_id TEXT, timestamp TEXT)", &[]);
    let file = root.join("storage/collections/empty.sqlite");
    membership(&file, &[]);
    run(&core, "INSERT INTO collections VALUES ('empty', ?, NULL)", &[&file.display().to_string()]);

    let meta = describe_share(&request(root, &db, ShareType::Collection, "empty")).unwrap();
    assert_eq!(meta.size, "0 KB");
    assert!(meta.meta_data.stats.is_empty());

    let err = describe_share(&request(root, &db, ShareType::Repo, "nope")).unwrap_err();
    assert!(err.contains("does not exist"), "{err}");
}
