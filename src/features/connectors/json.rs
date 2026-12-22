//! Minimal, zero-dependency JSON parser and string escaper for the connector
//! NDJSON protocol.

const MAX_DEPTH: usize = 32;
pub const MAX_JSON_BYTES: usize = 512 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn parse(input: &str) -> Result<Self, String> {
        if input.len() > MAX_JSON_BYTES {
            return Err("json payload too large".into());
        }
        let mut p = Parser { b: input.as_bytes(), i: 0 };
        p.ws();
        let v = p.value(0)?;
        p.ws();
        if p.i != p.b.len() {
            return Err(format!("trailing bytes at offset {}", p.i));
        }
        Ok(v)
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_f32(&self) -> Option<f32> {
        self.as_f64().map(|n| n as f32)
    }

    pub fn as_u32(&self) -> Option<u32> {
        self.as_f64().filter(|n| *n >= 0.0).map(|n| n as u32)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a.as_slice()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        self.as_arr()
    }

    pub fn as_i64(&self) -> Option<i64> {
        self.as_f64().map(|n| n as i64)
    }
}

pub fn parse(input: &str) -> Result<Json, String> {
    Json::parse(input)
}

/// Escapes a Rust string as a JSON string literal (including surrounding quotes).
pub fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str(r#"\""#),
            '\\' => out.push_str(r"\\"),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!(r"\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    fn ws(&mut self) {
        while let Some(c) = self.peek() {
            if matches!(c, b' ' | b'\t' | b'\r' | b'\n') {
                self.i += 1;
            } else {
                break;
            }
        }
    }

    fn eat(&mut self, expected: u8) -> Result<(), String> {
        match self.peek() {
            Some(c) if c == expected => {
                self.i += 1;
                Ok(())
            }
            _ => Err(format!("expected '{}' at offset {}", expected as char, self.i)),
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err("json nesting too deep".into());
        }
        self.ws();
        match self.peek() {
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string().map(Json::Str),
            Some(b't') => self.lit(b"true").map(|_| Json::Bool(true)),
            Some(b'f') => self.lit(b"false").map(|_| Json::Bool(false)),
            Some(b'n') => self.lit(b"null").map(|_| Json::Null),
            Some(c) if c == b'-' || c.is_ascii_digit() => self.number().map(Json::Num),
            Some(c) => Err(format!("unexpected '{}' at offset {}", c as char, self.i)),
            None => Err("unexpected end of json".into()),
        }
    }

    fn lit(&mut self, pat: &[u8]) -> Result<(), String> {
        if self.b.get(self.i..self.i + pat.len()) == Some(pat) {
            self.i += pat.len();
            Ok(())
        } else {
            Err(format!("invalid literal at offset {}", self.i))
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.eat(b'{')?;
        self.ws();
        let mut pairs = Vec::new();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Ok(Json::Obj(pairs));
        }
        loop {
            self.ws();
            let k = self.string()?;
            self.ws();
            self.eat(b':')?;
            let v = self.value(depth)?;
            pairs.push((k, v));
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b'}') => {
                    self.i += 1;
                    return Ok(Json::Obj(pairs));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.i)),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.eat(b'[')?;
        self.ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Ok(Json::Arr(items));
        }
        loop {
            items.push(self.value(depth)?);
            self.ws();
            match self.peek() {
                Some(b',') => self.i += 1,
                Some(b']') => {
                    self.i += 1;
                    return Ok(Json::Arr(items));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.i)),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.eat(b'"')?;
        let mut out = String::new();
        while let Some(c) = self.peek() {
            if c == b'"' {
                self.i += 1;
                return Ok(out);
            }
            if c == b'\\' {
                self.i += 1;
                let esc = self.peek().ok_or_else(|| "unterminated escape".to_string())?;
                self.i += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.b.get(self.i..self.i + 2) != Some(b"\\u") {
                                return Err("unpaired surrogate".into());
                            }
                            self.i += 2;
                            let low = self.hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate".into());
                            }
                            let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(cp).ok_or_else(|| "invalid codepoint".to_string())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32).ok_or_else(|| "invalid codepoint".to_string())?;
                            out.push(ch);
                        }
                    }
                    other => return Err(format!("invalid escape '\\{}'", other as char)),
                }
            } else if c < 0x20 {
                return Err("control character in string".into());
            } else {
                // Decode UTF-8 sequence starting at self.i.
                let rest = std::str::from_utf8(&self.b[self.i..]).map_err(|_| "invalid utf-8".to_string())?;
                let ch = rest.chars().next().ok_or_else(|| "unexpected eof".to_string())?;
                out.push(ch);
                self.i += ch.len_utf8();
            }
        }
        Err("unterminated string".into())
    }

    fn hex4(&mut self) -> Result<u16, String> {
        let s = self.b.get(self.i..self.i + 4).ok_or_else(|| "short unicode escape".to_string())?;
        let text = std::str::from_utf8(s).map_err(|_| "invalid unicode escape".to_string())?;
        let v = u16::from_str_radix(text, 16).map_err(|_| "invalid hex in unicode escape".to_string())?;
        self.i += 4;
        Ok(v)
    }

    fn number(&mut self) -> Result<f64, String> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.i += 1;
        }
        match self.peek() {
            Some(b'0') => self.i += 1,
            Some(c) if c.is_ascii_digit() => {
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
            }
            _ => return Err(format!("invalid number at offset {}", self.i)),
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                return Err("missing fractional digits".into());
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !self.peek().is_some_and(|c| c.is_ascii_digit()) {
                return Err("missing exponent digits".into());
            }
            while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                self.i += 1;
            }
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "invalid number".to_string())?;
        let n: f64 = s.parse().map_err(|_| "number parse failed".to_string())?;
        if n.is_finite() {
            Ok(n)
        } else {
            Err("non-finite number".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_objects_arrays_and_escapes() {
        let raw = r#"{"ok":true,"n":-12.5e1,"msg":"hi \"world\"\n\u2764\ud83d\ude80","arr":[null,false,1]}"#;
        let v = Json::parse(raw).unwrap();
        assert_eq!(v.get("ok").and_then(Json::as_bool), Some(true));
        assert_eq!(v.get("n").and_then(Json::as_f64), Some(-125.0));
        assert_eq!(v.get("msg").and_then(Json::as_str), Some("hi \"world\"\n❤🚀"));
        assert_eq!(v.get("arr").and_then(Json::as_arr).map(|a| a.len()), Some(3));
    }

    #[test]
    fn rejects_deep_nesting_and_trailing_garbage() {
        let deep = "[".repeat(40) + &"]".repeat(40);
        assert!(Json::parse(&deep).is_err());
        assert!(Json::parse(r#"{"a":1} extra"#).is_err());
    }

    #[test]
    fn quote_roundtrips() {
        let orig = "a\"b\\c\n\t";
        let q = quote(orig);
        assert_eq!(Json::parse(&q).unwrap().as_str(), Some(orig));
    }
}
