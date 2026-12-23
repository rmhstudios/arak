//! Parser and serializer for Valve's KeyValues ("VDF") formats.
//!
//! Steam uses two encodings of the same tree structure:
//!
//! * **Text** KeyValues — `libraryfolders.vdf`, `appmanifest_*.acf`, PICS app info.
//! * **Binary** KeyValues — PICS package info, `appinfo.vdf`, `shortcuts.vdf`.
//!
//! Both decode into [`KeyValues`], an ordered multimap with case-insensitive lookup
//! (matching Valve's own semantics).
//!
//! The parsers are written defensively: they never panic on malformed input,
//! they bound recursion depth, and they never allocate based on untrusted lengths.

use std::fmt::Write as _;

/// Maximum nesting depth accepted by both parsers. Real Steam data stays far below this.
pub const MAX_DEPTH: usize = 256;

/// Errors produced while decoding KeyValues.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("unexpected end of input")]
    UnexpectedEof,
    #[error("unexpected token at byte {0}")]
    UnexpectedToken(usize),
    #[error("unterminated string starting at byte {0}")]
    UnterminatedString(usize),
    #[error("nesting deeper than {MAX_DEPTH} levels")]
    TooDeep,
    #[error("unknown binary value type 0x{0:02x}")]
    UnknownType(u8),
    #[error("invalid UTF-8 in key or value")]
    InvalidUtf8,
}

/// A single KeyValues value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Int(i32),
    Float(f32),
    UInt64(u64),
    Int64(i64),
    Pointer(i32),
    Color(u32),
    Object(KeyValues),
}

impl Value {
    /// Returns the value as a string slice if it is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// Returns the value as a nested object.
    pub fn as_object(&self) -> Option<&KeyValues> {
        match self {
            Value::Object(o) => Some(o),
            _ => None,
        }
    }

    /// Interprets the value as an unsigned 64-bit integer, parsing strings when needed.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::String(s) => s.trim().parse().ok(),
            Value::Int(i) | Value::Pointer(i) => u64::try_from(*i).ok(),
            Value::UInt64(u) => Some(*u),
            Value::Int64(i) => u64::try_from(*i).ok(),
            Value::Color(c) => Some(u64::from(*c)),
            Value::Float(_) | Value::Object(_) => None,
        }
    }

    /// Interprets the value as a signed 64-bit integer, parsing strings when needed.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::String(s) => s.trim().parse().ok(),
            Value::Int(i) | Value::Pointer(i) => Some(i64::from(*i)),
            Value::UInt64(u) => i64::try_from(*u).ok(),
            Value::Int64(i) => Some(*i),
            Value::Color(c) => Some(i64::from(*c)),
            Value::Float(_) | Value::Object(_) => None,
        }
    }

    /// Interprets the value as a boolean (`"1"`/non-zero is true).
    pub fn as_bool(&self) -> Option<bool> {
        self.as_i64().map(|v| v != 0)
    }
}

/// An ordered list of key/value pairs with case-insensitive lookup.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct KeyValues {
    entries: Vec<(String, Value)>,
}

impl KeyValues {
    /// Creates an empty object.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends an entry (duplicate keys are allowed, as in Valve's format).
    pub fn push(&mut self, key: impl Into<String>, value: Value) {
        self.entries.push((key.into(), value));
    }

    /// Returns the first value whose key matches `key` case-insensitively.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    /// Returns every value whose key matches `key` case-insensitively.
    pub fn get_all<'a>(&'a self, key: &'a str) -> impl Iterator<Item = &'a Value> + 'a {
        self.entries
            .iter()
            .filter(move |(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    /// Follows a `/`-separated path of object keys, e.g. `"common/name"`.
    pub fn path(&self, path: &str) -> Option<&Value> {
        let mut parts = path.split('/').filter(|p| !p.is_empty());
        let first = parts.next()?;
        let mut cur = self.get(first)?;
        for part in parts {
            cur = cur.as_object()?.get(part)?;
        }
        Some(cur)
    }

    /// Convenience: string at `path`.
    pub fn str(&self, path: &str) -> Option<&str> {
        self.path(path).and_then(Value::as_str)
    }

    /// Convenience: object at `path`.
    pub fn obj(&self, path: &str) -> Option<&KeyValues> {
        self.path(path).and_then(Value::as_object)
    }

    /// Convenience: integer at `path`.
    pub fn u64(&self, path: &str) -> Option<u64> {
        self.path(path).and_then(Value::as_u64)
    }

    /// Iterates entries in document order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether there are no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Serializes this object as text KeyValues (the body only, without an enclosing root key).
    pub fn to_text(&self) -> String {
        let mut out = String::new();
        write_text(&mut out, self, 0);
        out
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn write_text(out: &mut String, kv: &KeyValues, depth: usize) {
    let indent = "\t".repeat(depth);
    for (k, v) in kv.iter() {
        match v {
            Value::Object(o) => {
                let _ = writeln!(out, "{indent}\"{}\"\n{indent}{{", escape(k));
                write_text(out, o, depth + 1);
                let _ = writeln!(out, "{indent}}}");
            }
            other => {
                let s = match other {
                    Value::String(s) => escape(s),
                    Value::Int(i) | Value::Pointer(i) => i.to_string(),
                    Value::Float(f) => f.to_string(),
                    Value::UInt64(u) => u.to_string(),
                    Value::Int64(i) => i.to_string(),
                    Value::Color(c) => c.to_string(),
                    Value::Object(_) => unreachable!("handled above"),
                };
                let _ = writeln!(out, "{indent}\"{}\"\t\t\"{s}\"", escape(k));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Text parser
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum Token {
    Str(String),
    Open,
    Close,
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Lexer<'a> {
    fn skip_ws_and_comments(&mut self) {
        loop {
            while self.pos < self.src.len() && self.src[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
            if self.src[self.pos..].starts_with(b"//") {
                while self.pos < self.src.len() && self.src[self.pos] != b'\n' {
                    self.pos += 1;
                }
                continue;
            }
            // Conditionals such as [$WIN32] are accepted and ignored.
            if self.pos < self.src.len() && self.src[self.pos] == b'[' {
                while self.pos < self.src.len() && self.src[self.pos] != b']' {
                    self.pos += 1;
                }
                self.pos = (self.pos + 1).min(self.src.len());
                continue;
            }
            break;
        }
    }

    fn next(&mut self) -> Result<Option<Token>, Error> {
        self.skip_ws_and_comments();
        let Some(&c) = self.src.get(self.pos) else {
            return Ok(None);
        };
        match c {
            b'{' => {
                self.pos += 1;
                Ok(Some(Token::Open))
            }
            b'}' => {
                self.pos += 1;
                Ok(Some(Token::Close))
            }
            b'"' => {
                let start = self.pos;
                self.pos += 1;
                let mut buf = Vec::new();
                loop {
                    let Some(&b) = self.src.get(self.pos) else {
                        return Err(Error::UnterminatedString(start));
                    };
                    self.pos += 1;
                    match b {
                        b'"' => break,
                        b'\\' => {
                            let Some(&e) = self.src.get(self.pos) else {
                                return Err(Error::UnterminatedString(start));
                            };
                            self.pos += 1;
                            match e {
                                b'n' => buf.push(b'\n'),
                                b't' => buf.push(b'\t'),
                                b'"' => buf.push(b'"'),
                                b'\\' => buf.push(b'\\'),
                                other => {
                                    // Valve leaves unknown escapes (e.g. Windows paths) verbatim.
                                    buf.push(b'\\');
                                    buf.push(other);
                                }
                            }
                        }
                        other => buf.push(other),
                    }
                }
                String::from_utf8(buf)
                    .map(|s| Some(Token::Str(s)))
                    .map_err(|_| Error::InvalidUtf8)
            }
            _ => {
                let start = self.pos;
                while self.pos < self.src.len() {
                    let b = self.src[self.pos];
                    if b.is_ascii_whitespace() || b == b'{' || b == b'}' || b == b'"' {
                        break;
                    }
                    self.pos += 1;
                }
                std::str::from_utf8(&self.src[start..self.pos])
                    .map(|s| Some(Token::Str(s.to_owned())))
                    .map_err(|_| Error::InvalidUtf8)
            }
        }
    }
}

/// Parses a text KeyValues document. The result contains the top-level entries
/// (usually a single root key such as `"AppState"`).
pub fn parse_text(input: &str) -> Result<KeyValues, Error> {
    // Tolerate a UTF-8 BOM and trailing NUL bytes (PICS buffers end with one).
    let input = input.trim_start_matches('\u{feff}').trim_end_matches('\0');
    let mut lexer = Lexer {
        src: input.as_bytes(),
        pos: 0,
    };
    parse_text_object(&mut lexer, 0, true)
}

fn parse_text_object(lx: &mut Lexer<'_>, depth: usize, top: bool) -> Result<KeyValues, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::TooDeep);
    }
    let mut kv = KeyValues::new();
    loop {
        let key = match lx.next()? {
            None if top => return Ok(kv),
            None => return Err(Error::UnexpectedEof),
            Some(Token::Close) if !top => return Ok(kv),
            Some(Token::Close) | Some(Token::Open) => return Err(Error::UnexpectedToken(lx.pos)),
            Some(Token::Str(s)) => s,
        };
        // `#include` / `#base` directives are skipped together with their argument.
        if key.starts_with('#') {
            lx.next()?;
            continue;
        }
        match lx.next()? {
            Some(Token::Open) => {
                let child = parse_text_object(lx, depth + 1, false)?;
                kv.push(key, Value::Object(child));
            }
            Some(Token::Str(v)) => kv.push(key, Value::String(v)),
            Some(Token::Close) => return Err(Error::UnexpectedToken(lx.pos)),
            None => return Err(Error::UnexpectedEof),
        }
    }
}

// ---------------------------------------------------------------------------
// Binary parser
// ---------------------------------------------------------------------------

mod bin {
    pub const MAP: u8 = 0x00;
    pub const STRING: u8 = 0x01;
    pub const INT32: u8 = 0x02;
    pub const FLOAT32: u8 = 0x03;
    pub const POINTER: u8 = 0x04;
    pub const WIDESTRING: u8 = 0x05;
    pub const COLOR: u8 = 0x06;
    pub const UINT64: u8 = 0x07;
    pub const END: u8 = 0x08;
    pub const INT64: u8 = 0x0A;
    pub const ALT_END: u8 = 0x0B;
}

struct Reader<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8, Error> {
        let b = *self.src.get(self.pos).ok_or(Error::UnexpectedEof)?;
        self.pos += 1;
        Ok(b)
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let end = self.pos.checked_add(N).ok_or(Error::UnexpectedEof)?;
        let slice = self.src.get(self.pos..end).ok_or(Error::UnexpectedEof)?;
        self.pos = end;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn cstr(&mut self) -> Result<String, Error> {
        let rest = self.src.get(self.pos..).ok_or(Error::UnexpectedEof)?;
        let len = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or(Error::UnexpectedEof)?;
        let s = std::str::from_utf8(&rest[..len]).map_err(|_| Error::InvalidUtf8)?;
        self.pos += len + 1;
        Ok(s.to_owned())
    }

    fn wide_cstr(&mut self) -> Result<String, Error> {
        let mut units = Vec::new();
        loop {
            let u = u16::from_le_bytes(self.take::<2>()?);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        String::from_utf16(&units).map_err(|_| Error::InvalidUtf8)
    }
}

/// Parses binary KeyValues. Returns the top-level object.
pub fn parse_binary(input: &[u8]) -> Result<KeyValues, Error> {
    let mut r = Reader { src: input, pos: 0 };
    parse_binary_object(&mut r, 0)
}

/// Parses binary KeyValues and also returns how many bytes were consumed,
/// for formats that store several consecutive documents.
pub fn parse_binary_prefix(input: &[u8]) -> Result<(KeyValues, usize), Error> {
    let mut r = Reader { src: input, pos: 0 };
    let kv = parse_binary_object(&mut r, 0)?;
    Ok((kv, r.pos))
}

fn parse_binary_object(r: &mut Reader<'_>, depth: usize) -> Result<KeyValues, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::TooDeep);
    }
    let mut kv = KeyValues::new();
    loop {
        let ty = match r.u8() {
            Ok(t) => t,
            // A top-level document may simply end without an END marker.
            Err(Error::UnexpectedEof) if depth == 0 => return Ok(kv),
            Err(e) => return Err(e),
        };
        if ty == bin::END || ty == bin::ALT_END {
            return Ok(kv);
        }
        let key = r.cstr()?;
        let value = match ty {
            bin::MAP => Value::Object(parse_binary_object(r, depth + 1)?),
            bin::STRING => Value::String(r.cstr()?),
            bin::WIDESTRING => Value::String(r.wide_cstr()?),
            bin::INT32 => Value::Int(i32::from_le_bytes(r.take()?)),
            bin::POINTER => Value::Pointer(i32::from_le_bytes(r.take()?)),
            bin::COLOR => Value::Color(u32::from_le_bytes(r.take()?)),
            bin::FLOAT32 => Value::Float(f32::from_le_bytes(r.take()?)),
            bin::UINT64 => Value::UInt64(u64::from_le_bytes(r.take()?)),
            bin::INT64 => Value::Int64(i64::from_le_bytes(r.take()?)),
            other => return Err(Error::UnknownType(other)),
        };
        kv.push(key, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
"AppState"
{
	"appid"		"440"
	"name"		"Team \"Fortress\" 2"
	"installdir"		"Team Fortress 2"
	// comment
	"InstalledDepots"
	{
		"441"
		{
			"manifest"		"123456789"
		}
	}
	"flag" [$WIN32] "1"
	unquoted value
}
"#;

    #[test]
    fn parses_text() {
        let kv = parse_text(MANIFEST).unwrap();
        let app = kv.obj("AppState").unwrap();
        assert_eq!(app.u64("appid"), Some(440));
        assert_eq!(app.str("NAME"), Some("Team \"Fortress\" 2"));
        assert_eq!(app.u64("installeddepots/441/manifest"), Some(123_456_789));
        assert_eq!(app.str("flag"), Some("1"));
        assert_eq!(app.str("unquoted"), Some("value"));
    }

    #[test]
    fn text_roundtrip() {
        let kv = parse_text(MANIFEST).unwrap();
        let again = parse_text(&kv.to_text()).unwrap();
        assert_eq!(kv, again);
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        for input in ["{", "\"a\" {", "\"unterminated", "}", "\"a\""] {
            assert!(parse_text(input).is_err(), "{input:?}");
        }
        let deep = "\"a\" {".repeat(MAX_DEPTH + 5);
        assert_eq!(parse_text(&deep), Err(Error::TooDeep));
    }

    #[test]
    fn parses_binary() {
        let mut data = vec![bin::MAP];
        data.extend_from_slice(b"root\0");
        data.push(bin::STRING);
        data.extend_from_slice(b"name\0STEArMh\0");
        data.push(bin::INT32);
        data.extend_from_slice(b"id\0");
        data.extend_from_slice(&42i32.to_le_bytes());
        data.push(bin::UINT64);
        data.extend_from_slice(b"big\0");
        data.extend_from_slice(&u64::MAX.to_le_bytes());
        data.push(bin::END);
        data.push(bin::END);
        let kv = parse_binary(&data).unwrap();
        assert_eq!(kv.str("root/name"), Some("STEArMh"));
        assert_eq!(kv.u64("root/id"), Some(42));
        assert_eq!(kv.u64("root/big"), Some(u64::MAX));
    }

    #[test]
    fn binary_truncated_is_error() {
        let data = [bin::INT32, b'a', 0, 1, 2];
        assert_eq!(parse_binary(&data), Err(Error::UnexpectedEof));
        assert_eq!(
            parse_binary(&[0x42, b'a', 0]),
            Err(Error::UnknownType(0x42))
        );
    }
}
