//! `expand/modules/preferences/KRPreferences.{h,cpp}`: the XML file
//! `filesDir/<name>` shared with the ArkTS side (`<preferences
//! version="1.0"><string key="k">v</string></preferences>`, tinyxml2 layout,
//! write-locked with fcntl while reading or writing).

use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::Preferences;

pub struct DataPreferences {
    preferences_full_path: PathBuf,
    key_value_map: Mutex<BTreeMap<String, String>>,
    self_weak: OnceLock<Weak<DataPreferences>>,
}

impl DataPreferences {
    /// Loads the file (a missing or malformed file yields an empty map).
    pub fn new(files_dir: &str, files_name: &str) -> DataPreferences {
        let path = Path::new(files_dir).join(files_name);
        let key_value_map = load_file_to_map(&path).unwrap_or_default();
        DataPreferences {
            preferences_full_path: path,
            key_value_map: Mutex::new(key_value_map),
            self_weak: OnceLock::new(),
        }
    }

    /// Process-wide instance for `(files_dir, files_name)`; the first
    /// caller's arguments win, like the C++ function-local static.
    pub fn shared(files_dir: &str, files_name: &str) -> Arc<DataPreferences> {
        static INSTANCE: std::sync::OnceLock<Arc<DataPreferences>> = std::sync::OnceLock::new();
        INSTANCE
            .get_or_init(|| {
                let prefs = Arc::new(DataPreferences::new(files_dir, files_name));
                let _ = prefs.self_weak.set(Arc::downgrade(&prefs));
                prefs
            })
            .clone()
    }

    pub fn path(&self) -> &Path {
        &self.preferences_full_path
    }

    /// `FlushSync`: rewrites the whole file under an exclusive lock.
    pub fn flush_sync(&self) {
        let copy: BTreeMap<String, String> = self
            .key_value_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let text = dump(&copy);
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o644)
            .open(&self.preferences_full_path);
        let Ok(mut file) = file else {
            return;
        };
        let _guard = WriteLock::acquire(file.as_raw_fd());
        let _ = file.write_all(text.as_bytes());
        let _ = file.flush();
    }
}

impl Preferences for DataPreferences {
    fn get_sync(&self, key: &str, default_value: &str) -> String {
        self.key_value_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
            .cloned()
            .unwrap_or_else(|| default_value.to_owned())
    }

    fn set_sync(&self, key: &str, value: &str) {
        self.key_value_map
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key.to_owned(), value.to_owned());
    }

    fn flush(&self) {
        // `DataPreferences::Flush`: rewritten on a detached thread.
        if let Some(prefs) = self.self_weak.get().and_then(Weak::upgrade) {
            std::thread::spawn(move || prefs.flush_sync());
        }
    }
}

/// RAII `fcntl(F_SETLKW, F_WRLCK)` on the whole file.
struct WriteLock {
    fd: i32,
}

impl WriteLock {
    fn acquire(fd: i32) -> WriteLock {
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_WRLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        // SAFETY: `fd` is open; `flock` describes the whole file.
        unsafe {
            libc::fcntl(fd, libc::F_SETLKW, &lock);
        }
        WriteLock { fd }
    }
}

impl Drop for WriteLock {
    fn drop(&mut self) {
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_UNLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        // SAFETY: `fd` is still open (the file is dropped after the guard).
        unsafe {
            libc::fcntl(self.fd, libc::F_SETLKW, &lock);
        }
    }
}

fn load_file_to_map(path: &Path) -> Option<BTreeMap<String, String>> {
    let mut file = OpenOptions::new().read(true).open(path).ok()?;
    let _guard = WriteLock::acquire(file.as_raw_fd());
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    Some(parse_preferences(&text))
}

/// Escapes text like tinyxml2's `PrintString`: `& < >` always, `"` and
/// `'` in attribute values.
fn escape(value: &str, attribute: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attribute => out.push_str("&quot;"),
            '\'' if attribute => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        rest = &rest[pos..];
        let Some(end) = rest.find(';') else {
            break;
        };
        let entity = &rest[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16)
                    .ok()
                    .and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        match decoded {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Reads `<string key="k">v</string>` entries below `<preferences>`.
pub fn parse_preferences(xml: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(root) = xml.find("<preferences") else {
        return map;
    };
    let mut rest = &xml[root..];
    while let Some(start) = rest.find("<string") {
        let tag_end = match rest[start..].find('>') {
            Some(end) => start + end,
            None => break,
        };
        let tag = &rest[start..tag_end];
        let Some(key_pos) = tag.find("key=\"") else {
            rest = &rest[tag_end..];
            continue;
        };
        let key_start = key_pos + 5;
        let key = match tag[key_start..].find('"') {
            Some(end) => unescape(&tag[key_start..key_start + end]),
            None => {
                rest = &rest[tag_end..];
                continue;
            }
        };
        if tag.ends_with('/') {
            map.insert(key, String::new());
            rest = &rest[tag_end..];
            continue;
        }
        let body = &rest[tag_end + 1..];
        let Some(end) = body.find("</string>") else {
            break;
        };
        let value = unescape(&body[..end]);
        map.insert(key, value);
        rest = &body[end + "</string>".len()..];
    }
    map
}

/// Serialises the map exactly like `DataPreferences::FlushSync` did
/// (tinyxml2 pretty printing, UTF-8 declaration).
pub fn dump(map: &BTreeMap<String, String>) -> String {
    let mut out =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<preferences version=\"1.0\">\n");
    for (key, value) in map {
        out.push_str("    <string key=\"");
        out.push_str(&escape(key, true));
        out.push_str("\">");
        out.push_str(&escape(value, false));
        out.push_str("</string>\n");
    }
    out.push_str("</preferences>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_matches_the_tinyxml2_layout_and_round_trips() {
        let mut map = BTreeMap::new();
        map.insert("a".to_owned(), "1".to_owned());
        map.insert("k&<>\"'".to_owned(), "v<&>".to_owned());
        let text = dump(&map);
        assert!(text.starts_with(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<preferences version=\"1.0\">\n"
        ));
        assert!(text.contains("    <string key=\"a\">1</string>\n"));
        assert!(text.contains("<string key=\"k&amp;&lt;&gt;&quot;&apos;\">v&lt;&amp;&gt;</string>"));
        assert!(text.ends_with("</preferences>\n"));
        assert_eq!(parse_preferences(&text), map);
    }

    #[test]
    fn parse_reads_the_legacy_shape_and_ignores_garbage() {
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<preferences version=\"1.0\">\n    <string key=\"empty\"></string>\n    <string key=\"x\">&#65;&#x42;</string>\n</preferences>\n";
        let map = parse_preferences(xml);
        assert_eq!(map.get("empty").map(String::as_str), Some(""));
        assert_eq!(map.get("x").map(String::as_str), Some("AB"));
        assert!(parse_preferences("<other/>").is_empty());
        assert!(
            !parse_preferences("<preferences><string key=\"a\">unterminated").contains_key("a")
        );
    }

    #[test]
    fn file_round_trip_through_the_temp_dir() {
        let dir = std::env::temp_dir().join(format!("kr_prefs_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let prefs = DataPreferences::new(dir.to_str().unwrap(), "KRSharedPreferencesModule");
        assert_eq!(prefs.get_sync("k", "d"), "d");
        prefs.set_sync("k", "v1 & v2");
        prefs.flush_sync();
        let again = DataPreferences::new(dir.to_str().unwrap(), "KRSharedPreferencesModule");
        assert_eq!(again.get_sync("k", ""), "v1 & v2");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
