//! What a share is about, before any of it is sent: its size, its type and a
//! short description. The cloud uses the size to allow or refuse the
//! transfer, so this only reads - nothing is copied or written.
//!
//! ```json
//! { "size": "5.00 KB", "size_bytes": 5120, "type": "repo",
//!   "meta-data": { "annotation": "...", "tags": [], "segments": [],
//!                  "stats": { "GET": 5, "PUT": 3 } } }
//! ```
//!
//! - A Collection is described as it is now.
//! - A RepoView / WebView is a snapshot of when it was created (Ravi,
//!   2026-12-03), so its tags, segments and stats come from its own index.
//! - The size is always what is on disk now, because that is what a transfer
//!   would send: the members' QP files, plus a view's own folder. SQLite
//!   files are never sent, so they are not counted. It is the size before
//!   zipping.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

use edms::core::EdmsCore;

use crate::table_view::{compute_size, format_size};
use crate::tagops::db::{
    bulk_fetch_endpoint_details, bulk_fetch_endpoint_tags, open_core, read_collection_member_eids_in,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareType {
    Collection,
    Repo,
    WebView,
}

impl ShareType {
    /// The catalog table that lists things of this type.
    fn table(self) -> &'static str {
        match self {
            Self::Collection => "collections",
            Self::Repo => "repoview",
            Self::WebView => "webview",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ShareMetaRequest {
    pub db_path: String,
    /// Where `storage/` is (in Docker the database doesn't sit there).
    pub storage_root: PathBuf,
    #[serde(rename = "type")]
    pub share_type: ShareType,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ShareMeta {
    pub size: String,
    pub size_bytes: u64,
    #[serde(rename = "type")]
    pub share_type: ShareType,
    #[serde(rename = "meta-data")]
    pub meta_data: MetaData,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct MetaData {
    pub annotation: String,
    /// Every tag on the endpoints being shared, sorted, each once.
    pub tags: Vec<String>,
    /// The distinct path pieces of the endpoints' URLs, sorted.
    pub segments: Vec<String>,
    /// How many endpoints there are of each method.
    pub stats: BTreeMap<String, usize>,
}

/// The parts of the description that come from the endpoints themselves.
#[derive(Default)]
struct Endpoints {
    eids: Vec<String>,
    urls_and_methods: Vec<(String, String)>,
    tags: BTreeSet<String>,
}

pub fn describe_share(req: &ShareMetaRequest) -> Result<ShareMeta, String> {
    let (core, _) = open_core(&req.db_path).map_err(|e| e.to_string())?;
    let table = req.share_type.table();

    let rows: Vec<(Option<String>, Option<String>)> = core
        .cproc(
            &format!("SELECT file_path, annotation FROM {table} WHERE name = ?"),
            &[&req.name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("{e:?}"))?;
    let Some((file_path, annotation)) = rows.into_iter().next() else {
        return Err(format!("{table} '{}' does not exist", req.name));
    };

    let (endpoints, view_bytes) = match req.share_type {
        ShareType::Collection => (collection_endpoints(&core, req)?, 0),
        ShareType::Repo | ShareType::WebView => {
            let index = PathBuf::from(file_path.ok_or_else(|| format!("'{}' has no file yet", req.name))?);
            if !index.is_file() {
                return Err(format!("the index of '{}' is missing", req.name));
            }
            let folder = index.parent().ok_or("the index has no folder")?;
            (view_endpoints(&index)?, view_folder_size(folder))
        }
    };

    let eqp_root = req.storage_root.join("storage").join("globalEQPData");
    let size_bytes = view_bytes
        + endpoints
            .eids
            .iter()
            .map(|eid| compute_size(&eqp_root.join(eid)))
            .sum::<u64>();

    let mut stats = BTreeMap::new();
    let mut segments = BTreeSet::new();
    for (url, method) in &endpoints.urls_and_methods {
        let method = if method.trim().is_empty() { "UNCLASSIFIED".to_string() } else { method.to_uppercase() };
        *stats.entry(method).or_insert(0) += 1;
        segments.extend(path_segments(url));
    }

    Ok(ShareMeta {
        size: format_size(size_bytes),
        size_bytes,
        share_type: req.share_type,
        meta_data: MetaData {
            annotation: annotation.unwrap_or_default(),
            tags: endpoints.tags.into_iter().collect(),
            segments: segments.into_iter().collect(),
            stats,
        },
    })
}

/// A collection's members, as the central tables have them now, with both the
/// endpoints' own tags and the ones carried in the collection's file.
fn collection_endpoints(core: &EdmsCore, req: &ShareMetaRequest) -> Result<Endpoints, String> {
    let eids = read_collection_member_eids_in(core, &req.storage_root, &req.name).map_err(|e| e.to_string())?;
    let mut out = Endpoints { eids, ..Default::default() };
    if out.eids.is_empty() {
        return Ok(out);
    }

    let details = bulk_fetch_endpoint_details(core, &out.eids).map_err(|e| e.to_string())?;
    out.urls_and_methods = out
        .eids
        .iter()
        .filter_map(|eid| details.get(eid))
        .map(|(url, method, _)| (url.clone(), method.clone()))
        .collect();

    let tags = bulk_fetch_endpoint_tags(core, &out.eids).map_err(|e| e.to_string())?;
    out.tags.extend(tags.into_values().flatten());

    if let Some(path) = crate::tagops::db::resolve_collection_sqlite_path_in(core, &req.storage_root, &req.name) {
        let (own, _) = open_core(&path.display().to_string()).map_err(|e| e.to_string())?;
        let carried: Vec<String> = own
            .cproc(
                "SELECT DISTINCT tag FROM endpoint_tags WHERE endpoint_id IN (SELECT endpoint_id FROM membership)",
                &[],
                |r| r.get(0),
            )
            .map_err(|e| format!("{e:?}"))?;
        out.tags.extend(carried);
    }
    Ok(out)
}

/// A RepoView / WebView's members, read from its own index only.
fn view_endpoints(index: &Path) -> Result<Endpoints, String> {
    let (core, _) = open_core(&index.display().to_string()).map_err(|e| e.to_string())?;

    let eids: Vec<String> = core
        .cproc("SELECT endpoint_id FROM membership", &[], |r| r.get(0))
        .map_err(|e| format!("{e:?}"))?;

    // A view with no endpoints may not have the snapshot table yet.
    let urls_and_methods: Vec<(String, String)> = if eids.is_empty() {
        Vec::new()
    } else {
        core.cproc(
            "SELECT s.endpoint_str, COALESCE(s.method, '')
             FROM endpoint_snapshot s JOIN membership m ON m.endpoint_id = s.endpoint_id",
            &[],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .map_err(|e| format!("{e:?}"))?
    };

    let tags: Vec<String> = core
        .cproc(
            "SELECT DISTINCT tag FROM endpoint_tags WHERE endpoint_id IN (SELECT endpoint_id FROM membership)",
            &[],
            |r| r.get(0),
        )
        .map_err(|e| format!("{e:?}"))?;

    Ok(Endpoints { eids, urls_and_methods, tags: tags.into_iter().collect() })
}

/// The files of a view's folder that a transfer would take: all but SQLite.
fn view_folder_size(folder: &Path) -> u64 {
    WalkDir::new(folder)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_file())
        .filter(|e| !e.file_name().to_string_lossy().to_lowercase().contains(".sqlite"))
        .map(|e| e.metadata().map(|m| m.len()).unwrap_or(0))
        .sum()
}

/// The pieces of a URL's path: `https://x.com/users/:id?a=1` gives
/// `users`, `:id`. Text that isn't a URL is split as it stands. The same rule
/// as the webserver's Tables and list views.
fn path_segments(url: &str) -> Vec<String> {
    let path = match url.split_once("://") {
        Some((_, rest)) => {
            let path = rest.find('/').map_or("", |i| &rest[i..]);
            path.split(['?', '#']).next().unwrap_or(path)
        }
        None => url,
    };
    path.split('/').filter(|p| !p.is_empty()).map(str::to_string).collect()
}

/// The `share_metadata` task of `edms-child`.
pub async fn share_metadata_inner(req: ShareMetaRequest) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let meta = describe_share(&req)?;
        let value: Value = json!(meta);
        Ok(value.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
