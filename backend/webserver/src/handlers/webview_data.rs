//! The data a WebView's static pages read: `data-new-2/` inside the WebView's
//! own folder, so `GET /webview/:name/preview/data-new-2/...` serves it (the
//! pages fetch `./data-new-2/...` relative to themselves).
//!
//! The format is the one Shivanshu's template (`frontend/webview-template`)
//! and its sample data use:
//!
//! ```text
//! data-new-2/
//!   allEIDs/
//!     EndpointIndex.json         [{eid}]
//!     EndpointGrouped.json       {path: {METHOD: {eid, qpPairs, annotation, tags, status}}}
//!     AllEndpointSegments.json   [segment]
//!     EndpointSegments_EID.json  {segment: [eid]}
//!     AllTags.json               [tag]
//!     Tags_EID.json              {tag: [eid]}
//!     meta-data.json             {endpoints, path, tags, segments}
//!   EIDs/<eid>/
//!     <eid>.json                 {eid, count, qpPairs, annotation, method, path, tags, status}
//!     request-N.json  response-N.json  header-N.json      N = 1..qpPairs
//! ```
//!
//! It is generated, never edited: each run builds the whole folder next to the
//! old one and swaps it in, so a reader never sees a half-written set. It
//! reads the WebView's member list, the live endpoint rows and the saved QP
//! files (not the index snapshot, which goes stale when QPs are added later).
//!
//! Two things the format can't hold, and what is done about them:
//! - `EndpointGrouped` is keyed by path and then method, so two endpoints with
//!   the same path and method (they differ by query string) can't both be in
//!   it. The lowest EID is kept there; both are still in everything else.
//! - QP numbers can have gaps (a deleted QP). The pages ask for `request-1` ..
//!   `request-<qpPairs>`, so the files are numbered by position, 1..N.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path as FsPath;

use axum::{
    extract::{Path, State},
    http::StatusCode,
    Json,
};
use edms::ops::collection_membership_ops::CollectionMembershipOps;
use edms::ops::view_ops::ViewKind;
use serde_json::{json, Value};

use crate::{
    db,
    handlers::{
        repoview_tables::{path_segments, split_endpoint},
        view_catalog::{open_catalog, open_existing_membership},
        view_flavor::Flavor,
    },
    state::AppState,
};

/// The folder inside a WebView's folder the pages read from.
pub const DATA_FOLDER: &str = "data-new-2";

/// EDMS has no active/inactive for an endpoint; the pages show the field.
const STATUS: &str = "active";

/// One saved QP, as read from disk.
#[derive(Debug, Clone)]
pub(crate) struct QpInput {
    /// What the user sent (`{eid}-request-N.json`).
    pub request: Value,
    /// What came back (`{eid}-response-N.json`); `null` when there is none yet.
    pub response: Value,
    /// `{request_headers, response_headers}` (`{eid}-headers-N.json`).
    pub headers: Value,
    pub status_code: Option<i32>,
    pub response_time_ms: Option<i32>,
    pub request_bytes: usize,
    pub response_bytes: usize,
}

/// One endpoint of the WebView with its QPs, oldest first.
#[derive(Debug, Clone)]
pub(crate) struct EndpointInput {
    pub eid: String,
    pub endpoint_str: String,
    pub method: String,
    pub annotation: String,
    pub tags: Vec<String>,
    pub qps: Vec<QpInput>,
}

/// An EID becomes a folder and file names, so it has to be a plain name.
fn is_safe_eid(eid: &str) -> bool {
    !eid.is_empty()
        && eid.len() <= 128
        && !eid.starts_with('.')
        && eid.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `10 KB`-style size, the way the sample data writes it.
fn human_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// A header's value, whatever the case of its name.
fn header_value(headers: &Value, name: &str) -> Option<String> {
    headers
        .as_object()?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .and_then(|(_, v)| v.as_str().map(str::to_string))
}

fn sorted_unique(tags: &[String]) -> Vec<String> {
    tags.iter().cloned().collect::<BTreeSet<_>>().into_iter().collect()
}

/// Every file of `data-new-2/` as `(path inside it, content)`.
pub(crate) fn build_files(endpoints: &[EndpointInput]) -> Result<Vec<(String, Value)>, String> {
    let mut endpoints: Vec<&EndpointInput> = endpoints.iter().collect();
    endpoints.sort_by(|a, b| a.eid.cmp(&b.eid));
    if let Some(bad) = endpoints.iter().find(|e| !is_safe_eid(&e.eid)) {
        return Err(format!("endpoint id '{}' can't be used as a folder name", bad.eid));
    }

    let mut files: Vec<(String, Value)> = Vec::new();
    let mut grouped: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut by_segment: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut by_tag: BTreeMap<String, Vec<String>> = BTreeMap::new();

    for ep in &endpoints {
        let eid = ep.eid.as_str();
        let (path, _query) = split_endpoint(&ep.endpoint_str);
        let method = ep.method.to_uppercase();
        let tags = sorted_unique(&ep.tags);
        let qp_pairs = ep.qps.len();

        grouped.entry(path.clone()).or_default().entry(method.clone()).or_insert_with(|| {
            json!({
                "eid": eid,
                "qpPairs": qp_pairs,
                "annotation": ep.annotation,
                "tags": tags,
                "status": STATUS,
            })
        });
        for segment in path_segments(&ep.endpoint_str).into_iter().collect::<BTreeSet<_>>() {
            by_segment.entry(segment).or_default().push(eid.to_string());
        }
        for tag in &tags {
            by_tag.entry(tag.clone()).or_default().push(eid.to_string());
        }

        files.push((
            format!("EIDs/{eid}/{eid}.json"),
            json!({
                "eid": eid,
                // the sample counts the request and response files
                "count": qp_pairs * 2,
                "qpPairs": qp_pairs,
                "annotation": ep.annotation,
                "method": method,
                "path": path,
                "tags": tags,
                "status": STATUS,
            }),
        ));

        for (i, qp) in ep.qps.iter().enumerate() {
            let n = i + 1;
            let request_id = format!("{eid}-request{n}");
            let response_id = format!("{eid}-response{n}");
            let request_headers = qp.headers.get("request_headers").cloned().unwrap_or_else(|| json!({}));
            let response_headers = qp.headers.get("response_headers").cloned().unwrap_or_else(|| json!({}));

            let authorization = header_value(&request_headers, "authorization")
                .and_then(|v| v.split_whitespace().next().map(str::to_string))
                .unwrap_or_else(|| "None".to_string());
            files.push((
                format!("EIDs/{eid}/request-{n}.json"),
                json!({
                    "request_id": request_id,
                    "endpoint_id": eid,
                    "meta_data": {
                        "method": method,
                        "content_type": header_value(&request_headers, "content-type")
                            .unwrap_or_else(|| "application/json".to_string()),
                        "authorization": authorization,
                        "request_size": human_size(qp.request_bytes),
                    },
                    "body": { "headers": request_headers, "data": qp.request },
                }),
            ));
            files.push((
                format!("EIDs/{eid}/response-{n}.json"),
                json!({
                    "response_id": response_id,
                    "endpoint_id": eid,
                    "meta_data": {
                        "status_code": qp.status_code,
                        "content_type": header_value(&response_headers, "content-type")
                            .unwrap_or_else(|| "application/json".to_string()),
                        "response_size": human_size(qp.response_bytes),
                        "response_time": qp.response_time_ms.map(|ms| format!("{ms} ms")).unwrap_or_default(),
                    },
                    "body": qp.response,
                }),
            ));
            files.push((
                format!("EIDs/{eid}/header-{n}.json"),
                json!({
                    "endpoint_id": eid,
                    "request_id": request_id,
                    "response_id": response_id,
                    "request_headers": request_headers,
                    "response_headers": response_headers,
                }),
            ));
        }
    }

    let eids: Vec<Value> = endpoints.iter().map(|e| json!({ "eid": e.eid })).collect();
    files.push(("allEIDs/EndpointIndex.json".to_string(), Value::Array(eids)));
    files.push(("allEIDs/EndpointGrouped.json".to_string(), json!(grouped)));
    files.push((
        "allEIDs/AllEndpointSegments.json".to_string(),
        json!(by_segment.keys().collect::<Vec<_>>()),
    ));
    files.push(("allEIDs/EndpointSegments_EID.json".to_string(), json!(by_segment)));
    files.push(("allEIDs/AllTags.json".to_string(), json!(by_tag.keys().collect::<Vec<_>>())));
    files.push(("allEIDs/Tags_EID.json".to_string(), json!(by_tag)));
    files.push((
        "allEIDs/meta-data.json".to_string(),
        json!({
            "endpoints": endpoints.len(),
            "path": format!("./{DATA_FOLDER}"),
            "tags": by_tag.len(),
            "segments": by_segment.len(),
        }),
    ));
    Ok(files)
}

/// Writes `files` as `<dir>/data-new-2/`: built in `data-new-2.tmp` first,
/// then swapped in for the old folder.
pub(crate) fn write_data_dir(dir: &FsPath, files: &[(String, Value)]) -> Result<(), String> {
    let tmp = dir.join(format!("{DATA_FOLDER}.tmp"));
    let live = dir.join(DATA_FOLDER);
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp).map_err(|e| format!("couldn't clear {}: {e}", tmp.display()))?;
    }
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    for (rel, value) in files {
        let path = tmp.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("couldn't write {rel}: {e}"))?;
    }
    if live.exists() {
        std::fs::remove_dir_all(&live).map_err(|e| format!("couldn't replace {}: {e}", live.display()))?;
    }
    std::fs::rename(&tmp, &live).map_err(|e| e.to_string())
}

/// A saved QP file as JSON (text that isn't JSON is kept as a string) and its
/// size in bytes. `None` when the file isn't there.
fn read_json_file(path: &FsPath) -> Option<(Value, usize)> {
    let text = std::fs::read_to_string(path).ok()?;
    let len = text.len();
    let value = serde_json::from_str::<Value>(&text).unwrap_or_else(|_| Value::String(text));
    Some((value, len))
}

/// The WebView's members with their live endpoint rows and saved QPs. A member
/// whose endpoint no longer exists is left out.
pub(crate) fn load_inputs(
    state: &AppState,
    membership: &CollectionMembershipOps,
) -> Result<Vec<EndpointInput>, String> {
    let mut eids: Vec<String> = membership.list_set().map_err(|e| format!("{e:?}"))?.into_iter().collect();
    eids.sort();

    let mut out = Vec::with_capacity(eids.len());
    for eid in eids {
        let Some(ep) = db::get_endpoint(&state.core, &state.queries, &eid).map_err(|e| format!("{e:?}"))? else {
            continue;
        };
        let tags = membership.list_tags_for_endpoint(&eid).map_err(|e| format!("{e:?}"))?;

        let dir = state.endpoint_storage_dir(&eid);
        let mut summaries = db::list_qps_for_endpoint(&state.core, &state.queries, &eid).map_err(|e| format!("{e:?}"))?;
        summaries.sort_by_key(|q| q.request_number);

        let mut qps = Vec::with_capacity(summaries.len());
        for qp in summaries {
            let n = qp.request_number;
            let (request, request_bytes) =
                read_json_file(&dir.join(format!("{eid}-request-{n}.json"))).unwrap_or_else(|| (json!({}), 0));
            let (response, response_bytes) =
                read_json_file(&dir.join(format!("{eid}-response-{n}.json"))).unwrap_or((Value::Null, 0));
            let (headers, _) = read_json_file(&dir.join(format!("{eid}-headers-{n}.json")))
                .unwrap_or_else(|| (json!({ "request_headers": {}, "response_headers": {} }), 0));
            qps.push(QpInput {
                request,
                response,
                headers,
                status_code: qp.status_code,
                response_time_ms: qp.response_time_ms,
                request_bytes,
                response_bytes,
            });
        }

        out.push(EndpointInput {
            eid: ep.endpoint_id,
            endpoint_str: ep.endpoint_str,
            method: ep.method.unwrap_or_else(|| "UNCLASSIFIED".to_string()),
            annotation: ep.annotation.unwrap_or_default(),
            tags,
            qps,
        });
    }
    Ok(out)
}

#[derive(Debug, Default, PartialEq)]
pub(crate) struct GenerateStats {
    pub endpoints: usize,
    pub qps: usize,
    pub files: usize,
    /// Files of the static template copied into the folder (0 when there is
    /// no template on this server).
    pub template_files: usize,
}

/// Makes the WebView's folder ready for its static pages: the template's
/// pages and folders (`webview_template`) and `data-new-2/` built from its
/// members.
pub(crate) fn generate_blocking(
    state: &AppState,
    membership: &CollectionMembershipOps,
    dir: &FsPath,
) -> Result<GenerateStats, String> {
    let inputs = load_inputs(state, membership)?;
    let files = build_files(&inputs)?;
    let template_files = crate::handlers::webview_template::copy_into(dir)?;
    write_data_dir(dir, &files)?;
    Ok(GenerateStats {
        endpoints: inputs.len(),
        qps: inputs.iter().map(|e| e.qps.len()).sum(),
        files: files.len(),
        template_files,
    })
}

/// POST /webview/:name/data/generate
///
/// (Re)builds the WebView's `data-new-2/` folder from its current members and
/// their saved QPs, so the static pages in "Full Preview" show today's data,
/// and copies the static template's pages into the folder (see
/// `webview_template`). `{ok, name, endpoints, qps, files, template_files,
/// path}`; **404** for a WebView that doesn't exist.
pub async fn generate_webview_data(State(state): State<AppState>, Path(name): Path<String>) -> (StatusCode, Json<Value>) {
    let res = tokio::task::spawn_blocking(move || -> Result<Value, (StatusCode, String)> {
        let flavor = Flavor::Web;
        flavor.validate_name(&name).map_err(|e| (StatusCode::BAD_REQUEST, e))?;
        let exists = open_catalog(&state)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?
            .get(ViewKind::Webview, &name)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:?}")))?
            .is_some();
        if !exists {
            return Err((StatusCode::NOT_FOUND, flavor.not_found(&name)));
        }
        let membership = open_existing_membership(&state, ViewKind::Webview, &name)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let dir = flavor.dir(&state, &name);
        std::fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        let stats = generate_blocking(&state, &membership, &dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
        Ok(json!({
            "ok": true,
            "name": name,
            "endpoints": stats.endpoints,
            "qps": stats.qps,
            "files": stats.files,
            "template_files": stats.template_files,
            "path": DATA_FOLDER,
        }))
    })
    .await;

    match res {
        Ok(Ok(body)) => (StatusCode::OK, Json(body)),
        Ok(Err((status, e))) => (status, Json(json!({ "ok": false, "error": e }))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "ok": false, "error": e.to_string() }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn qp(status: i32, ms: i32) -> QpInput {
        QpInput {
            request: json!({ "q": "x" }),
            response: json!([{ "id": 1 }]),
            headers: json!({
                "request_headers": { "Authorization": "Bearer abc", "Content-Type": "application/json" },
                "response_headers": { "content-type": "application/json; charset=utf-8" }
            }),
            status_code: Some(status),
            response_time_ms: Some(ms),
            request_bytes: 10,
            response_bytes: 2048,
        }
    }

    fn ep(eid: &str, url: &str, method: &str, tags: &[&str], qps: Vec<QpInput>) -> EndpointInput {
        EndpointInput {
            eid: eid.to_string(),
            endpoint_str: url.to_string(),
            method: method.to_string(),
            annotation: format!("note {eid}"),
            tags: tags.iter().map(|t| t.to_string()).collect(),
            qps,
        }
    }

    fn get<'a>(files: &'a [(String, Value)], rel: &str) -> &'a Value {
        &files.iter().find(|(p, _)| p == rel).unwrap_or_else(|| panic!("no file {rel}")).1
    }

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "edms-webview-data-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn two_endpoints() -> Vec<EndpointInput> {
        vec![
            ep("E0002-AAA", "https://x.com/api/users?page=2", "post", &["users", "auth"], vec![qp(201, 30)]),
            ep("E0001-AAA", "https://x.com/api/users", "GET", &["users"], vec![qp(200, 12), qp(404, 8)]),
        ]
    }

    #[test]
    fn the_all_eids_files_describe_every_endpoint() {
        let files = build_files(&two_endpoints()).unwrap();

        assert_eq!(get(&files, "allEIDs/EndpointIndex.json"), &json!([{ "eid": "E0001-AAA" }, { "eid": "E0002-AAA" }]));
        assert_eq!(get(&files, "allEIDs/AllTags.json"), &json!(["auth", "users"]));
        assert_eq!(get(&files, "allEIDs/Tags_EID.json"), &json!({ "auth": ["E0002-AAA"], "users": ["E0001-AAA", "E0002-AAA"] }));
        assert_eq!(get(&files, "allEIDs/AllEndpointSegments.json"), &json!(["api", "users"]));
        assert_eq!(
            get(&files, "allEIDs/EndpointSegments_EID.json"),
            &json!({ "api": ["E0001-AAA", "E0002-AAA"], "users": ["E0001-AAA", "E0002-AAA"] })
        );
        assert_eq!(
            get(&files, "allEIDs/meta-data.json"),
            &json!({ "endpoints": 2, "path": "./data-new-2", "tags": 2, "segments": 2 })
        );
    }

    #[test]
    fn endpoints_with_one_path_are_grouped_by_method() {
        let files = build_files(&two_endpoints()).unwrap();
        let grouped = get(&files, "allEIDs/EndpointGrouped.json");
        let path = &grouped["/api/users"];
        assert_eq!(path["GET"]["eid"], "E0001-AAA");
        assert_eq!(path["GET"]["qpPairs"], 2);
        assert_eq!(path["POST"]["eid"], "E0002-AAA");
        assert_eq!(path["POST"]["tags"], json!(["auth", "users"]));
        assert_eq!(path["POST"]["status"], "active");
        // the query string isn't part of the path
        assert!(grouped.as_object().unwrap().keys().all(|k| !k.contains('?')));
    }

    #[test]
    fn two_endpoints_with_the_same_path_and_method_keep_the_lowest_eid_in_the_group() {
        let eps = vec![
            ep("E0009-AAA", "https://x.com/api/a?x=2", "GET", &[], vec![]),
            ep("E0003-AAA", "https://x.com/api/a?x=1", "GET", &[], vec![]),
        ];
        let files = build_files(&eps).unwrap();
        assert_eq!(get(&files, "allEIDs/EndpointGrouped.json")["/api/a"]["GET"]["eid"], "E0003-AAA");
        // ...but both are listed, and both have their own folder
        assert_eq!(get(&files, "allEIDs/EndpointIndex.json").as_array().unwrap().len(), 2);
        get(&files, "EIDs/E0009-AAA/E0009-AAA.json");
    }

    #[test]
    fn an_endpoint_file_and_one_file_per_qp_are_written() {
        let files = build_files(&two_endpoints()).unwrap();
        let e = get(&files, "EIDs/E0001-AAA/E0001-AAA.json");
        assert_eq!(e["eid"], "E0001-AAA");
        assert_eq!(e["qpPairs"], 2);
        assert_eq!(e["count"], 4);
        assert_eq!(e["method"], "GET");
        assert_eq!(e["path"], "/api/users");
        assert_eq!(e["annotation"], "note E0001-AAA");

        let req = get(&files, "EIDs/E0001-AAA/request-2.json");
        assert_eq!(req["request_id"], "E0001-AAA-request2");
        assert_eq!(req["endpoint_id"], "E0001-AAA");
        assert_eq!(req["meta_data"]["method"], "GET");
        assert_eq!(req["meta_data"]["content_type"], "application/json");
        assert_eq!(req["meta_data"]["authorization"], "Bearer");
        assert_eq!(req["meta_data"]["request_size"], "10 B");
        assert_eq!(req["body"]["data"], json!({ "q": "x" }));
        assert_eq!(req["body"]["headers"]["Authorization"], "Bearer abc");

        let res = get(&files, "EIDs/E0001-AAA/response-2.json");
        assert_eq!(res["response_id"], "E0001-AAA-response2");
        assert_eq!(res["meta_data"]["status_code"], 404);
        assert_eq!(res["meta_data"]["response_time"], "8 ms");
        assert_eq!(res["meta_data"]["response_size"], "2.0 KB");
        assert_eq!(res["meta_data"]["content_type"], "application/json; charset=utf-8");
        assert_eq!(res["body"], json!([{ "id": 1 }]));

        let hdr = get(&files, "EIDs/E0001-AAA/header-1.json");
        assert_eq!(hdr["request_id"], "E0001-AAA-request1");
        assert_eq!(hdr["response_id"], "E0001-AAA-response1");
        assert_eq!(hdr["response_headers"]["content-type"], "application/json; charset=utf-8");
    }

    #[test]
    fn an_endpoint_without_qps_has_only_its_own_file() {
        let files = build_files(&[ep("E0005-AAA", "https://x.com/a", "GET", &[], vec![])]).unwrap();
        assert_eq!(get(&files, "EIDs/E0005-AAA/E0005-AAA.json")["qpPairs"], 0);
        assert!(!files.iter().any(|(p, _)| p.starts_with("EIDs/E0005-AAA/request-")));
        assert_eq!(get(&files, "allEIDs/Tags_EID.json"), &json!({}));
    }

    #[test]
    fn a_qp_with_nothing_saved_yet_still_gets_its_three_files() {
        let mut empty = qp(200, 1);
        empty.response = Value::Null;
        empty.status_code = None;
        empty.response_time_ms = None;
        empty.headers = json!({});
        let files = build_files(&[ep("E0005-AAA", "https://x.com/a", "GET", &[], vec![empty])]).unwrap();
        let res = get(&files, "EIDs/E0005-AAA/response-1.json");
        assert_eq!(res["meta_data"]["status_code"], Value::Null);
        assert_eq!(res["meta_data"]["response_time"], "");
        assert_eq!(res["body"], Value::Null);
        assert_eq!(get(&files, "EIDs/E0005-AAA/header-1.json")["request_headers"], json!({}));
        assert_eq!(get(&files, "EIDs/E0005-AAA/request-1.json")["meta_data"]["authorization"], "None");
    }

    #[test]
    fn an_eid_that_is_not_a_plain_name_is_refused() {
        for bad in ["", "../x", "a/b", "a\\b", ".hidden", "a:b"] {
            assert!(build_files(&[ep(bad, "https://x.com/a", "GET", &[], vec![])]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn size_is_written_like_the_sample() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(10 * 1024), "10.0 KB");
        assert_eq!(human_size(3 * 1024 * 1024 + 512 * 1024), "3.5 MB");
    }

    #[test]
    fn the_folder_is_written_and_then_replaced_as_a_whole() {
        let dir = temp_dir("write");
        write_data_dir(&dir, &build_files(&two_endpoints()).unwrap()).unwrap();
        let data = dir.join(DATA_FOLDER);
        assert!(data.join("allEIDs/EndpointIndex.json").is_file());
        assert!(data.join("EIDs/E0001-AAA/request-2.json").is_file());
        // pretty JSON that reads back
        let text = std::fs::read_to_string(data.join("allEIDs/meta-data.json")).unwrap();
        assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["endpoints"], 2);

        // a second run with fewer endpoints leaves nothing of the first
        write_data_dir(&dir, &build_files(&[ep("E0007-AAA", "https://x.com/z", "GET", &[], vec![])]).unwrap()).unwrap();
        assert!(!data.join("EIDs/E0001-AAA").exists());
        assert!(data.join("EIDs/E0007-AAA/E0007-AAA.json").is_file());
        assert!(!dir.join(format!("{DATA_FOLDER}.tmp")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_json_file_that_is_not_json_is_kept_as_text() {
        let dir = temp_dir("read");
        std::fs::write(dir.join("a.json"), "plain text").unwrap();
        std::fs::write(dir.join("b.json"), r#"{"k":1}"#).unwrap();
        assert_eq!(read_json_file(&dir.join("a.json")), Some((json!("plain text"), 10)));
        assert_eq!(read_json_file(&dir.join("b.json")), Some((json!({ "k": 1 }), 7)));
        assert_eq!(read_json_file(&dir.join("missing.json")), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
