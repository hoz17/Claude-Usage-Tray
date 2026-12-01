//! Minimal file logger (`%APPDATA%\ClaudeUsageTray\logs\app.log`).
//!
//! * One line per event, local timestamp, level.
//! * Rotates to `app.log.1` at 1 MiB (one generation kept).
//! * Every line passes through [`redact`] so that tokens, API keys and e-mail
//!   addresses can never end up in the file, even if some upstream message
//!   contained them.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

const MAX_LOG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn tag(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO ",
            Level::Warn => "WARN ",
            Level::Error => "ERROR",
        }
    }
}

struct Sink {
    path: PathBuf,
    file: Option<File>,
    size: u64,
}

static SINK: OnceLock<Mutex<Sink>> = OnceLock::new();
static DEBUG_ENABLED: AtomicBool = AtomicBool::new(false);

/// Opens (or creates) the log file. Safe to call once; later calls are ignored.
pub fn init(path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = OpenOptions::new().create(true).append(true).open(path).ok();
    let size = file
        .as_ref()
        .and_then(|f| f.metadata().ok())
        .map(|m| m.len())
        .unwrap_or(0);
    let _ = SINK.set(Mutex::new(Sink {
        path: path.to_path_buf(),
        file,
        size,
    }));
}

pub fn set_debug(enabled: bool) {
    DEBUG_ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    DEBUG_ENABLED.load(Ordering::Relaxed)
}

/// Writes one line. Used through the `log_*!` macros.
pub fn write(level: Level, args: fmt::Arguments<'_>) {
    if level == Level::Debug && !debug_enabled() {
        return;
    }
    let Some(sink) = SINK.get() else {
        return;
    };
    let ts = crate::localtime::now_local().format("%Y-%m-%d %H:%M:%S%.3f");
    let message = redact(&args.to_string());
    let line = format!("{ts} [{}] {}\r\n", level.tag(), message.replace(['\r', '\n'], " "));
    let mut sink = sink.lock().unwrap_or_else(|p| p.into_inner());
    if sink.size + line.len() as u64 > MAX_LOG_BYTES {
        rotate(&mut sink);
    }
    if let Some(f) = sink.file.as_mut() {
        if f.write_all(line.as_bytes()).is_ok() {
            sink.size += line.len() as u64;
        }
    }
}

fn rotate(sink: &mut Sink) {
    sink.file = None;
    let old = sink.path.with_extension("log.1");
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(&sink.path, &old);
    sink.file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&sink.path)
        .ok();
    sink.size = 0;
}

#[macro_export]
macro_rules! log_debug {
    ($($t:tt)*) => { $crate::logging::write($crate::logging::Level::Debug, format_args!($($t)*)) };
}
#[macro_export]
macro_rules! log_info {
    ($($t:tt)*) => { $crate::logging::write($crate::logging::Level::Info, format_args!($($t)*)) };
}
#[macro_export]
macro_rules! log_warn {
    ($($t:tt)*) => { $crate::logging::write($crate::logging::Level::Warn, format_args!($($t)*)) };
}
#[macro_export]
macro_rules! log_error {
    ($($t:tt)*) => { $crate::logging::write($crate::logging::Level::Error, format_args!($($t)*)) };
}

/// JSON keys whose string values are always masked.
const SECRET_KEYS: &[&str] = &[
    "accesstoken",
    "access_token",
    "refreshtoken",
    "refresh_token",
    "apikey",
    "api_key",
    "token",
    "authorization",
    "password",
    "secret",
    "session_key",
    "sessionkey",
    "email",
];

/// Masks secrets: `sk-ant-…` keys, `Bearer …` tokens, values of secret JSON
/// keys, and e-mail addresses.
pub fn redact(input: &str) -> String {
    let s = mask_prefixed(input, "sk-ant-");
    let s = mask_after_word(&s, "Bearer ");
    let s = mask_json_secret_values(&s);
    mask_emails(&s)
}

fn is_token_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '~' | '+' | '/' | '=')
}

fn mask_prefixed(s: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(prefix) {
        out.push_str(&rest[..i]);
        out.push_str(prefix);
        out.push_str("***");
        let after = &rest[i + prefix.len()..];
        let end = after.find(|c: char| !is_token_char(c)).unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

fn mask_after_word(s: &str, word: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let wl = word.to_ascii_lowercase();
    let mut out = String::with_capacity(s.len());
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&wl) {
        let start = pos + rel;
        let token_start = start + word.len();
        out.push_str(&s[pos..token_start]);
        let after = &s[token_start..];
        let end = after.find(|c: char| !is_token_char(c)).unwrap_or(after.len());
        if end > 0 {
            out.push_str("***");
        }
        pos = token_start + end;
    }
    out.push_str(&s[pos..]);
    out
}

/// Walks JSON-ish text string by string (honouring `\"` escapes). A string
/// followed by `:` is a key; if the key is secret and its value is a string,
/// that value is replaced by `***`.
fn mask_json_secret_values(s: &str) -> String {
    let b = s.as_bytes();
    let skip_ws = |mut k: usize| {
        while k < b.len() && (b[k] == b' ' || b[k] == b'\t') {
            k += 1;
        }
        k
    };
    let mut out = String::with_capacity(s.len());
    let mut copied = 0;
    let mut i = 0;
    let mut mask_next_string = false;
    while i < b.len() {
        if b[i] != b'"' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut j = start;
        while j < b.len() && b[j] != b'"' {
            if b[j] == b'\\' {
                j += 1;
            }
            j += 1;
        }
        // `end` is the closing quote (ASCII, so a char boundary) or the end.
        let end = j.min(b.len());
        if mask_next_string {
            out.push_str(&s[copied..start]);
            out.push_str("***");
            copied = end;
            mask_next_string = false;
            i = end + 1;
            continue;
        }
        let colon = skip_ws(end + 1);
        if colon < b.len() && b[colon] == b':' {
            let key = s[start..end].to_ascii_lowercase();
            if SECRET_KEYS.contains(&key.as_str()) {
                let value = skip_ws(colon + 1);
                if value < b.len() && b[value] == b'"' {
                    mask_next_string = true;
                    i = value;
                    continue;
                }
            }
        }
        i = end + 1;
    }
    out.push_str(&s[copied.min(s.len())..]);
    out
}

fn mask_emails(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let is_local = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+' | '%');
    let is_domain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-');
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '@' {
            // Walk back over the local part already copied to `out`.
            let mut local_len = 0;
            for c in out.chars().rev() {
                if is_local(c) {
                    local_len += 1;
                } else {
                    break;
                }
            }
            let mut j = i + 1;
            while j < chars.len() && is_domain(chars[j]) {
                j += 1;
            }
            let domain: String = chars[i + 1..j].iter().collect();
            let domain_ok = domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.');
            if local_len > 0 && domain_ok {
                for _ in 0..local_len {
                    out.pop();
                }
                out.push_str("<email>");
                i = j;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_api_keys_and_bearer() {
        assert_eq!(redact("key sk-ant-api03-AbC_d-9 end"), "key sk-ant-*** end");
        assert_eq!(redact("Authorization: Bearer eyJhbGci.x-y_z"), "Authorization: Bearer ***");
        assert_eq!(redact("bearer abc123"), "bearer ***");
    }

    #[test]
    fn masks_json_values() {
        let s = r#"{"accessToken": "abc.def", "expiresAt": 5, "refresh_token":"x\"y", "ok":"keep"}"#;
        let r = redact(s);
        assert!(r.contains(r#""accessToken": "***""#), "{r}");
        assert!(r.contains(r#""refresh_token":"***""#), "{r}");
        assert!(r.contains(r#""ok":"keep""#), "{r}");
        assert!(r.contains(r#""expiresAt": 5"#), "{r}");
    }

    #[test]
    fn masks_emails() {
        assert_eq!(redact("user john.doe+x@example.co.uk logged"), "user <email> logged");
        assert_eq!(redact("a@b"), "a@b");
        assert_eq!(redact("@handle and x@y.z"), "@handle and <email>");
    }

    #[test]
    fn plain_text_untouched() {
        let s = "get_usage ok: 5h=72% weekly=58% in 512 ms";
        assert_eq!(redact(s), s);
    }
}
