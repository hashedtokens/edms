mod config;
mod dashboard_db;
mod date_watcher;
mod qp_service;
mod db;
mod events;
mod handlers;
mod ipc;
mod logging;
mod jobs;
mod state;
mod timer;

use axum::{
    extract::DefaultBodyLimit,
    routing::{get, post},
    Extension, Router,
};
use tower_http::{cors::CorsLayer, trace::TraceLayer};
use tracing::info;

use edms::core::EdmsCore;
use edms::query_loader::QueryMap;
use edms::schema::initialize_schema_from_core;
use std::{net::SocketAddr, sync::Arc};

use handlers::{
    instance::get_instance,
    bookmarks::{remove_from_collection, save_to_collection, ws_load_collection},
    callback::ipc_callback,
    collection_ie::{export_collection_data, import_collection_takeout},
    collection_duplicate::duplicate_collection,
    collection_merge::merge_collections,
    dashboard::{
        compare_daily_snapshots, execute_purge_orphaned, get_crud_operations, get_dashboard_snapshot,
        get_dashboard_snapshot_history, get_purge_audit_report, get_static_data,
        refresh_crud_operations,
    },
    dataview::{dashboard, delete_folder, ws_make_folder_active},
    dev_api::{api_collections, api_history, ws_api},
    endpoints::{create_endpoint, delete_endpoint, lookup_endpoint, update_endpoint_annotation},
    logs::get_logs,
    report_export::export_eqp_report,
    repo::{export_collection, import_collection},
    tags::{add_tag, list_tags_for_endpoint, popular_tags, remove_tag},
    test_view::{
        clear_bookmarks, clear_history, create_qp, delete_history, delete_qp, delete_qps, get_saved_headers, get_saved_request,
        get_saved_response, list_qps, save_bookmark, save_history, stop, update_qp,
        ws_add_from_history_to_bookmark, ws_delete_from_bookmark, ws_load_bookmarks,
        history_cards, ws_load_endpoints, ws_load_history, ws_run,
    },
    view::{home, list_view, test_view, trigger_view_refresh},
    view_catalog::{
        annotate_collection_entry, annotate_repoview_entry, create_collection_entry,
        create_repoview_entry, delete_collection_entry,
        delete_repoview_entry, delete_repoviews_bulk, duplicate_repoview_entry,
        get_collection_entry,
        import_tags_into_collection, list_collection_endpoint_tags, list_collection_endpoints,
        list_collections,
        remove_endpoint_from_collection, rename_collection_entry,
        rename_repoview_entry,
    },
    view_tags::{
        create_collections_tag, create_repoview_tag, create_webview_tag, delete_collections_tags,
        delete_repoview_tags, delete_webview_tags, list_collections_tags, list_repoview_tags,
        list_webview_tags, rename_collections_tag, rename_repoview_tag, rename_webview_tag,
    },
    collection_tag_memberships::{
        add_collection_tag, collections_by_tag, list_collection_tags, remove_collection_tag,
    },
    repoview_tag_memberships::{
        add_repoview_tag, list_repoview_tags_for_name, remove_repoview_tag, repoviews_by_tag,
    },
    import_export::{import_export_check, import_export_table},
    jobs::{get_job, list_jobs, ws_jobs},
    repoview_combine::combine_repoviews,
    view_flavor::Flavor,
    webview_data::generate_webview_data,
    webview_front_page::{get_front_page, save_front_page, MAX_FRONT_PAGE_BYTES},
    webview_preview::{preview_webview_file, preview_webview_index, redirect_to_preview_dir},
    repoview_ie::{export_repoview, import_repoview, takeout_repoview},
    repoview_index::{convert_repoview_to_collection, get_repoview_entry, list_repoviews},
    repoview_tables::{generate_repoview_tables, get_repoview_table_file, list_repoview_tables},
};

/// The routes RepoView and WebView share (v1.0: same model, same UI), added
/// once per flavor under `/repoview/...` and `/webview/...`. The flavor
/// reaches the handlers as an `Extension`. Only the central tag-count routes
/// (`/{view}/tags/...`) are registered separately, above.
fn list_view_routes(flavor: Flavor) -> Router<state::AppState> {
    let p = flavor.route();
    let mut router = Router::new()
        .route(&format!("/{p}/create"), post(create_repoview_entry))
        .route(&format!("/{p}/delete"), post(delete_repoviews_bulk))
        .route(&format!("/{p}/list"), get(list_repoviews))
        .route(&format!("/{p}/import"), post(import_repoview))
        .route(&format!("/{p}/combine"), post(combine_repoviews))
        .route(&format!("/{p}/by-tag/:tagname"), get(repoviews_by_tag))
        .route(&format!("/{p}/:name"), get(get_repoview_entry))
        .route(&format!("/{p}/:name/rename"), post(rename_repoview_entry))
        .route(&format!("/{p}/:name/annotation"), post(annotate_repoview_entry))
        .route(&format!("/{p}/:name/delete"), post(delete_repoview_entry))
        .route(&format!("/{p}/:name/duplicate"), post(duplicate_repoview_entry))
        .route(&format!("/{p}/:name/membership-tags/add"), post(add_repoview_tag))
        .route(&format!("/{p}/:name/membership-tags/remove"), post(remove_repoview_tag))
        .route(&format!("/{p}/:name/membership-tags"), get(list_repoview_tags_for_name))
        .route(&format!("/{p}/:name/convert-to-collection"), post(convert_repoview_to_collection))
        .route(&format!("/{p}/:name/takeout"), post(takeout_repoview))
        .route(&format!("/{p}/:name/export"), post(export_repoview));
    router = match flavor {
        // A RepoView's folder holds generated Tables-*.md...
        Flavor::Repo => router
            .route("/repoview/:name/tables/generate", post(generate_repoview_tables))
            .route("/repoview/:name/tables", get(list_repoview_tables))
            .route("/repoview/:name/tables/:file", get(get_repoview_table_file)),
        // ...a WebView's holds front-page.json ("Modify Frontpage").
        // axum caps a request body at 2 MB unless told otherwise; a front page
        // may be up to MAX_FRONT_PAGE_BYTES, and so may its rendered `html`
        // (plus the JSON wrapper around them).
        Flavor::Web => router
            .route(
                "/webview/:name/front-page",
                get(get_front_page)
                    .post(save_front_page)
                    .layer(DefaultBodyLimit::max(2 * MAX_FRONT_PAGE_BYTES + 1024)),
            )
            // "Full Preview": the files in the WebView's own folder
            .route("/webview/:name/preview", get(redirect_to_preview_dir))
            .route("/webview/:name/preview/", get(preview_webview_index))
            .route("/webview/:name/preview/*path", get(preview_webview_file))
            // (re)builds the data-new-2/ folder the static pages read
            .route("/webview/:name/data/generate", post(generate_webview_data)),
    };
    router.layer(Extension(flavor))
}

/// Resolves the EDMS storage root, per Ravi (2026-09-14): one single point
/// of configuration, a relative path, and the app never creates the
/// top-level directory itself — the user has to. Priority:
///
/// 1. `EDMS_ROOT` env var — an explicit override (this is what
///    docker-compose sets); always trusted as-is, no existence/location
///    checks, since it's already an explicit deployment decision.
/// 2. `config.yaml`'s `storage.root` — a relative path, resolved against
///    the process's working directory. Rejected (falls through to #3) if
///    it resolves inside this repo or the `init/` folder, or if the
///    directory doesn't exist yet.
/// 3. Neither — the old walk-up default, flagged unconfigured.
///
/// Returns `(root, configured)`. `configured = false` means: still
/// running (never hard-blocks), but the frontend should show a warning —
/// see `storage_configured` on `AppState`, surfaced via `/dashboard/static`.
fn resolve_storage_root(config: &config::AppConfig) -> (std::path::PathBuf, bool) {
    if let Ok(env_root) = std::env::var("EDMS_ROOT") {
        return (std::path::PathBuf::from(env_root), true);
    }

    if let Some(rel) = config.storage.root.as_deref().filter(|s| !s.trim().is_empty()) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        // `Path::join` is purely lexical — it does NOT resolve `..`
        // components, so ".../webserver/../../../foo" would otherwise
        // still lexically "start with" the repo root even though it
        // points outside it. Normalize before any containment check.
        // Can't use `canonicalize()` here — the directory usually doesn't
        // exist yet (that's the whole point of this check).
        let resolved = normalize_lexically(&cwd.join(rel));

        let inside_init = resolved
            .components()
            .any(|c| c.as_os_str() == std::ffi::OsStr::new("init"));
        let inside_repo = find_repo_root(&cwd)
            .map(|repo_root| resolved.starts_with(&normalize_lexically(&repo_root)))
            .unwrap_or(false);

        if inside_init || inside_repo {
            eprintln!(
                "[storage] configured storage.root '{}' resolves inside the \
                 repo/init directory — refusing to use it. Point it \
                 somewhere outside the repo instead.",
                resolved.display()
            );
        } else if !resolved.exists() {
            eprintln!(
                "[storage] configured storage.root '{}' does not exist yet — \
                 create it, then restart. Running against a fallback \
                 location until then.",
                resolved.display()
            );
        } else {
            return (resolved, true);
        }
    }

    (compute::folder_manager::default_root_path(), false)
}

/// Lexically resolves `.`/`..` components without touching the
/// filesystem (unlike `canonicalize()`, works on paths that don't exist
/// yet). `..` past the root is just dropped, same as most shells.
fn normalize_lexically(path: &std::path::Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Walks up from `start` looking for a `.git` directory, to detect when a
/// configured storage path resolves inside this checkout.
fn find_repo_root(start: &std::path::Path) -> Option<std::path::PathBuf> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if d.join(".git").exists() {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // Config loads first — storage-root resolution below depends on it.
    let app_config = std::env::var("EDMS_CONFIG_PATH")
        .unwrap_or_else(|_| "config.yaml".to_string());
    let config = Arc::new(config::AppConfig::from_file_or_default(&app_config));

    //Folder structure
    let (root, storage_configured) = resolve_storage_root(&config);
    println!(
        "Initializing EDMS root at: {:?} (configured: {})",
        root, storage_configured
    );
    if !storage_configured {
        eprintln!(
            "[storage] WARNING: no valid storage.root configured — running \
             against a fallback location. Set `storage.root` in {app_config} \
             to a relative path outside this repo, create that directory \
             yourself, then restart."
        );
    }

    compute::folder_manager::verify_and_init(&root)
        .expect("Failed to initialize system folders");

    let log_writer = logging::AppLogWriter::new(&root).expect("Failed to open log file");
    tracing_subscriber::fmt()
        .with_target(false)
        .with_writer(move || log_writer.clone())
        .init();

    // Made on first start, so the ID exists before anything asks for it.
    if let Err(e) = handlers::instance::load_or_create(&root) {
        tracing::warn!("instance ID not available: {e}");
    }

    let db_path = std::env::var("EDMS_DB_PATH").unwrap_or_else(|_| "edms.db".to_string());


    let core = Arc::new(EdmsCore::new(&db_path));
    core.connect().map_err(|e| anyhow::anyhow!("{e:?}"))?;
    initialize_schema_from_core(&core).map_err(|e| anyhow::anyhow!("{e:?}"))?;

    let dashboard_conn = dashboard_db::init_dashboard_db(&root)
        .expect("Failed to initialize dashboard database");

    match dashboard_db::take_snapshot(&dashboard_conn, std::path::Path::new(&db_path), &root) {
        Ok(snapshot) => info!("Dashboard snapshot taken: {:?}", snapshot),
        Err(e) => tracing::warn!("Failed to take dashboard snapshot: {e}"),
    }

    match dashboard_db::rotate_old_snapshots(&dashboard_conn) {
        Ok(deleted) if deleted > 0 => info!("Rotated {deleted} old dashboard snapshot(s) on startup"),
        Ok(_) => {}
        Err(e) => tracing::warn!("Failed to rotate old snapshots on startup: {e}"),
    }

    let queries = Arc::new(QueryMap::load());
    let state = state::AppState::new(
        core,
        queries,
        dashboard_conn,
        std::path::PathBuf::from(&db_path),
        root.clone(),
        storage_configured,
        config,
    );

    // Date-change watcher — captures a daily snapshot for the day that just
    // ended whenever the calendar date actually rolls over. Polls rather
    // than a true OS push-notification (no portable one exists), but keyed
    // on comparing the actual date, not a 24h interval, so it can't drift
    // out of alignment with real calendar days.
    //
    // `last_date` starts from the DB's own memory (latest captured daily
    // snapshot), not blindly from today — so a restart during downtime that
    // spanned a rollover logs the gap instead of silently losing track of it.
    {
        let state = state.clone();
        tokio::spawn(async move {
            let mut last_date = {
                let conn = state.dashboard_conn.lock().unwrap();
                date_watcher::initial_last_date(&conn, chrono::Utc::now().date_naive())
            };
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                let current_date = chrono::Utc::now().date_naive();
                let conn = state.dashboard_conn.lock().unwrap();
                last_date = date_watcher::check_date_rollover(
                    &conn,
                    &state.db_path,
                    &state.storage_root,
                    last_date,
                    current_date,
                );
            }
        });
    }

    let app = Router::new()
        .route("/home", get(home))
        .route("/instance", get(get_instance))
        .route("/endpoints/create", post(create_endpoint))
        .route("/endpoints/lookup", get(lookup_endpoint))
        .route("/endpoints/:endpoint_id/delete", post(delete_endpoint))
        .route("/endpoints/:endpoint_id/annotation", post(update_endpoint_annotation))
        .route("/test-view", get(test_view))
        .route("/list-view", get(list_view))
        .route("/view/refresh", post(trigger_view_refresh))
        .route("/test-view/endpoints/load", get(ws_load_endpoints))
        .route("/test-view/:collection/bookmarks/load", get(ws_load_bookmarks))
        .route("/test-view/history/load", get(ws_load_history))
        .route("/test-view/history/cards", get(history_cards))
        .route("/test-view/run", get(ws_run))
        .route("/test-view/stop", post(stop))
        .route("/test-view/save/history", post(save_history))
        .route("/test-view/save/bookmark", post(save_bookmark))
        .route("/test-view/:bookmark/add", get(ws_add_from_history_to_bookmark))
        .route("/test-view/:bookmark/delete", get(ws_delete_from_bookmark))
        .route("/test-view/:endpoint_id/request/:request_number", get(get_saved_request))
        .route("/test-view/:endpoint_id/response/:request_number", get(get_saved_response))
        .route("/test-view/:endpoint_id/headers/:request_number", get(get_saved_headers))
        .route("/test-view/:endpoint_id/qps", get(list_qps))
        .route("/test-view/:endpoint_id/qps/create", post(create_qp))
        .route("/test-view/:endpoint_id/qps/delete", post(delete_qps))
        .route("/test-view/:endpoint_id/qps/:request_number/update", post(update_qp))
        .route("/test-view/:endpoint_id/qps/:request_number/delete", post(delete_qp))
        .route("/test-view/history/clearall", post(clear_history))
        .route("/test-view/history/delete", post(delete_history))
        .route("/test-view/:collection/bookmark/clearall", post(clear_bookmarks))
        .route("/bookmarks/:collection/load", get(ws_load_collection))
        .route("/bookmarks/:collection/:endpoint_id/save", post(save_to_collection))
        .route("/bookmarks/:collection/:endpoint_id/unsave", post(remove_from_collection))
        .route("/dataview/:folder/delete", post(delete_folder))
        // the Merge dialog calls the /dataview path; /collections/:name/merge is the same thing
        .route("/dataview/:folder/merge", post(merge_collections))
        .route("/dataview/:folder/active", get(ws_make_folder_active))
        .route("/dataview/dashboard", get(dashboard))
        .route("/dashboard/snapshot", get(get_dashboard_snapshot))
        .route("/dashboard/snapshot/history", get(get_dashboard_snapshot_history))
        .route("/dashboard/static", get(get_static_data))
        .route("/dashboard/crud-operations", get(get_crud_operations))
        .route("/dashboard/crud-operations/refresh", post(refresh_crud_operations))
        .route("/dashboard/compare", get(compare_daily_snapshots))
        .route("/purge_audit_report", get(get_purge_audit_report))
        .route("/purge_orphaned", post(execute_purge_orphaned))
        .route("/collections/create", post(create_collection_entry))
        .route("/collections/list", get(list_collections))
        .route("/collections/:name", get(get_collection_entry))
        .route("/collections/:name/rename", post(rename_collection_entry))
        .route("/collections/:name/annotation", post(annotate_collection_entry))
        .route("/collections/:name/delete", post(delete_collection_entry))
        .route("/collections/:name/merge", post(merge_collections))
        .route("/collections/:name/duplicate", post(duplicate_collection))
        .route("/collections/:name/export", post(export_collection_data))
        .route("/collections/import", post(import_collection_takeout))
        .route("/collections/:name/endpoints/remove", post(remove_endpoint_from_collection))
        .route("/collections/:name/endpoints", get(list_collection_endpoints))
        .route("/collections/:name/tags/import", post(import_tags_into_collection))
        .route("/collections/:name/tags/endpoints", get(list_collection_endpoint_tags))
        .route("/collections/tags/create", post(create_collections_tag))
        .route("/collections/tags/delete", post(delete_collections_tags))
        .route("/collections/tags/rename", post(rename_collections_tag))
        .route("/collections/tags/list", get(list_collections_tags))
        .route("/webview/tags/create", post(create_webview_tag))
        .route("/webview/tags/delete", post(delete_webview_tags))
        .route("/webview/tags/rename", post(rename_webview_tag))
        .route("/webview/tags/list", get(list_webview_tags))
        .route("/repoview/tags/create", post(create_repoview_tag))
        .route("/repoview/tags/delete", post(delete_repoview_tags))
        .route("/repoview/tags/rename", post(rename_repoview_tag))
        .route("/repoview/tags/list", get(list_repoview_tags))
        .merge(list_view_routes(Flavor::Repo))
        .merge(list_view_routes(Flavor::Web))
        .route("/tags/popular", get(popular_tags))
        .route("/tags/:endpoint_id", get(list_tags_for_endpoint))
        .route("/tags/:endpoint_id/add", post(add_tag))
        .route("/tags/:endpoint_id/remove", post(remove_tag))
        .route("/collections/:name/membership-tags/add", post(add_collection_tag))
        .route("/collections/:name/membership-tags/remove", post(remove_collection_tag))
        .route("/collections/:name/membership-tags", get(list_collection_tags))
        .route("/collections/by-tag/:tagname", get(collections_by_tag))
        .route("/repo/:collection/:filename/export", get(export_collection))
        .route("/repo/:collection/:filename/import", post(import_collection))
        .route("/reports/:endpoint_id/export", post(export_eqp_report))
        .route("/import-export/table", get(import_export_table))
        .route("/import-export/check", post(import_export_check))
        .route("/share/prepare", post(handlers::share::prepare))
        .route("/share/meta", get(handlers::share_cloud::meta))
        .route("/share/inbox/:type/:file", post(handlers::share_cloud::inbox))
        .route("/share/events", post(handlers::share_cloud::add_event))
        .route("/share/audit", get(handlers::share_cloud::audit))
        .route("/jobs", get(list_jobs))
        .route("/jobs/ws", get(ws_jobs))
        // Dev API: push one QP for one endpoint without the UI. The paths
        // are served with and without the trailing slash.
        .route("/hashedtokens/edms/api/history", post(api_history))
        .route("/hashedtokens/edms/api/history/", post(api_history))
        .route("/hashedtokens/edms/api/collections", post(api_collections))
        .route("/hashedtokens/edms/api/collections/", post(api_collections))
        .route("/hashedtokens/edms/api/ws", get(ws_api))
        .route("/jobs/:id", get(get_job))
        .route("/internal/callback", post(ipc_callback))
        .route("/logs", get(get_logs))
        .layer(CorsLayer::permissive())
        .layer(TraceLayer::new_for_http())
        .with_state(state.clone());

    let addr = SocketAddr::from(([0, 0, 0, 0], 3000));
    info!("Listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await?;

    // Index existing request snapshots into duplicate store with endpoint metadata
    let storage_root_str = state.storage_root.clone();
    let store_clone = state.duplicate_store.clone();
    let core_clone = state.core.clone();
    let queries_clone = state.queries.clone();
    tokio::task::spawn_blocking(move || {
        let ep_map: std::collections::HashMap<String, (String, String)> =
            crate::db::list_endpoints(&core_clone, &queries_clone)
                .unwrap_or_default()
                .into_iter()
                .map(|ep| (ep.endpoint_id, (ep.method.unwrap_or_else(|| "GET".to_string()), ep.endpoint_str)))
                .collect();
        store_clone.rebuild_from_storage(&storage_root_str, &ep_map);
    });

    // CRUD Operations: global, one-time processing on launch (Ravi's [1]
    // approach) — spun up via the compute service, same as the Refresh
    // button. Fire-and-forget; result lands later via /internal/callback.
    // Spawned after the listener is bound so the child's callback POST has
    // somewhere to land.
    ipc::spawn_child(
        "compute_crud_operations",
        serde_json::json!({ "db_path": db_path.clone() }),
        3000,
    );

    axum::serve(listener, app).await?;

    Ok(())
}
