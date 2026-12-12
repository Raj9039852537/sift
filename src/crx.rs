//! Platform-independent helpers for Chrome Web Store packages (CRX3) and unpacked extension folders.
//!
//! Everything here is pure Rust (no Win32 / WebView2), so it is unit-testable on any host.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine as _;

/// A parsed CRX3 package: the embedded ZIP payload plus the developer public key (DER, SubjectPublicKeyInfo).
#[derive(Debug)]
pub struct Crx3<'a> {
    pub zip: &'a [u8],
    pub public_key: Option<Vec<u8>>,
}

/// Parses a CRX3 file: `"Cr24"` magic, u32 version (3), u32 header length, protobuf `CrxFileHeader`, ZIP.
///
/// The developer key is the proof key whose derived extension ID equals `signed_header_data.crx_id`
/// (or `expected_id` when the signed data is absent). The Web Store also adds its own publisher key,
/// which must NOT be used for the manifest `key`.
pub fn parse_crx3<'a>(bytes: &'a [u8], expected_id: Option<&str>) -> Result<Crx3<'a>, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"Cr24" {
        // Not a CRX: if it is a plain ZIP (some mirrors serve that), accept it as-is.
        if bytes.starts_with(b"PK\x03\x04") {
            return Ok(Crx3 { zip: bytes, public_key: None });
        }
        return Err("Downloaded file is not a CRX package".into());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 3 {
        return Err(format!("Unsupported CRX version {version} (only CRX3 is supported)"));
    }
    let hdr_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let zip_start = 12usize
        .checked_add(hdr_len)
        .ok_or_else(|| "Corrupt CRX3 header".to_string())?;
    if zip_start >= bytes.len() {
        return Err("CRX3 header exceeds file size".into());
    }
    let header = &bytes[12..zip_start];
    let zip = &bytes[zip_start..];
    if !zip.starts_with(b"PK") {
        return Err("CRX3 payload is not a ZIP archive".into());
    }

    let (keys, crx_id) = parse_crx_file_header(header).unwrap_or_default();
    let wanted_id: Option<String> = crx_id
        .as_deref()
        .filter(|b| b.len() == 16)
        .map(id_from_hash_prefix)
        .or_else(|| expected_id.map(str::to_string));

    let public_key = match wanted_id {
        Some(id) => keys.into_iter().find(|k| extension_id_from_public_key(k) == id),
        None => None,
    };
    Ok(Crx3 { zip, public_key })
}

/// Back-compat helper: returns just the ZIP payload of a CRX3.
#[allow(dead_code)]
pub fn parse_crx3_zip(bytes: &[u8]) -> Result<&[u8], String> {
    parse_crx3(bytes, None).map(|c| c.zip)
}

/// Returns (all proof public keys, signed crx_id bytes).
fn parse_crx_file_header(buf: &[u8]) -> Option<(Vec<Vec<u8>>, Option<Vec<u8>>)> {
    let mut keys = Vec::new();
    let mut crx_id = None;
    let mut pos = 0usize;
    while pos < buf.len() {
        let key = read_varint(buf, &mut pos)?;
        let field = key >> 3;
        let wire = key & 7;
        match wire {
            0 => {
                read_varint(buf, &mut pos)?;
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            2 => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = pos.checked_add(len)?;
                let data = buf.get(pos..end)?;
                pos = end;
                match field {
                    // sha256_with_rsa / sha256_with_ecdsa: AsymmetricKeyProof { 1: public_key, 2: signature }
                    2 | 3 => {
                        if let Some(k) = first_bytes_field(data, 1) {
                            keys.push(k.to_vec());
                        }
                    }
                    // signed_header_data: SignedData { 1: crx_id }
                    10000 => {
                        if let Some(id) = first_bytes_field(data, 1) {
                            crx_id = Some(id.to_vec());
                        }
                    }
                    _ => {}
                }
            }
            _ => return None,
        }
        if pos > buf.len() {
            return None;
        }
    }
    Some((keys, crx_id))
}

fn first_bytes_field(buf: &[u8], wanted: u64) -> Option<&[u8]> {
    let mut pos = 0usize;
    while pos < buf.len() {
        let key = read_varint(buf, &mut pos)?;
        let field = key >> 3;
        match key & 7 {
            0 => {
                read_varint(buf, &mut pos)?;
            }
            1 => pos = pos.checked_add(8)?,
            5 => pos = pos.checked_add(4)?,
            2 => {
                let len = read_varint(buf, &mut pos)? as usize;
                let end = pos.checked_add(len)?;
                let data = buf.get(pos..end)?;
                if field == wanted {
                    return Some(data);
                }
                pos = end;
            }
            _ => return None,
        }
    }
    None
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *buf.get(*pos)?;
        *pos += 1;
        out |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
}

/// Chromium extension ID: first 16 bytes of SHA-256(public key DER), each nibble mapped 0..15 to 'a'..'p'.
pub fn extension_id_from_public_key(der: &[u8]) -> String {
    id_from_hash_prefix(&sha256(der)[..16])
}

fn id_from_hash_prefix(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push((b'a' + (b >> 4)) as char);
        s.push((b'a' + (b & 0x0f)) as char);
    }
    s
}

/// True for a 32-char a-p Chrome extension ID.
pub fn is_crx_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

/// Strips a UTF-8 BOM (Chromium accepts manifests with one; serde_json does not).
pub fn strip_bom(s: &str) -> &str {
    s.strip_prefix('\u{feff}').unwrap_or(s)
}

/// Makes an unpacked folder loadable by Chromium's unpacked installer (which WebView2's
/// `AddBrowserExtension` uses): top-level names beginning with `_` are reserved, so the Web Store's
/// `_metadata` (content-verification hashes) folder makes the load fail. It is useless for an
/// unpacked load, so remove it.
pub fn sanitize_unpacked_dir(dir: &Path) -> io::Result<()> {
    let meta = dir.join("_metadata");
    if meta.exists() {
        fs::remove_dir_all(&meta)?;
    }
    Ok(())
}

/// Top-level entries Chromium will refuse to load (reserved `_` prefix), after sanitizing.
pub fn illegal_reserved_names(dir: &Path) -> Vec<String> {
    const ALLOWED: [&str; 3] = ["_locales", "_platform_specific", "__MACOSX"];
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('_') && !ALLOWED.contains(&name.as_str()) {
                out.push(name);
            }
        }
    }
    out
}

/// Inserts `"key": "<base64 DER>"` into `manifest.json` if it has no key yet, so the unpacked
/// extension keeps its real Web Store ID instead of a path-derived one. Textual insertion keeps the
/// author's formatting/comments intact. Returns true if the manifest was changed.
pub fn inject_manifest_key(dir: &Path, public_key_der: &[u8]) -> io::Result<bool> {
    let path = dir.join("manifest.json");
    let raw = fs::read_to_string(&path)?;
    let body = strip_bom(&raw);
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(body) {
        if val.get("key").is_some() {
            return Ok(false);
        }
    } else {
        // Can't verify absence of "key" safely; leave the manifest alone.
        return Ok(false);
    }
    let Some(brace) = raw.find('{') else {
        return Ok(false);
    };
    let b64 = base64::engine::general_purpose::STANDARD.encode(public_key_der);
    let mut out = String::with_capacity(raw.len() + b64.len() + 16);
    out.push_str(&raw[..=brace]);
    out.push_str(&format!("\n  \"key\": \"{b64}\","));
    out.push_str(&raw[brace + 1..]);
    // Guard against an empty object `{}` -> `{"key": "...",}` (invalid JSON).
    if serde_json::from_str::<serde_json::Value>(strip_bom(&out)).is_err() {
        return Ok(false);
    }
    fs::write(&path, out)?;
    Ok(true)
}

/// Extracts a ZIP payload into `target`, refusing entries that escape the folder.
pub fn extract_zip(zip_bytes: &[u8], target: &Path) -> Result<usize, String> {
    let mut archive = zip::ZipArchive::new(io::Cursor::new(zip_bytes))
        .map_err(|e| format!("Could not open extension ZIP payload: {e}"))?;
    fs::create_dir_all(target).map_err(|e| format!("Could not create extension directory: {e}"))?;
    let mut files = 0usize;
    for idx in 0..archive.len() {
        let mut entry = archive
            .by_index(idx)
            .map_err(|e| format!("Corrupt ZIP entry #{idx}: {e}"))?;
        let Some(rel_path) = entry.enclosed_name() else {
            continue;
        };
        let out_path: PathBuf = target.join(rel_path);
        if entry.is_dir() {
            fs::create_dir_all(&out_path)
                .map_err(|e| format!("Could not create {}: {e}", out_path.display()))?;
        } else {
            if let Some(p) = out_path.parent() {
                fs::create_dir_all(p).map_err(|e| format!("Could not create {}: {e}", p.display()))?;
            }
            let mut out_file = fs::File::create(&out_path)
                .map_err(|e| format!("Could not write {}: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out_file)
                .map_err(|e| format!("Could not extract {}: {e}", out_path.display()))?;
            files += 1;
        }
    }
    Ok(files)
}

/// Recursively copies a folder.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let out = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &out)?;
        } else {
            fs::copy(entry.path(), out)?;
        }
    }
    Ok(())
}

/// Minimal SHA-256 (FIPS 180-4), used only for extension-ID derivation.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

/// Parses browser-internal "extensions" page URLs typed in the address bar:
/// `chrome://extensions`, `brave://extensions/?id=<id>`, `edge://extensions`, `about:extensions`,
/// `sift://extensions`, ... Returns `Some(None)` for the bare page and `Some(Some(id))` when an
/// `id=` query names an extension. `None` means "not an extensions page URL".
pub fn parse_extensions_page_url(input: &str) -> Option<Option<String>> {
    let t = input.trim();
    let (scheme, rest) = match t.split_once("://") {
        Some(parts) => parts,
        None => t.split_once(':')?,
    };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(
        scheme.as_str(),
        "chrome" | "brave" | "edge" | "vivaldi" | "opera" | "about" | "sift"
    ) {
        return None;
    }
    let (path, query) = match rest.find(['?', '#']) {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    if !path.trim_matches('/').eq_ignore_ascii_case("extensions") {
        return None;
    }
    let id = query
        .trim_start_matches('?')
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| k.eq_ignore_ascii_case("id"))
        .map(|(_, v)| v.trim().to_ascii_lowercase())
        .filter(|v| is_crx_id(v));
    Some(id)
}

/// Extension ID of a `chrome-extension://<id>/...` URL.
pub fn parse_extension_url_id(url: &str) -> Option<String> {
    let rest = url.trim().strip_prefix("chrome-extension://").or_else(|| {
        let t = url.trim();
        // Scheme names are case-insensitive.
        if t.len() >= 19 && t[..19].eq_ignore_ascii_case("chrome-extension://") {
            Some(&t[19..])
        } else {
            None
        }
    })?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let id = rest[..end].to_ascii_lowercase();
    is_crx_id(&id).then_some(id)
}

/// Replaces the ID in a `chrome-extension://<id>/...` URL, keeping path, query and fragment.
pub fn replace_extension_url_id(url: &str, new_id: &str) -> String {
    let t = url.trim();
    let prefix = "chrome-extension://";
    let rest = &t[prefix.len().min(t.len())..];
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    format!("{prefix}{new_id}{}", &rest[end..])
}

/// Builds `chrome-extension://<id>/<rel>`; `rel` may carry a query or fragment
/// (e.g. uBlock Origin's `dashboard.html#settings.html`).
pub fn extension_page_url(native_id: &str, rel: &str) -> String {
    let rel = rel.trim().trim_start_matches("./").trim_start_matches('/');
    format!("chrome-extension://{native_id}/{rel}")
}

/// What the toolbar needs to know about an extension, read from its manifest.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ExtActionInfo {
    /// `action` / `browser_action` / `page_action` `default_popup`.
    pub popup: Option<String>,
    /// `options_ui.page` or `options_page`.
    pub options: Option<String>,
    /// Relative path of the best toolbar icon.
    pub icon: Option<String>,
    pub title: Option<String>,
}

fn clean_rel_path(p: &str) -> Option<String> {
    let p = p.trim();
    if p.is_empty() || p.contains("://") || p.starts_with("data:") {
        return None;
    }
    let p = p.trim_start_matches("./").trim_start_matches('/');
    if p.split(['/', '\\']).any(|seg| seg == "..") {
        return None;
    }
    Some(p.to_string())
}

fn pick_icon(v: &serde_json::Value) -> Option<String> {
    match v {
        serde_json::Value::String(s) => clean_rel_path(s),
        serde_json::Value::Object(map) => {
            let mut sized: Vec<(u32, String)> = map
                .iter()
                .filter_map(|(k, v)| Some((k.parse::<u32>().ok()?, clean_rel_path(v.as_str()?)?)))
                .collect();
            sized.sort_by_key(|(n, _)| *n);
            // Smallest icon that is at least 32px (crisp at 16-20px), else the biggest available.
            sized
                .iter()
                .find(|(n, _)| *n >= 32)
                .or_else(|| sized.last())
                .map(|(_, p)| p.clone())
        }
        _ => None,
    }
}

/// Reads popup / options / icon info from `<dir>/manifest.json`. Never fails: missing or
/// malformed manifests just give an empty result.
pub fn read_action_info(dir: &Path) -> ExtActionInfo {
    let Ok(raw) = fs::read_to_string(dir.join("manifest.json")) else {
        return ExtActionInfo::default();
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(strip_bom(&raw)) else {
        return ExtActionInfo::default();
    };
    let action = ["action", "browser_action", "page_action"]
        .iter()
        .find_map(|k| val.get(*k).filter(|v| v.is_object()));
    let popup = action
        .and_then(|a| a.get("default_popup"))
        .and_then(|v| v.as_str())
        .and_then(clean_rel_path);
    let title = action
        .and_then(|a| a.get("default_title"))
        .and_then(|v| v.as_str())
        .filter(|t| !t.is_empty() && !t.starts_with("__MSG_"))
        .map(str::to_string);
    let options = val
        .get("options_ui")
        .and_then(|o| o.get("page"))
        .and_then(|v| v.as_str())
        .or_else(|| val.get("options_page").and_then(|v| v.as_str()))
        .and_then(clean_rel_path);
    let icon = action
        .and_then(|a| a.get("default_icon"))
        .and_then(pick_icon)
        .or_else(|| val.get("icons").and_then(pick_icon));
    ExtActionInfo {
        popup,
        options,
        icon,
        title,
    }
}

/// Reads an extension icon (inside `dir`) as a `data:` URL, so the Sift UI can show it without
/// needing access to the extension's own origin. Skips files over 256 KB.
pub fn icon_data_url(dir: &Path, rel: &str) -> Option<String> {
    let rel = clean_rel_path(rel.split(['?', '#']).next().unwrap_or(rel))?;
    let path = dir.join(&rel);
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 256 * 1024 {
        return None;
    }
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        _ => return None,
    };
    let bytes = fs::read(&path).ok()?;
    Some(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut v: u64, out: &mut Vec<u8>) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
    }

    fn ld(field: u64, data: &[u8], out: &mut Vec<u8>) {
        varint((field << 3) | 2, out);
        varint(data.len() as u64, out);
        out.extend_from_slice(data);
    }

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sift-crx-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn sha256_vectors() {
        let hex = |b: [u8; 32]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let long = vec![b'a'; 1000];
        assert_eq!(
            hex(sha256(&long)),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

    #[test]
    fn picks_developer_key_not_publisher_key() {
        let dev_key = b"developer-public-key-der".to_vec();
        let store_key = b"webstore-publisher-key-der".to_vec();
        let dev_id = extension_id_from_public_key(&dev_key);
        assert!(is_crx_id(&dev_id));

        // crx_id bytes = first 16 bytes of sha256(dev_key)
        let crx_id_bytes = sha256(&dev_key)[..16].to_vec();
        let mut signed = Vec::new();
        ld(1, &crx_id_bytes, &mut signed);

        let mut proof_store = Vec::new();
        ld(1, &store_key, &mut proof_store);
        ld(2, b"sig1", &mut proof_store);
        let mut proof_dev = Vec::new();
        ld(1, &dev_key, &mut proof_dev);
        ld(2, b"sig2", &mut proof_dev);

        let mut header = Vec::new();
        ld(2, &proof_store, &mut header); // publisher first, like the real store
        ld(2, &proof_dev, &mut header);
        ld(10000, &signed, &mut header);

        let mut crx = Vec::from(*b"Cr24");
        crx.extend_from_slice(&3u32.to_le_bytes());
        crx.extend_from_slice(&(header.len() as u32).to_le_bytes());
        crx.extend_from_slice(&header);
        crx.extend_from_slice(b"PK\x03\x04rest");

        let parsed = parse_crx3(&crx, None).expect("valid");
        assert!(parsed.zip.starts_with(b"PK\x03\x04"));
        assert_eq!(parsed.public_key.as_deref(), Some(dev_key.as_slice()));
        assert_eq!(parse_crx3_zip(&crx).unwrap().len(), 8);
    }

    #[test]
    fn rejects_garbage_and_empty() {
        assert!(parse_crx3(b"", None).is_err());
        assert!(parse_crx3(b"<html>not found</html>", None).is_err());
    }

    #[test]
    fn manifest_key_injection_and_sanitize() {
        let d = tmpdir("manifest");
        fs::write(
            d.join("manifest.json"),
            "\u{feff}{\n  \"name\": \"X\",\n  \"version\": \"1.0\",\n  \"manifest_version\": 3\n}\n",
        )
        .unwrap();
        fs::create_dir_all(d.join("_metadata")).unwrap();
        fs::write(d.join("_metadata").join("verified_contents.json"), "[]").unwrap();
        fs::create_dir_all(d.join("_locales").join("en")).unwrap();

        sanitize_unpacked_dir(&d).unwrap();
        assert!(!d.join("_metadata").exists());
        assert!(illegal_reserved_names(&d).is_empty());

        assert!(inject_manifest_key(&d, b"KEYDER").unwrap());
        let raw = fs::read_to_string(d.join("manifest.json")).unwrap();
        let v: serde_json::Value = serde_json::from_str(strip_bom(&raw)).unwrap();
        assert_eq!(v["key"], "S0VZREVS");
        assert_eq!(v["name"], "X");
        // Idempotent
        assert!(!inject_manifest_key(&d, b"OTHER").unwrap());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn extensions_page_urls() {
        let id = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        assert_eq!(parse_extensions_page_url("chrome://extensions"), Some(None));
        assert_eq!(parse_extensions_page_url("  brave://extensions/  "), Some(None));
        assert_eq!(parse_extensions_page_url("about:extensions"), Some(None));
        assert_eq!(parse_extensions_page_url("sift://EXTENSIONS"), Some(None));
        assert_eq!(
            parse_extensions_page_url(&format!("brave://extensions/?id={id}")),
            Some(Some(id.to_string()))
        );
        assert_eq!(
            parse_extensions_page_url(&format!("edge://extensions?foo=1&id={}", id.to_uppercase())),
            Some(Some(id.to_string()))
        );
        // Bad id: still the extensions page, just no focus target.
        assert_eq!(parse_extensions_page_url("chrome://extensions/?id=nope"), Some(None));
        assert_eq!(parse_extensions_page_url("chrome://settings"), None);
        assert_eq!(parse_extensions_page_url("https://example.com/extensions"), None);
        assert_eq!(parse_extensions_page_url("chrome://extensions-internals"), None);
        assert_eq!(parse_extensions_page_url("sift://settings"), None);
        assert_eq!(parse_extensions_page_url("extensions"), None);
    }

    #[test]
    fn extension_urls() {
        let id = "jcokkipkhhgiakinbnnplhkdbjbgcgpe";
        let url = format!("chrome-extension://{id}/dashboard.html#settings.html");
        assert_eq!(parse_extension_url_id(&url), Some(id.to_string()));
        assert_eq!(
            parse_extension_url_id(&format!("CHROME-EXTENSION://{id}")),
            Some(id.to_string())
        );
        assert_eq!(parse_extension_url_id("chrome-extension://short/x.html"), None);
        assert_eq!(parse_extension_url_id("https://example.com/"), None);
        let other = "cjpalhdlnbpafiamejdnhcphjbkeiagm";
        assert_eq!(
            replace_extension_url_id(&url, other),
            format!("chrome-extension://{other}/dashboard.html#settings.html")
        );
        assert_eq!(
            replace_extension_url_id(&format!("chrome-extension://{id}?a=1"), other),
            format!("chrome-extension://{other}?a=1")
        );
        assert_eq!(
            extension_page_url(id, "/dashboard.html#settings.html"),
            url
        );
        assert_eq!(extension_page_url(id, "./popup.html"), format!("chrome-extension://{id}/popup.html"));
    }

    #[test]
    fn action_info_and_icons() {
        let d = tmpdir("action");
        fs::create_dir_all(d.join("img")).unwrap();
        fs::write(d.join("img").join("icon_32.png"), b"\x89PNGfake").unwrap();
        fs::write(
            d.join("manifest.json"),
            "\u{feff}{\"manifest_version\":3,\"name\":\"X\",\"version\":\"1\",\
             \"action\":{\"default_popup\":\"popup.html\",\"default_title\":\"Hi\",\
             \"default_icon\":{\"16\":\"img/icon_16.png\",\"32\":\"img/icon_32.png\",\"128\":\"img/icon_128.png\"}},\
             \"options_ui\":{\"page\":\"dashboard.html#settings.html\"}}",
        )
        .unwrap();
        let info = read_action_info(&d);
        assert_eq!(info.popup.as_deref(), Some("popup.html"));
        assert_eq!(info.options.as_deref(), Some("dashboard.html#settings.html"));
        assert_eq!(info.icon.as_deref(), Some("img/icon_32.png"));
        assert_eq!(info.title.as_deref(), Some("Hi"));
        let url = icon_data_url(&d, "img/icon_32.png").unwrap();
        assert!(url.starts_with("data:image/png;base64,"));
        assert!(icon_data_url(&d, "../manifest.json").is_none());
        assert!(icon_data_url(&d, "img/missing.png").is_none());

        // MV2 browser_action + options_page + top-level icons fallback.
        fs::write(
            d.join("manifest.json"),
            "{\"manifest_version\":2,\"name\":\"Y\",\"version\":\"1\",\
             \"browser_action\":{\"default_popup\":\"/p.html\"},\
             \"options_page\":\"opts.html\",\"icons\":{\"48\":\"i48.png\",\"16\":\"i16.png\"}}",
        )
        .unwrap();
        let info = read_action_info(&d);
        assert_eq!(info.popup.as_deref(), Some("p.html"));
        assert_eq!(info.options.as_deref(), Some("opts.html"));
        assert_eq!(info.icon.as_deref(), Some("i48.png"));

        // Remote or traversing paths are dropped; broken manifest gives defaults.
        fs::write(
            d.join("manifest.json"),
            "{\"action\":{\"default_popup\":\"https://evil.example/x.html\"},\"options_page\":\"../x.html\"}",
        )
        .unwrap();
        let info = read_action_info(&d);
        assert_eq!(info.popup, None);
        assert_eq!(info.options, None);
        fs::write(d.join("manifest.json"), "not json").unwrap();
        assert_eq!(read_action_info(&d), ExtActionInfo::default());
        let _ = fs::remove_dir_all(&d);
    }
}
