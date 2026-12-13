//! Remappable keyboard shortcuts.
//!
//! Every command has a canonical `(key, shift, alt)` triple that `App::handle_shortcut`
//! already understands, plus one or more default key combinations. The user's overrides
//! (command id -> combination, empty = unbound) are compiled into lookup tables that the
//! native key hook and the dispatcher share.

use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};

pub struct Cmd {
    pub id: &'static str,
    pub label: &'static str,
    /// Canonical arguments for `handle_shortcut`.
    pub key: &'static str,
    pub shift: bool,
    pub alt: bool,
    pub defaults: &'static [&'static str],
}

const fn c(
    id: &'static str,
    label: &'static str,
    key: &'static str,
    shift: bool,
    alt: bool,
    defaults: &'static [&'static str],
) -> Cmd {
    Cmd { id, label, key, shift, alt, defaults }
}

pub const COMMANDS: &[Cmd] = &[
    c("focus_address", "Address bar", "l", false, false, &["Ctrl+L"]),
    c("command_bar", "Command bar", "k", false, false, &["Ctrl+K"]),
    c("new_tab", "New tab", "t", false, false, &["Ctrl+T"]),
    c("reopen_tab", "Reopen closed tab", "t", true, false, &["Ctrl+Shift+T"]),
    c("private_tab", "New private tab", "n", true, false, &["Ctrl+Shift+N"]),
    c("close_tab", "Close tab", "w", false, false, &["Ctrl+W"]),
    c("switcher", "Tab switcher", "ctrl_tab", false, false, &["Ctrl+Tab"]),
    c("sidebar", "Toggle sidebar", "s", false, false, &["Ctrl+S"]),
    c("capture", "Capture page image", "s", true, false, &["Ctrl+Shift+S"]),
    c("settings", "Settings", ",", false, false, &["Ctrl+,"]),
    c("history", "History", "y", false, false, &["Ctrl+Y"]),
    c("downloads", "Downloads", "j", false, false, &["Ctrl+J", "Ctrl+Shift+J"]),
    c("bookmarks_page", "Bookmarks", "o", true, false, &["Ctrl+Shift+O"]),
    c("open_peek", "Open peeked link in a tab", "o", false, false, &["Ctrl+O"]),
    c("find", "Find on page", "f", false, false, &["Ctrl+F"]),
    c("bookmark_page", "Bookmark this page", "d", false, false, &["Ctrl+D", "Ctrl+Shift+B"]),
    c("bookmarks_bar", "Show or hide bookmarks bar", "b", false, false, &["Ctrl+B"]),
    c("copy_clean_url", "Copy clean URL", "c", true, false, &["Ctrl+Shift+C"]),
    c("pip", "Picture-in-Picture", "p", true, false, &["Ctrl+Shift+P"]),
    c("reload", "Reload", "r", false, false, &["Ctrl+R", "F5"]),
    c("reader", "Reading mode", "r", true, false, &["Ctrl+Shift+R"]),
    c("hide_elements", "Hide page elements", "h", true, false, &["Ctrl+Shift+H"]),
    c("hidden_list", "View hidden elements", "u", true, false, &["Ctrl+Shift+U"]),
    c("dusk_site", "Dark (Dusk) for this site", "d", true, false, &["Ctrl+Shift+D"]),
    c("dusk_all", "Pause Dusk everywhere", "d", true, true, &["Ctrl+Alt+Shift+D"]),
    c("split", "Split current page", "n", false, true, &["Ctrl+Alt+N"]),
    c("back", "Back", "[", false, false, &["Ctrl+[", "Alt+Left"]),
    c("forward", "Forward", "]", false, false, &["Ctrl+]", "Alt+Right"]),
    c("zoom_in", "Zoom in", "=", false, false, &["Ctrl+="]),
    c("zoom_out", "Zoom out", "-", false, false, &["Ctrl+-"]),
    c("zoom_reset", "Reset zoom", "0", false, false, &["Ctrl+0"]),
    c("fullscreen", "Fullscreen", "fullscreen", false, false, &["F11"]),
];

pub type Key = (u16, bool, bool, bool); // (vk, ctrl, shift, alt)

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Combo {
    pub vk: u16,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Combo {
    fn key(self) -> Key {
        (self.vk, self.ctrl, self.shift, self.alt)
    }
}

const NAMED: &[(&str, u16)] = &[
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Space", 0x20),
    ("Backspace", 0x08),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("End", 0x23),
    ("Home", 0x24),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    (";", 0xBA),
    ("=", 0xBB),
    (",", 0xBC),
    ("-", 0xBD),
    (".", 0xBE),
    ("/", 0xBF),
    ("`", 0xC0),
    ("[", 0xDB),
    ("\\", 0xDC),
    ("]", 0xDD),
    ("'", 0xDE),
];

pub fn key_vk(name: &str) -> Option<u16> {
    let n = name.trim();
    if n.len() == 1 {
        let ch = n.chars().next()?.to_ascii_uppercase();
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(ch as u16);
        }
    }
    if let Some(num) = n.strip_prefix(['F', 'f']).and_then(|r| r.parse::<u16>().ok()) {
        if (1..=24).contains(&num) {
            return Some(0x70 + num - 1);
        }
    }
    NAMED.iter().find(|(s, _)| s.eq_ignore_ascii_case(n)).map(|(_, v)| *v)
}

pub fn vk_name(vk: u16) -> Option<String> {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => Some(char::from(vk as u8).to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        _ => NAMED.iter().find(|(_, v)| *v == vk).map(|(s, _)| (*s).to_string()),
    }
}

pub fn is_modifier_vk(vk: u16) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

pub fn parse_combo(s: &str) -> Option<Combo> {
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    let mut key: Option<u16> = None;
    for tok in s.split('+').map(str::trim) {
        if tok.is_empty() {
            return None;
        }
        match tok.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" => alt = true,
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(key_vk(tok)?);
            }
        }
    }
    Some(Combo { vk: key?, ctrl, shift, alt })
}

pub fn format_combo(c: Combo) -> String {
    let mut out = String::new();
    if c.ctrl {
        out.push_str("Ctrl+");
    }
    if c.alt {
        out.push_str("Alt+");
    }
    if c.shift {
        out.push_str("Shift+");
    }
    out.push_str(&vk_name(c.vk).unwrap_or_else(|| format!("0x{:X}", c.vk)));
    out
}

/// Rejects combinations that would break typing or the system.
pub fn check_binding(c: Combo) -> Result<(), &'static str> {
    let fkey = (0x70..=0x87).contains(&c.vk);
    if !(c.ctrl || c.alt || fkey) {
        return Err("Use Ctrl or Alt (or a function key) so typing keeps working");
    }
    if c.ctrl && !c.alt && !c.shift && matches!(c.vk, 0x41 | 0x43 | 0x56 | 0x58 | 0x5A) {
        return Err("Ctrl+A/C/V/X/Z are reserved for editing");
    }
    if c.ctrl && !c.alt && !c.shift && (0x31..=0x39).contains(&c.vk) {
        return Err("Ctrl+1 to Ctrl+9 are reserved for switching tabs");
    }
    if c.alt && !c.ctrl && !c.shift && (c.vk == 0x73 || c.vk == 0x09) {
        return Err("Alt+F4 and Alt+Tab belong to Windows");
    }
    if c.vk == 0x1B {
        return Err("Esc cannot be reassigned");
    }
    Ok(())
}

pub fn command(id: &str) -> Option<&'static Cmd> {
    COMMANDS.iter().find(|c| c.id == id)
}

fn defaults_of(cmd: &Cmd) -> Vec<Combo> {
    cmd.defaults.iter().filter_map(|s| parse_combo(s)).collect()
}

/// Combinations a command currently answers to, given the user's overrides.
pub fn effective(cmd: &Cmd, overrides: &HashMap<String, String>) -> Vec<Combo> {
    match overrides.get(cmd.id) {
        Some(s) if s.trim().is_empty() => Vec::new(),
        Some(s) => parse_combo(s).into_iter().collect(),
        None => defaults_of(cmd),
    }
}

/// Which command (other than `except`) already uses this combination.
pub fn conflict(c: Combo, except: &str, overrides: &HashMap<String, String>) -> Option<&'static str> {
    for cmd in COMMANDS {
        if cmd.id != except && effective(cmd, overrides).contains(&c) {
            return Some(cmd.label);
        }
    }
    None
}

#[derive(Default)]
struct Tables {
    /// combo -> canonical (key, shift, alt) for `handle_shortcut`
    resolve: HashMap<Key, (&'static str, bool, bool)>,
    /// default combos whose command was moved or unbound: they must do nothing now
    released: HashSet<Key>,
}

static TABLES: OnceLock<RwLock<Tables>> = OnceLock::new();
static CAPTURING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn tables() -> &'static RwLock<Tables> {
    TABLES.get_or_init(|| RwLock::new(Tables::default()))
}

/// Recompiles the lookup tables; call at startup and after any change.
pub fn rebuild(overrides: &HashMap<String, String>) {
    let mut t = Tables::default();
    for cmd in COMMANDS {
        for combo in effective(cmd, overrides) {
            t.resolve.entry(combo.key()).or_insert((cmd.key, cmd.shift, cmd.alt));
            // Ctrl+Shift+<switcher key> walks the switcher backwards.
            if cmd.key == "ctrl_tab" && !combo.shift {
                let rev = Combo { shift: true, ..combo };
                t.resolve.entry(rev.key()).or_insert((cmd.key, true, cmd.alt));
            }
        }
    }
    for cmd in COMMANDS {
        for d in defaults_of(cmd) {
            if !t.resolve.contains_key(&d.key()) {
                t.released.insert(d.key());
                if cmd.key == "ctrl_tab" && !d.shift {
                    t.released.insert(Combo { shift: true, ..d }.key());
                }
            }
        }
    }
    if let Ok(mut w) = tables().write() {
        *w = t;
    }
}

pub enum Lookup {
    Command { key: &'static str, shift: bool, alt: bool },
    Released,
    None,
}

pub fn lookup(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Lookup {
    let Ok(t) = tables().read() else {
        return Lookup::None;
    };
    let k = (vk, ctrl, shift, alt);
    if let Some((key, s, a)) = t.resolve.get(&k) {
        return Lookup::Command { key, shift: *s, alt: *a };
    }
    if t.released.contains(&k) {
        return Lookup::Released;
    }
    Lookup::None
}

/// What the native key hook should do with a key, when the table has an opinion:
/// `(notify Sift, consume so the page never sees it)`.
pub fn classify_override(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Option<(bool, bool)> {
    if capturing() {
        return Some(if is_modifier_vk(vk) { (false, false) } else { (true, true) });
    }
    match lookup(vk, ctrl, shift, alt) {
        Lookup::Command { .. } => Some((true, true)),
        Lookup::Released => Some((false, false)),
        Lookup::None => None,
    }
}

pub fn set_capturing(on: bool) {
    CAPTURING.store(on, std::sync::atomic::Ordering::SeqCst);
}

pub fn capturing() -> bool {
    CAPTURING.load(std::sync::atomic::Ordering::SeqCst)
}

/// Rows for the settings page.
pub fn describe(overrides: &HashMap<String, String>) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = COMMANDS
        .iter()
        .map(|cmd| {
            serde_json::json!({
                "id": cmd.id,
                "label": cmd.label,
                "combos": effective(cmd, overrides).into_iter().map(format_combo).collect::<Vec<_>>(),
                "defaults": cmd.defaults,
                "custom": overrides.contains_key(cmd.id),
            })
        })
        .collect();
    serde_json::Value::Array(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_format() {
        let c = parse_combo("ctrl+shift+t").unwrap();
        assert_eq!(c, Combo { vk: 0x54, ctrl: true, shift: true, alt: false });
        assert_eq!(format_combo(c), "Ctrl+Shift+T");
        assert_eq!(format_combo(parse_combo("Alt+Left").unwrap()), "Alt+Left");
        assert_eq!(parse_combo("F11").unwrap().vk, 0x7A);
        assert!(parse_combo("Ctrl+").is_none());
        assert!(parse_combo("Ctrl+Foo").is_none());
        assert!(parse_combo("Ctrl+A+B").is_none());
    }

    #[test]
    fn every_default_parses_and_is_unique() {
        let mut seen = HashSet::new();
        for cmd in COMMANDS {
            assert!(!cmd.defaults.is_empty(), "{}", cmd.id);
            for d in cmd.defaults {
                let c = parse_combo(d).unwrap_or_else(|| panic!("bad default {d}"));
                assert!(seen.insert(c.key()), "duplicate default {d}");
                assert!(check_binding(c).is_ok(), "default {d} fails its own rules");
            }
        }
    }

    #[test]
    fn remap_releases_old_combo() {
        let mut ov = HashMap::new();
        ov.insert("new_tab".to_string(), "Ctrl+Alt+T".to_string());
        rebuild(&ov);
        assert!(matches!(lookup(0x54, true, false, false), Lookup::Released));
        match lookup(0x54, true, false, true) {
            Lookup::Command { key, shift, alt } => assert_eq!((key, shift, alt), ("t", false, false)),
            _ => panic!("remapped combo not bound"),
        }
        // unrelated default still works
        assert!(matches!(lookup(0x57, true, false, false), Lookup::Command { .. }));
        assert_eq!(conflict(parse_combo("Ctrl+W").unwrap(), "new_tab", &ov), Some("Close tab"));
        // unbinding
        ov.insert("new_tab".to_string(), String::new());
        rebuild(&ov);
        assert!(matches!(lookup(0x54, true, false, true), Lookup::None));
        // switcher reverse
        rebuild(&HashMap::new());
        match lookup(0x09, true, true, false) {
            Lookup::Command { key, shift, .. } => assert_eq!((key, shift), ("ctrl_tab", true)),
            _ => panic!("reverse switcher missing"),
        }
    }

    #[test]
    fn binding_rules() {
        assert!(check_binding(parse_combo("T").unwrap()).is_err());
        assert!(check_binding(parse_combo("Ctrl+C").unwrap()).is_err());
        assert!(check_binding(parse_combo("Ctrl+3").unwrap()).is_err());
        assert!(check_binding(parse_combo("F8").unwrap()).is_ok());
        assert!(check_binding(parse_combo("Ctrl+Shift+C").unwrap()).is_ok());
    }
}
