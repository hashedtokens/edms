//! The static pages of a WebView: the template in `frontend/webview-template`
//! (Shivanshu), copied into the WebView's own folder so "Full Preview" serves
//! them next to `index.html` and `data-new-2/`.
//!
//! What is copied (and nothing else):
//! - the pages in [`TEMPLATE_PAGES`] (`Dashboard.html`, `listview.html`, ...),
//! - the folders in [`TEMPLATE_DIRS`] (`assets/`, `new-Scripts/`).
//!
//! Not copied: `index.html` and `front-page.json` (the user's own front page),
//! `data-new-2/` (generated, see `webview_data`), and the template's sources
//! (`TypeScripts/`, `package.json`, `node_modules/`, ...). Symlinks are never
//! followed. A folder is replaced as a whole on every copy, so a file removed
//! from the template is removed from the WebView too.
//!
//! The template is not part of the backend's own build (the Docker image is
//! built from `backend/` only), so it is looked up on disk: `EDMS_WEBVIEW_TEMPLATE`
//! if set, else the first of [`TEMPLATE_CANDIDATES`] that is a folder (the
//! compose file mounts it at `/app/webview-template`). With no template found
//! nothing is copied and the WebView is still created: the pages are an
//! addition, not something a WebView needs to exist.

use std::path::{Path as FsPath, PathBuf};

/// The template's own pages, which are the only HTML files EDMS puts in a
/// WebView's folder. "Full Preview" lets exactly these (and only at the top of
/// the folder) run scripts; see `webview_preview`. `index.html` is the user's
/// and is never one of them.
pub const TEMPLATE_PAGES: [&str; 4] = ["Dashboard.html", "listview.html", "webview.html", "Single-EQP.html"];

/// The template's folders that the pages load files from.
pub const TEMPLATE_DIRS: [&str; 2] = ["assets", "new-Scripts"];

/// Where to look when `EDMS_WEBVIEW_TEMPLATE` isn't set, relative to the
/// working directory: the compose mount, then the repo checkout (run from
/// `backend/webserver` with `cargo run`, or from `backend/`).
const TEMPLATE_CANDIDATES: [&str; 4] = [
    "webview-template",
    "/app/webview-template",
    "../../frontend/webview-template",
    "../frontend/webview-template",
];

/// The template folder to copy from, if there is one.
pub(crate) fn find_template_dir() -> Option<PathBuf> {
    pick_template_dir(std::env::var("EDMS_WEBVIEW_TEMPLATE").ok().as_deref(), &TEMPLATE_CANDIDATES)
}

fn pick_template_dir(configured: Option<&str>, candidates: &[&str]) -> Option<PathBuf> {
    if let Some(path) = configured.map(str::trim).filter(|p| !p.is_empty()) {
        // an explicit setting is never second-guessed: if it is wrong, nothing is copied
        let path = PathBuf::from(path);
        return path.is_dir().then_some(path);
    }
    candidates.iter().map(PathBuf::from).find(|p| p.is_dir())
}

/// A plain file or folder, not a symlink (a template that links out of itself
/// is not followed).
fn plain_kind(path: &FsPath) -> Option<std::fs::FileType> {
    std::fs::symlink_metadata(path).ok().map(|m| m.file_type()).filter(|t| !t.is_symlink())
}

/// Copies the files of `src` into `dst`, recursively; returns how many.
fn copy_tree(src: &FsPath, dst: &FsPath) -> Result<usize, String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("couldn't create {}: {e}", dst.display()))?;
    let mut copied = 0;
    for entry in std::fs::read_dir(src).map_err(|e| format!("couldn't read {}: {e}", src.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let (from, to) = (entry.path(), dst.join(entry.file_name()));
        match plain_kind(&from) {
            Some(kind) if kind.is_dir() => copied += copy_tree(&from, &to)?,
            Some(kind) if kind.is_file() => {
                std::fs::copy(&from, &to).map_err(|e| format!("couldn't copy {}: {e}", from.display()))?;
                copied += 1;
            }
            _ => {} // a symlink or anything else that isn't a file
        }
    }
    Ok(copied)
}

/// Copies the template's pages and folders from `template` into the WebView
/// folder `dest`. Returns how many files were copied. A page or folder the
/// template doesn't have is skipped.
pub(crate) fn copy_template(template: &FsPath, dest: &FsPath) -> Result<usize, String> {
    std::fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut copied = 0;
    for page in TEMPLATE_PAGES {
        let from = template.join(page);
        if plain_kind(&from).is_some_and(|k| k.is_file()) {
            std::fs::copy(&from, dest.join(page)).map_err(|e| format!("couldn't copy {page}: {e}"))?;
            copied += 1;
        }
    }
    for folder in TEMPLATE_DIRS {
        let from = template.join(folder);
        if !plain_kind(&from).is_some_and(|k| k.is_dir()) {
            continue;
        }
        let to = dest.join(folder);
        if to.exists() {
            std::fs::remove_dir_all(&to).map_err(|e| format!("couldn't replace {}: {e}", to.display()))?;
        }
        copied += copy_tree(&from, &to)?;
    }
    Ok(copied)
}

/// Copies the template (wherever it is found) into the WebView folder `dir`.
/// 0 when there is no template to copy from.
pub(crate) fn copy_into(dir: &FsPath) -> Result<usize, String> {
    match find_template_dir() {
        Some(template) => copy_template(&template, dir),
        None => {
            tracing::warn!(
                "no WebView template found (set EDMS_WEBVIEW_TEMPLATE, or mount it at /app/webview-template): \
                 the static pages are not copied into {}",
                dir.display()
            );
            Ok(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_dir(tag: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "edms-webview-template-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A template with the things that must be copied and the things that must not.
    fn template() -> PathBuf {
        let t = temp_dir("tpl");
        for page in TEMPLATE_PAGES {
            write(t.join(page), &format!("<!-- {page} -->"));
        }
        write(t.join("index.html"), "<!-- the template's own index -->");
        write(t.join("other.html"), "<!-- not a template page -->");
        write(t.join("assets/img/logo.png"), "png");
        write(t.join("new-Scripts/index.js"), "export {}");
        write(t.join("new-Scripts/webview.js"), "import './index.js'");
        write(t.join("data-new-2/allEIDs/AllTags.json"), "[\"sample\"]");
        write(t.join("TypeScripts/webview.ts"), "ts");
        write(t.join("package.json"), "{}");
        write(t.join("node_modules/x/index.js"), "x");
        t
    }

    #[test]
    fn only_the_pages_and_their_folders_are_copied() {
        let (t, dest) = (template(), temp_dir("dest"));
        let copied = copy_template(&t, &dest).unwrap();

        for page in TEMPLATE_PAGES {
            assert!(dest.join(page).is_file(), "{page}");
        }
        assert!(dest.join("assets/img/logo.png").is_file());
        assert!(dest.join("new-Scripts/index.js").is_file());
        assert!(dest.join("new-Scripts/webview.js").is_file());
        assert_eq!(copied, 4 + 1 + 2);

        for left_out in ["index.html", "other.html", "data-new-2", "TypeScripts", "package.json", "node_modules"] {
            assert!(!dest.join(left_out).exists(), "{left_out} must not be copied");
        }
        std::fs::remove_dir_all(t).unwrap();
        std::fs::remove_dir_all(dest).unwrap();
    }

    #[test]
    fn the_users_own_files_are_never_touched() {
        let (t, dest) = (template(), temp_dir("own"));
        write(dest.join("index.html"), "<h1>my front page</h1>");
        write(dest.join("front-page.json"), "{\"type\":\"doc\"}");
        write(dest.join("data-new-2/allEIDs/AllTags.json"), "[\"mine\"]");
        copy_template(&t, &dest).unwrap();

        assert_eq!(std::fs::read_to_string(dest.join("index.html")).unwrap(), "<h1>my front page</h1>");
        assert_eq!(std::fs::read_to_string(dest.join("front-page.json")).unwrap(), "{\"type\":\"doc\"}");
        assert_eq!(std::fs::read_to_string(dest.join("data-new-2/allEIDs/AllTags.json")).unwrap(), "[\"mine\"]");
        std::fs::remove_dir_all(t).unwrap();
        std::fs::remove_dir_all(dest).unwrap();
    }

    #[test]
    fn a_second_copy_replaces_the_folders_as_a_whole() {
        let (t, dest) = (template(), temp_dir("again"));
        copy_template(&t, &dest).unwrap();
        // the template drops one script and changes another
        std::fs::remove_file(t.join("new-Scripts/webview.js")).unwrap();
        write(t.join("new-Scripts/index.js"), "export const v = 2");
        copy_template(&t, &dest).unwrap();

        assert!(!dest.join("new-Scripts/webview.js").exists());
        assert_eq!(std::fs::read_to_string(dest.join("new-Scripts/index.js")).unwrap(), "export const v = 2");
        std::fs::remove_dir_all(t).unwrap();
        std::fs::remove_dir_all(dest).unwrap();
    }

    #[test]
    fn a_template_missing_some_pages_and_folders_copies_what_it_has() {
        let (t, dest) = (temp_dir("small"), temp_dir("small-dest"));
        write(t.join("Dashboard.html"), "d");
        assert_eq!(copy_template(&t, &dest).unwrap(), 1);
        assert!(dest.join("Dashboard.html").is_file());
        assert!(!dest.join("assets").exists());
        std::fs::remove_dir_all(t).unwrap();
        std::fs::remove_dir_all(dest).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_the_template_are_not_followed() {
        let (t, dest, other) = (template(), temp_dir("link-dest"), temp_dir("link-other"));
        write(other.join("secret.txt"), "secret");
        std::os::unix::fs::symlink(other.join("secret.txt"), t.join("assets/secret.txt")).unwrap();
        std::os::unix::fs::symlink(&other, t.join("new-Scripts/linked")).unwrap();
        std::fs::remove_file(t.join("Dashboard.html")).unwrap();
        std::os::unix::fs::symlink(other.join("secret.txt"), t.join("Dashboard.html")).unwrap();
        copy_template(&t, &dest).unwrap();

        assert!(!dest.join("assets/secret.txt").exists());
        assert!(!dest.join("new-Scripts/linked").exists());
        assert!(!dest.join("Dashboard.html").exists());
        for d in [t, dest, other] {
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    #[test]
    fn the_template_folder_comes_from_the_setting_or_the_first_candidate_that_exists() {
        let (a, b) = (temp_dir("cand-a"), temp_dir("cand-b"));
        let (a_str, b_str) = (a.to_str().unwrap(), b.to_str().unwrap());
        let missing = "definitely/not/here";

        // a setting wins, and a wrong setting is not replaced by a candidate
        assert_eq!(pick_template_dir(Some(a_str), &[b_str]), Some(a.clone()));
        assert_eq!(pick_template_dir(Some(missing), &[b_str]), None);
        // blank setting = not set
        assert_eq!(pick_template_dir(Some("  "), &[missing, b_str]), Some(b.clone()));
        // the first candidate that is a folder
        assert_eq!(pick_template_dir(None, &[missing, a_str, b_str]), Some(a.clone()));
        assert_eq!(pick_template_dir(None, &[missing]), None);
        // a file is not a template folder
        let file = a.join("f.txt");
        std::fs::write(&file, "x").unwrap();
        assert_eq!(pick_template_dir(Some(file.to_str().unwrap()), &[]), None);

        std::fs::remove_dir_all(a).unwrap();
        std::fs::remove_dir_all(b).unwrap();
    }
}
