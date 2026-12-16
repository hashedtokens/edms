//! The last step of preparing a share: zip an export and send it to the Relay
//! Server's outbox over HTTP. The Relay has no access to EDMS's folders, so
//! this is the only way data reaches it.
//!
//! The zip holds the export's contents at the top, which is what Import reads.
//! The export folder is a working copy and is removed afterwards, sent or not.

use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::Duration;
use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, ZipWriter};

#[derive(Debug, Deserialize)]
pub struct ShareUploadRequest {
    /// The export folder to send, then remove.
    pub export_dir: PathBuf,
    pub relay_url: String,
    /// The name the zip gets in the outbox.
    pub file: String,
    /// Passed through to the result, so the caller sees what the export found.
    #[serde(default)]
    pub details: Value,
}

pub async fn run(req: ShareUploadRequest) -> Result<Value, String> {
    let export_dir = req.export_dir.clone();
    let outcome = upload(req).await;
    let _ = std::fs::remove_dir_all(export_dir);
    outcome
}

async fn upload(req: ShareUploadRequest) -> Result<Value, String> {
    // removed when this function returns, however it returns
    let zip_file = tempfile::Builder::new()
        .suffix(".zip")
        .tempfile()
        .map_err(|e| format!("couldn't make a scratch file: {e}"))?
        .into_temp_path();

    let (from, to) = (req.export_dir.clone(), zip_file.to_path_buf());
    let files = tokio::task::spawn_blocking(move || zip_contents(&from, &to))
        .await
        .map_err(|e| e.to_string())??;

    let body = tokio::fs::File::open(&zip_file).await.map_err(|e| e.to_string())?;
    let bytes = body.metadata().await.map_err(|e| e.to_string())?.len();
    let url = format!("{}/share/outbox/{}", req.relay_url.trim_end_matches('/'), req.file);
    let response = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .build()
        .map_err(|e| e.to_string())?
        .post(&url)
        .header(reqwest::header::CONTENT_TYPE, "application/zip")
        .header(reqwest::header::CONTENT_LENGTH, bytes)
        .body(body)
        .send()
        .await
        .map_err(|e| format!("couldn't send the zip to the Relay Server: {e}"))?;
    if !response.status().is_success() {
        let status = response.status();
        let detail = response.text().await.unwrap_or_default();
        return Err(format!("the Relay Server refused the zip ({status}): {detail}"));
    }

    Ok(json!({
        "file": req.file,
        "bytes": bytes,
        "size": crate::table_view::format_size(bytes),
        "files_in_zip": files,
        "export": req.details,
    }))
}

/// Zips what is inside `dir`. Names in a zip use `/`, whatever the system does:
/// Import refuses a name with a backslash.
pub fn zip_contents(dir: &Path, output: &Path) -> Result<usize, String> {
    if !dir.is_dir() {
        return Err(format!("there is no export at {}", dir.display()));
    }
    let mut zip = ZipWriter::new(File::create(output).map_err(|e| e.to_string())?);
    let mut files = 0;
    for entry in WalkDir::new(dir).sort_by_file_name() {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().is_file() {
            continue;
        }
        let name = entry
            .path()
            .strip_prefix(dir)
            .map_err(|e| e.to_string())?
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        let large = entry.metadata().map_err(|e| e.to_string())?.len() >= u32::MAX as u64;
        zip.start_file(&name, SimpleFileOptions::default().large_file(large))
            .map_err(|e| format!("{name}: {e}"))?;
        let mut source = File::open(entry.path()).map_err(|e| format!("{name}: {e}"))?;
        std::io::copy(&mut source, &mut zip).map_err(|e| format!("{name}: {e}"))?;
        files += 1;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zip_holds_the_contents_with_forward_slashes() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("export");
        std::fs::create_dir_all(export.join("globalEQPData/E1")).unwrap();
        std::fs::write(export.join("repoview-manifest.json"), "{}").unwrap();
        std::fs::write(export.join("globalEQPData/E1/a.json"), "[1]").unwrap();

        let out = dir.path().join("out.zip");
        assert_eq!(zip_contents(&export, &out).unwrap(), 2);
        let mut archive = zip::ZipArchive::new(File::open(out).unwrap()).unwrap();
        let names: Vec<String> = (0..archive.len()).map(|i| archive.by_index(i).unwrap().name().to_string()).collect();
        assert_eq!(names, ["globalEQPData/E1/a.json", "repoview-manifest.json"]);
    }

    #[tokio::test]
    async fn the_export_is_removed_even_when_the_relay_is_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let export = dir.path().join("export");
        std::fs::create_dir_all(&export).unwrap();
        std::fs::write(export.join("a.json"), "{}").unwrap();
        let req = ShareUploadRequest {
            export_dir: export.clone(),
            relay_url: "http://127.0.0.1:1".into(),
            file: "x.zip".into(),
            details: Value::Null,
        };
        assert!(run(req).await.unwrap_err().contains("couldn't send"));
        assert!(!export.exists());
    }
}
