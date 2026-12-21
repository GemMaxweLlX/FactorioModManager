//! Общие мелочи: версии, зависимости, JSON-файлы, текст из модов.
use serde_json::{Map, Value};
use std::cmp::Ordering;
use std::fs;
use std::path::Path;
use std::sync::LazyLock;

pub type Obj = Map<String, Value>;

/// "1.2.3" → [1, 2, 3]; нечисловая версия → [0] (как vtuple в Python-версии).
pub fn vtuple(v: &str) -> Vec<u64> {
    let parts: Result<Vec<u64>, _> = v.split('.').map(|x| x.trim().parse::<u64>()).collect();
    parts.unwrap_or_else(|_| vec![0])
}

pub fn vcmp(a: &str, b: &str) -> Ordering {
    vtuple(a).cmp(&vtuple(b))
}

/// Текст из файла мода: UTF-8, а у старых/китайских модов бывает GBK или cp1251.
pub fn decode_text(b: &[u8]) -> String {
    let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(b);
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    for enc in [encoding_rs::GBK, encoding_rs::WINDOWS_1251] {
        let (s, _, bad) = enc.decode(b);
        if !bad {
            return s.into_owned();
        }
    }
    String::from_utf8_lossy(b).into_owned()
}

pub fn read_json(path: impl AsRef<Path>) -> Option<Value> {
    let b = fs::read(path).ok()?;
    serde_json::from_str(&decode_text(&b)).ok()
}

pub fn read_obj(path: impl AsRef<Path>) -> Obj {
    match read_json(path) {
        Some(Value::Object(o)) => o,
        _ => Obj::new(),
    }
}

/// Запись через временный файл, чтобы не оставить полузаписанный JSON (отступ 2, как в Python-версии).
pub fn write_json(path: impl AsRef<Path>, data: &Value) -> std::io::Result<()> {
    let path = path.as_ref();
    let tmp = path.with_extension(format!(
        "{}.tmp",
        path.extension().and_then(|e| e.to_str()).unwrap_or("")
    ));
    let text = serde_json::to_string_pretty(data).unwrap_or_default();
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)
}

#[derive(Clone, Debug)]
pub struct Dep {
    pub kind: &'static str, // required | optional | hidden | incompatible | nolink
    pub name: String,
    pub op: Option<String>,
    pub version: Option<String>,
}

static DEP_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"^\s*(\(\?\)|\?|!|~|\+)?\s*(.+?)\s*(?:(<=|>=|<|>|=)\s*([\d.]+))?\s*$").unwrap()
});

pub fn parse_dep(s: &str) -> Option<Dep> {
    let c = DEP_RE.captures(s)?;
    let kind = match c.get(1).map(|m| m.as_str()) {
        Some("!") => "incompatible",
        Some("?") => "optional",
        Some("(?)") => "hidden",
        Some("~") => "nolink",
        _ => "required",
    };
    Some(Dep {
        kind,
        name: c.get(2)?.as_str().trim().to_string(),
        op: c.get(3).map(|m| m.as_str().to_string()),
        version: c.get(4).map(|m| m.as_str().to_string()),
    })
}

pub fn version_ok(ver: &str, op: Option<&str>, req: Option<&str>) -> bool {
    let (Some(op), Some(req)) = (op, req) else { return true };
    let o = vcmp(ver, req);
    match op {
        "<" => o == Ordering::Less,
        "<=" => o != Ordering::Greater,
        ">" => o == Ordering::Greater,
        ">=" => o != Ordering::Less,
        "=" => o == Ordering::Equal,
        _ => true,
    }
}

// ---- удобный доступ к serde_json::Value

pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

pub fn sv(v: &Value, k: &str) -> String {
    s(v, k).to_string()
}

pub fn arr<'a>(v: &'a Value, k: &str) -> &'a [Value] {
    v.get(k).and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[])
}

pub fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|x| x != 0.0).unwrap_or(false),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub fn lower_cmp(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase())
}

/// Путь без ".." и с одинаковым регистром на Windows — для сравнения папок.
pub fn norm_key(p: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for part in p.replace('/', "\\").split('\\') {
        match part {
            "" | "." => {
                if out.is_empty() && p.starts_with(['\\', '/']) {
                    out.push(String::new())
                }
            }
            ".." => {
                out.pop();
            }
            x => out.push(x.to_string()),
        }
    }
    let joined = out.join("\\");
    if cfg!(windows) {
        joined.to_lowercase()
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deps() {
        let d = parse_dep("? even-distribution >= 1.0.2").unwrap();
        assert_eq!((d.kind, d.name.as_str(), d.op.as_deref(), d.version.as_deref()),
                   ("optional", "even-distribution", Some(">="), Some("1.0.2")));
        assert_eq!(parse_dep("(?) foo").unwrap().kind, "hidden");
        assert_eq!(parse_dep("! bar").unwrap().kind, "incompatible");
        assert_eq!(parse_dep("base").unwrap().kind, "required");
        assert!(version_ok("1.10.0", Some(">="), Some("1.9.5")));
        assert!(!version_ok("1.2", Some("="), Some("1.2.1")));
        assert_eq!(vtuple("x.1"), vec![0]);
    }

    #[test]
    fn texts() {
        assert_eq!(decode_text(b"\xEF\xBB\xBFabc"), "abc");
        assert_eq!(decode_text(&[0xcf, 0xf0, 0xe8]), "При"); // cp1251, не UTF-8 и не GBK
    }
}
