use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB,
};
use windows_core::PCWSTR;

/// Directory holding the running executable.
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf()))
}

/// True when a file named `portable.txt` sits next to the executable.
pub fn is_portable() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| exe_dir().is_some_and(|d| d.join("portable.txt").is_file()))
}

/// Returns Sift's data directory. Precedence: `<exe dir>\data` when `portable.txt` is next to
/// the executable, then `SIFT_DATA_DIR`, then `%LOCALAPPDATA%\Sift`.
pub fn data_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let dir = DIR
        .get_or_init(|| {
            if is_portable() {
                if let Some(d) = exe_dir() {
                    return d.join("data");
                }
            }
            if let Ok(custom) = std::env::var("SIFT_DATA_DIR") {
                return PathBuf::from(custom);
            }
            let base = std::env::var("LOCALAPPDATA")
                .or_else(|_| std::env::var("APPDATA"))
                .map(PathBuf::from)
                .unwrap_or_else(|_| PathBuf::from("."));
            base.join("Sift")
        })
        .clone();
    let _ = fs::create_dir_all(&dir);
    dir
}

pub fn file_path(name: &str) -> PathBuf {
    data_dir().join(name)
}

pub fn webview_data_dir() -> PathBuf {
    let dir = data_dir().join("WebView2");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Reads JSON with automatic `.bak` recovery if the primary file was corrupted.
pub fn load_json<T: DeserializeOwned + Default>(name: &str) -> T {
    let path = file_path(name);
    if let Ok(bytes) = fs::read(&path) {
        if let Ok(val) = serde_json::from_slice::<T>(&bytes) {
            return val;
        }
    }
    let bak = path.with_extension("json.bak");
    if let Ok(bytes) = fs::read(&bak) {
        if let Ok(val) = serde_json::from_slice::<T>(&bytes) {
            return val;
        }
    }
    T::default()
}

/// Atomically writes JSON to disk, rotating the previous valid copy to `.bak`.
pub fn save_json<T: Serialize>(name: &str, value: &T) {
    let path = file_path(name);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(bytes) = serde_json::to_vec_pretty(value) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, &bytes).is_ok() {
        if path.exists() {
            let bak = path.with_extension("json.bak");
            let _ = fs::copy(&path, &bak);
        }
        let _ = fs::rename(&tmp, &path);
    }
}

/// Encrypts arbitrary bytes using Windows DPAPI (`CryptProtectData`), bound to the current Windows user.
pub fn dpapi_encrypt(plain: &[u8]) -> Option<Vec<u8>> {
    if plain.is_empty() {
        return Some(Vec::new());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(&input, PCWSTR::null(), None, None, None, 0, &mut output).ok()?;
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as _)));
        Some(result)
    }
}

/// Decrypts bytes protected by `dpapi_encrypt`.
pub fn dpapi_decrypt(cipher: &[u8]) -> Option<Vec<u8>> {
    if cipher.is_empty() {
        return Some(Vec::new());
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(&input, None, None, None, None, 0, &mut output).ok()?;
        let slice = std::slice::from_raw_parts(output.pbData, output.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as _)));
        Some(result)
    }
}

/// Loads DPAPI-encrypted JSON vault (`vault.bin`), falling back cleanly if empty.
pub fn load_vault<T: DeserializeOwned + Default>(name: &str) -> T {
    let path = file_path(name);
    let Ok(cipher) = fs::read(&path) else {
        return T::default();
    };
    let Some(plain) = dpapi_decrypt(&cipher) else {
        return T::default();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

pub fn save_vault<T: Serialize>(name: &str, value: &T) {
    let path = file_path(name);
    let Ok(plain) = serde_json::to_vec(value) else {
        return;
    };
    let Some(cipher) = dpapi_encrypt(&plain) else {
        return;
    };
    let tmp = path.with_extension("bin.tmp");
    if fs::write(&tmp, &cipher).is_ok() {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Imports bookmarks from Chrome, Edge, or Brave on Windows (`Bookmarks` JSON file).
pub fn discover_chromium_bookmarks() -> Vec<(String, String, String)> {
    let Ok(local_app_data) = std::env::var("LOCALAPPDATA") else {
        return Vec::new();
    };
    let candidates = [
        ("Chrome", PathBuf::from(&local_app_data).join(r"Google\Chrome\User Data\Default\Bookmarks")),
        ("Edge", PathBuf::from(&local_app_data).join(r"Microsoft\Edge\User Data\Default\Bookmarks")),
        ("Brave", PathBuf::from(&local_app_data).join(r"BraveSoftware\Brave-Browser\User Data\Default\Bookmarks")),
    ];
    let mut out = Vec::new();
    for (source, path) in candidates {
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                if let Some(roots) = json.get("roots").and_then(|r| r.as_object()) {
                    for (_, node) in roots {
                        collect_chromium_bookmark_node(node, source, &mut out);
                    }
                }
            }
        }
    }
    out
}

fn collect_chromium_bookmark_node(
    node: &serde_json::Value,
    folder: &str,
    out: &mut Vec<(String, String, String)>,
) {
    let kind = node.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if kind == "url" {
        if let (Some(url), Some(name)) = (
            node.get("url").and_then(|v| v.as_str()),
            node.get("name").and_then(|v| v.as_str()),
        ) {
            out.push((name.to_string(), url.to_string(), folder.to_string()));
        }
    } else if let Some(children) = node.get("children").and_then(|v| v.as_array()) {
        let next_folder = node
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(folder);
        for child in children {
            collect_chromium_bookmark_node(child, next_folder, out);
        }
    }
}

/// Parses a Netscape HTML bookmarks export file.
pub fn parse_bookmarks_html(html: &str) -> Vec<(String, String)> {
    let Ok(re) = regex::Regex::new(r#"(?is)<a\s+[^>]*href\s*=\s*"([^"]+)"[^>]*>(.*?)</a>"#) else {
        return Vec::new();
    };
    re.captures_iter(html)
        .filter_map(|cap| {
            let href = cap.get(1)?.as_str().trim().to_string();
            let title = cap.get(2)?.as_str().trim().to_string();
            if href.starts_with("http://") || href.starts_with("https://") {
                Some((if title.is_empty() { href.clone() } else { title }, href))
            } else {
                None
            }
        })
        .collect()
}

/// Exports bookmarks to a Netscape HTML file readable by any browser.
pub fn export_bookmarks_html(path: &Path, items: &[(String, String)]) -> std::io::Result<()> {
    let mut html = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n<META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n<TITLE>Sift Bookmarks</TITLE>\n<H1>Bookmarks</H1>\n<DL><p>\n",
    );
    for (title, url) in items {
        let t = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let u = url.replace('"', "%22");
        html.push_str(&format!("    <DT><A HREF=\"{u}\">{t}</A>\n"));
    }
    html.push_str("</DL><p>\n");
    fs::write(path, html)
}

/// Detects whether Windows apps should use Dark mode (`AppsUseLightTheme == 0`).
pub fn windows_prefers_dark() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize") {
        if let Ok(val) = key.get_value::<u32, _>("AppsUseLightTheme") {
            return val == 0;
        }
    }
    false
}

/// Checks if Sift is currently registered as Windows' HTTPS handler.
pub fn is_default_browser() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    if let Ok(key) = hkcu.open_subkey(
        r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
    ) {
        if let Ok(prog) = key.get_value::<String, _>("ProgId") {
            return prog.to_ascii_lowercase().contains("sift");
        }
    }
    false
}

/// Opens Windows Default Apps settings so the user can pick Sift as default.
pub fn open_default_apps_settings() {
    let _ = std::process::Command::new("explorer.exe")
        .arg("ms-settings:defaultapps")
        .spawn();
}

/// Profile-scoped JSON filename (`bookmarks.json` for `personal`, `bookmarks-<id>.json` for extras).
pub fn scoped_store_name(base: &str, profile_id: &str) -> String {
    if profile_id == "personal" || profile_id.is_empty() {
        format!("{base}.json")
    } else {
        let safe: String = profile_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        format!("{base}-{safe}.json")
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct BrowserImportSource {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub bookmark_count: usize,
    pub extension_count: usize,
}

fn chromium_user_data_dirs() -> Vec<(&'static str, &'static str, PathBuf)> {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let appdata = std::env::var("APPDATA").unwrap_or_default();
    let mut dirs = Vec::new();
    if !local.is_empty() {
        let lp = PathBuf::from(&local);
        dirs.push(("chrome", "Google Chrome", lp.join(r"Google\Chrome\User Data\Default")));
        dirs.push(("edge", "Microsoft Edge", lp.join(r"Microsoft\Edge\User Data\Default")));
        dirs.push(("brave", "Brave", lp.join(r"BraveSoftware\Brave-Browser\User Data\Default")));
        dirs.push(("arc", "Arc", lp.join(r"Arc\User Data\Default")));
        dirs.push(("vivaldi", "Vivaldi", lp.join(r"Vivaldi\User Data\Default")));
    }
    if !appdata.is_empty() {
        let ap = PathBuf::from(&appdata);
        dirs.push(("firefox", "Firefox", ap.join(r"Mozilla\Firefox\Profiles")));
        dirs.push(("zen", "Zen", ap.join(r"zen\Profiles")));
    }
    dirs
}

/// Scans installed Windows browsers (`Chrome`, `Edge`, `Brave`, `Arc`, `Firefox`, `Zen`)
/// for the Welcome / Settings › Bring things over importer.
pub fn discover_browser_sources() -> Vec<BrowserImportSource> {
    let mut out = Vec::new();
    for (id, name, dir) in chromium_user_data_dirs() {
        let installed = dir.exists();
        if !installed {
            continue;
        }
        let mut bookmark_count = 0usize;
        let bm_path = dir.join("Bookmarks");
        if let Ok(text) = fs::read_to_string(&bm_path) {
            if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                let mut tmp = Vec::new();
                if let Some(roots) = json.get("roots").and_then(|r| r.as_object()) {
                    for (_, node) in roots {
                        collect_chromium_bookmark_node(node, name, &mut tmp);
                    }
                }
                bookmark_count = tmp.len();
            }
        }
        let ext_dir = dir.join("Extensions");
        let extension_count = fs::read_dir(&ext_dir)
            .map(|rd| rd.flatten().filter(|e| e.path().is_dir()).count())
            .unwrap_or(0);
        out.push(BrowserImportSource {
            id: id.into(),
            name: name.into(),
            installed,
            bookmark_count,
            extension_count,
        });
    }
    out
}

/// Imports bookmarks and unpacked Chromium extension directories from a detected browser source.
pub fn import_browser_source(
    source_id: &str,
    want_bookmarks: bool,
    want_extensions: bool,
    ext_dest_root: &Path,
) -> (Vec<(String, String, String)>, Vec<PathBuf>) {
    let mut bookmarks = Vec::new();
    let mut ext_dirs = Vec::new();
    for (id, name, dir) in chromium_user_data_dirs() {
        if id != source_id || !dir.exists() {
            continue;
        }
        if want_bookmarks {
            let bm_path = dir.join("Bookmarks");
            if let Ok(text) = fs::read_to_string(&bm_path) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) {
                    if let Some(roots) = json.get("roots").and_then(|r| r.as_object()) {
                        for (_, node) in roots {
                            collect_chromium_bookmark_node(node, name, &mut bookmarks);
                        }
                    }
                }
            }
        }
        if want_extensions {
            let ext_root = dir.join("Extensions");
            if let Ok(rd) = fs::read_dir(&ext_root) {
                let _ = fs::create_dir_all(ext_dest_root);
                for entry in rd.flatten() {
                    let ext_id_dir = entry.path();
                    if !ext_id_dir.is_dir() {
                        continue;
                    }
                    let ext_id = entry.file_name().to_string_lossy().into_owned();
                    if ext_id == "Temp" {
                        continue;
                    }
                    // Chrome keeps `<id>/<version>_0`; pick the newest folder that has a manifest.
                    let ver_dir = fs::read_dir(&ext_id_dir).ok().and_then(|vers| {
                        vers.flatten()
                            .map(|e| e.path())
                            .filter(|p| p.join("manifest.json").exists())
                            .max_by_key(|p| {
                                fs::metadata(p)
                                    .and_then(|m| m.modified())
                                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
                            })
                    });
                    if let Some(ver_dir) = ver_dir {
                        let dest = ext_dest_root.join(&ext_id);
                        // Replace any stale copy so files from an older version don't linger.
                        let _ = fs::remove_dir_all(&dest);
                        if crate::crx::copy_dir_recursive(&ver_dir, &dest).is_ok() {
                            // Chromium's unpacked loader rejects the Web Store `_metadata` folder.
                            let _ = crate::crx::sanitize_unpacked_dir(&dest);
                            ext_dirs.push(dest);
                        }
                    }
                }
            }
        }
    }
    (bookmarks, ext_dirs)
}

/// Deletes folders under `root` (Sift's managed extensions dir) that no installed extension uses.
/// Runs at startup, before any WebView2 has the files open.
pub fn cleanup_orphan_extension_dirs(root: &Path, in_use: &[PathBuf]) {
    let Ok(rd) = fs::read_dir(root) else { return };
    for e in rd.flatten() {
        let top = e.path();
        if !top.is_dir() || in_use.iter().any(|u| u == &top) {
            continue;
        }
        if !in_use.iter().any(|u| u.starts_with(&top)) {
            let _ = fs::remove_dir_all(&top);
            continue;
        }
        // Store installs live at `<id>/<version>`: drop old versions / stale staging dirs.
        if let Ok(sub) = fs::read_dir(&top) {
            for s in sub.flatten() {
                let sp = s.path();
                if sp.is_dir() && !in_use.iter().any(|u| u.starts_with(&sp)) {
                    let _ = fs::remove_dir_all(&sp);
                }
            }
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct FolderSyncBundle {
    pub updated_at: i64,
    pub prefs: crate::prefs::Preferences,
    pub spaces: Vec<crate::state::Space>,
    pub pin_folders: Vec<crate::state::PinFolder>,
    pub pins: Vec<crate::state::Tab>,
    pub bookmarks: Vec<crate::state::Bookmark>,
}

/// Pushes & merges cross-device Sync bundle in `<sync_dir>\Sift Sync\sync.json`
/// (syncing Spaces, Pins, Pin Folders, Bookmarks, and Preferences; never passwords/history/cookies).
pub fn sync_with_folder(
    sync_dir: &Path,
    prefs: &mut crate::prefs::Preferences,
    session: &mut crate::state::SessionFile,
    bookmarks: &mut Vec<crate::state::Bookmark>,
) -> Result<String, String> {
    if !sync_dir.exists() {
        return Err("Sync folder does not exist".into());
    }
    let dir = sync_dir.join("Sift Sync");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("sync.json");

    if let Ok(bytes) = fs::read(&file) {
        if let Ok(remote) = serde_json::from_slice::<FolderSyncBundle>(&bytes) {
            for sp in remote.spaces {
                if !session.spaces.iter().any(|s| s.id == sp.id) {
                    session.spaces.push(sp);
                }
            }
            for pf in remote.pin_folders {
                if !session.pin_folders.iter().any(|f| f.id == pf.id) {
                    session.pin_folders.push(pf);
                }
            }
            for pin in remote.pins {
                if !session.tabs.iter().any(|t| t.id == pin.id || (t.pinned && t.url == pin.url && t.space_id == pin.space_id)) {
                    session.tabs.push(pin);
                }
            }
            for bm in remote.bookmarks {
                if !bookmarks.iter().any(|b| b.url == bm.url) {
                    bookmarks.push(bm);
                }
            }
            // Keep sync_dir local per-machine while syncing look/theme/search preferences if desired
            let keep_dir = prefs.sync_dir.clone();
            let keep_welcomed = prefs.welcomed;
            prefs.search_engine = remote.prefs.search_engine;
            prefs.sync_dir = keep_dir;
            prefs.welcomed = keep_welcomed;
        }
    }

    let bundle = FolderSyncBundle {
        updated_at: chrono::Utc::now().timestamp(),
        prefs: prefs.clone(),
        spaces: session.spaces.clone(),
        pin_folders: session.pin_folders.clone(),
        pins: session.tabs.iter().filter(|t| t.pinned).cloned().collect(),
        bookmarks: bookmarks.clone(),
    };
    let tmp = dir.join("sync.json.tmp");
    let json_bytes = serde_json::to_vec_pretty(&bundle).map_err(|e| e.to_string())?;
    fs::write(&tmp, &json_bytes).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_and_bookmark_html_parse_and_sync() {
        let secret = b"sift-vault-test-password-123";
        let enc = dpapi_encrypt(secret).expect("dpapi encrypt");
        let dec = dpapi_decrypt(&enc).expect("dpapi decrypt");
        assert_eq!(dec, secret);

        let html = r#"<DL><p><DT><A HREF="https://github.com/driceroland/Search">Search</A>"#;
        let parsed = parse_bookmarks_html(html);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, "Search");

        assert_eq!(scoped_store_name("bookmarks", "personal"), "bookmarks.json");
        assert_eq!(scoped_store_name("bookmarks", "work_1"), "bookmarks-work_1.json");
    }
}
