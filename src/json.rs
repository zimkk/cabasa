//! JSON values, a strict parser and a writer.

use std::fmt;

/// A JSON value. An object keeps its fields in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// What was wrong, and at which byte.
#[derive(Clone, Debug, PartialEq)]
pub struct JsonError {
    pub message: &'static str,
    /// How many bytes into the text.
    pub at: usize,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at byte {}", self.message, self.at)
    }
}

/// Deeper values are refused, so hostile input can't overflow the stack.
const MAX_DEPTH: usize = 96;

impl Json {
    /// Reads one value and nothing after it. An object that repeats a key is refused, since two readers
    /// could then disagree on what it says.
    pub fn parse(text: &str) -> Result<Json, JsonError> {
        let mut parser = Parser { text: text, bytes: text.as_bytes(), at: 0 };
        parser.skip_space();
        let value = parser.value(0)?;
        parser.skip_space();
        if parser.at < parser.bytes.len() {
            return Err(parser.error("text after the value"));
        }
        Ok(value)
    }

    /// An object with these fields, in this order.
    pub fn object(fields: Vec<(&str, Json)>) -> Json {
        let mut all = Vec::with_capacity(fields.len());
        for (name, value) in fields {
            all.push((name.to_string(), value));
        }
        Json::Object(all)
    }

    /// A string.
    pub fn str(text: &str) -> Json {
        Json::Str(text.to_string())
    }

    /// A whole number, or a float if it is too large for one.
    pub fn from_u64(value: u64) -> Json {
        if value > i64::MAX as u64 { Json::Float(value as f64) } else { Json::Int(value as i64) }
    }

    /// A field of an object.
    pub fn get(&self, name: &str) -> Option<&Json> {
        if let Json::Object(fields) = self {
            for (key, value) in fields.iter() {
                if key.as_str() == name {
                    return Some(value);
                }
            }
        }
        None
    }

    /// A value at a path such as `customer.address.city`, or `args.0` for the first of a list.
    pub fn at(&self, path: &str) -> Option<&Json> {
        let mut value = self;
        for name in path.split('.') {
            value = match value {
                Json::Array(items) => items.get(name.parse::<usize>().ok()?)?,
                _ => value.get(name)?,
            };
        }
        Some(value)
    }

    /// Sets a field of an object, and does nothing to any other value.
    pub fn set(&mut self, name: &str, value: Json) {
        if let Json::Object(fields) = self {
            for field in fields.iter_mut() {
                if field.0.as_str() == name {
                    field.1 = value;
                    return;
                }
            }
            fields.push((name.to_string(), value));
        }
    }

    /// The text, if this is a string.
    pub fn as_str(&self) -> Option<&str> {
        if let Json::Str(text) = self { Some(text.as_str()) } else { None }
    }

    /// The number, if this is a whole one.
    pub fn as_i64(&self) -> Option<i64> {
        if let Json::Int(value) = self { Some(*value) } else { None }
    }

    /// The number, if this is a whole one and not negative.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Int(value) if *value >= 0 => Some(*value as u64),
            _ => None,
        }
    }

    /// The number, if this is one.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Int(value) => Some(*value as f64),
            Json::Float(value) => Some(*value),
            _ => None,
        }
    }

    /// The truth value, if this is one.
    pub fn as_bool(&self) -> Option<bool> {
        if let Json::Bool(value) = self { Some(*value) } else { None }
    }

    /// The items, if this is an array.
    pub fn as_array(&self) -> Option<&Vec<Json>> {
        if let Json::Array(items) = self { Some(items) } else { None }
    }

    /// The text of a field, or `""`.
    pub fn text(&self, name: &str) -> &str {
        match self.get(name) {
            Some(Json::Str(text)) => text.as_str(),
            _ => "",
        }
    }

    /// The whole number in a field, or 0.
    pub fn integer(&self, name: &str) -> i64 {
        self.get(name).and_then(|value| value.as_i64()).unwrap_or(0)
    }

    /// The number in a field, also one with a fraction, or 0.
    pub fn number(&self, name: &str) -> f64 {
        self.get(name).and_then(|value| value.as_f64()).unwrap_or(0.0)
    }

    /// Whether a field is `true`.
    pub fn is(&self, name: &str) -> bool {
        self.get(name) == Some(&Json::Bool(true))
    }

    /// The whole number in a field, or 0 if it is less than 0 or isn't there.
    pub fn count(&self, name: &str) -> u64 {
        match self.get(name) {
            Some(value) => value.as_u64().unwrap_or(0),
            None => 0,
        }
    }

    /// Adds this to `out` as JSON on one line.
    pub fn write(&self, out: &mut String) {
        match self {
            Json::Null => out.push_str("null"),
            Json::Bool(true) => out.push_str("true"),
            Json::Bool(false) => out.push_str("false"),
            Json::Int(value) => write_int(*value, out),
            Json::Float(value) => {
                if value.is_finite() {
                    let text = format!("{:?}", value);
                    out.push_str(&text);
                } else {
                    out.push_str("null");
                }
            }
            Json::Str(text) => write_str(text, out),
            Json::Array(items) => {
                out.push('[');
                let mut is_first = true;
                for item in items.iter() {
                    if !is_first {
                        out.push(',');
                    }
                    is_first = false;
                    item.write(out);
                }
                out.push(']');
            }
            Json::Object(fields) => {
                out.push('{');
                let mut is_first = true;
                for (name, value) in fields.iter() {
                    if !is_first {
                        out.push(',');
                    }
                    is_first = false;
                    write_str(name, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = String::new();
        self.write(&mut text);
        f.write_str(&text)
    }
}

fn write_int(value: i64, out: &mut String) {
    let mut digits = [0u8; 20];
    let mut count = 0;
    let mut rest = value.unsigned_abs();
    if value < 0 {
        out.push('-');
    }
    loop {
        digits[count] = (rest % 10) as u8;
        count += 1;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    while count > 0 {
        count -= 1;
        out.push((b'0' + digits[count]) as char);
    }
}

const HEX: &[u8; 16] = b"0123456789abcdef";

/// Writes a string with its quotes. Runs that need no escape are copied whole.
pub fn write_str(text: &str, out: &mut String) {
    let bytes = text.as_bytes();
    out.reserve(bytes.len() + 2);
    out.push('"');
    let mut start = 0;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte >= 0x20 && byte != b'"' && byte != b'\\' {
            at += 1;
            continue;
        }
        out.push_str(&text[start..at]);
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => {
                out.push_str("\\u00");
                out.push(HEX[(byte >> 4) as usize] as char);
                out.push(HEX[(byte & 15) as usize] as char);
            }
        }
        at += 1;
        start = at;
    }
    out.push_str(&text[start..]);
    out.push('"');
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: &'static str) -> JsonError {
        JsonError { message: message, at: self.at }
    }

    fn peek(&self) -> u8 {
        if self.at < self.bytes.len() { self.bytes[self.at] } else { 0 }
    }

    fn skip_space(&mut self) {
        while self.at < self.bytes.len() {
            match self.bytes[self.at] {
                b' ' | b'\n' | b'\r' | b'\t' => self.at += 1,
                _ => return,
            }
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, JsonError> {
        if self.bytes[self.at..].starts_with(word.as_bytes()) {
            self.at += word.len();
            Ok(value)
        } else {
            Err(self.error("unknown word"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > MAX_DEPTH {
            return Err(self.error("nested too deeply"));
        }
        if self.at >= self.bytes.len() {
            return Err(self.error("the text ends too early"));
        }
        match self.bytes[self.at] {
            b'{' => self.fields(depth),
            b'[' => self.items(depth),
            b'"' => Ok(Json::Str(self.string()?)),
            b't' => self.word("true", Json::Bool(true)),
            b'f' => self.word("false", Json::Bool(false)),
            b'n' => self.word("null", Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => Err(self.error("expected a value")),
        }
    }

    fn items(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.at += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == b']' {
            self.at += 1;
            return Ok(Json::Array(items));
        }
        loop {
            self.skip_space();
            items.push(self.value(depth + 1)?);
            self.skip_space();
            match self.peek() {
                b',' => self.at += 1,
                b']' => {
                    self.at += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.error("expected `,` or `]`")),
            }
        }
    }

    fn fields(&mut self, depth: usize) -> Result<Json, JsonError> {
        self.at += 1;
        let mut fields: Vec<(String, Json)> = Vec::new();
        self.skip_space();
        if self.peek() == b'}' {
            self.at += 1;
            return Ok(Json::Object(fields));
        }
        loop {
            self.skip_space();
            if self.peek() != b'"' {
                return Err(self.error("expected a field's name"));
            }
            let name = self.string()?;
            self.skip_space();
            if self.peek() != b':' {
                return Err(self.error("expected `:`"));
            }
            self.at += 1;
            self.skip_space();
            let value = self.value(depth + 1)?;
            fields.push((name, value));
            self.skip_space();
            match self.peek() {
                b',' => self.at += 1,
                b'}' => {
                    self.at += 1;
                    break;
                }
                _ => return Err(self.error("expected `,` or `}`")),
            }
        }
        if repeats_a_name(&fields) {
            return Err(self.error("an object repeats a field"));
        }
        Ok(Json::Object(fields))
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.at += 1;
        let mut out = String::new();
        let mut start = self.at;
        loop {
            if self.at >= self.bytes.len() {
                return Err(self.error("a string has no end"));
            }
            match self.bytes[self.at] {
                b'"' => {
                    out.push_str(&self.text[start..self.at]);
                    self.at += 1;
                    return Ok(out);
                }
                b'\\' => {
                    out.push_str(&self.text[start..self.at]);
                    self.at += 1;
                    let letter = self.escape()?;
                    out.push(letter);
                    start = self.at;
                }
                byte if byte < 0x20 => return Err(self.error("a control character in a string")),
                _ => self.at += 1,
            }
        }
    }

    fn escape(&mut self) -> Result<char, JsonError> {
        let byte = self.peek();
        self.at += 1;
        match byte {
            b'"' => Ok('"'),
            b'\\' => Ok('\\'),
            b'/' => Ok('/'),
            b'b' => Ok('\u{8}'),
            b'f' => Ok('\u{c}'),
            b'n' => Ok('\n'),
            b'r' => Ok('\r'),
            b't' => Ok('\t'),
            b'u' => {
                let first = self.hex4()?;
                if first >= 0xdc00 && first < 0xe000 {
                    return Err(self.error("half of a surrogate pair"));
                }
                if first < 0xd800 || first >= 0xe000 {
                    return char::from_u32(first).ok_or(self.error("not a character"));
                }
                if !self.bytes[self.at..].starts_with(b"\\u") {
                    return Err(self.error("half of a surrogate pair"));
                }
                self.at += 2;
                let second = self.hex4()?;
                if second < 0xdc00 || second >= 0xe000 {
                    return Err(self.error("half of a surrogate pair"));
                }
                let code = 0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00);
                char::from_u32(code).ok_or(self.error("not a character"))
            }
            _ => Err(self.error("unknown escape")),
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        if self.bytes.len() - self.at < 4 {
            return Err(self.error("a short \\u escape"));
        }
        let mut code: u32 = 0;
        for _ in 0..4 {
            let byte = self.bytes[self.at];
            let digit = match byte {
                b'0'..=b'9' => byte - b'0',
                b'a'..=b'f' => byte - b'a' + 10,
                b'A'..=b'F' => byte - b'A' + 10,
                _ => return Err(self.error("a bad \\u escape")),
            };
            code = code * 16 + digit as u32;
            self.at += 1;
        }
        Ok(code)
    }

    fn digits(&mut self) -> Result<(), JsonError> {
        if !self.peek().is_ascii_digit() {
            return Err(self.error("expected a digit"));
        }
        while self.peek().is_ascii_digit() {
            self.at += 1;
        }
        Ok(())
    }

    fn number(&mut self) -> Result<Json, JsonError> {
        let start = self.at;
        let mut is_whole = true;
        if self.peek() == b'-' {
            self.at += 1;
        }
        if self.peek() == b'0' {
            self.at += 1;
        } else {
            self.digits()?;
        }
        if self.peek() == b'.' {
            is_whole = false;
            self.at += 1;
            self.digits()?;
        }
        if self.peek() == b'e' || self.peek() == b'E' {
            is_whole = false;
            self.at += 1;
            if self.peek() == b'+' || self.peek() == b'-' {
                self.at += 1;
            }
            self.digits()?;
        }
        let text = &self.text[start..self.at];
        if is_whole {
            if let Ok(value) = text.parse::<i64>() {
                return Ok(Json::Int(value));
            }
        }
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok(Json::Float(value)),
            _ => Err(self.error("a number out of range")),
        }
    }
}

fn repeats_a_name(fields: &Vec<(String, Json)>) -> bool {
    // Few objects are large, and sorting those keeps a hostile one from taking quadratic time.
    if fields.len() < 24 {
        for i in 0..fields.len() {
            for j in 0..i {
                if fields[i].0 == fields[j].0 {
                    return true;
                }
            }
        }
        return false;
    }
    let mut names: Vec<&str> = Vec::with_capacity(fields.len());
    for (name, _) in fields.iter() {
        names.push(name.as_str());
    }
    names.sort();
    for i in 1..names.len() {
        if names[i] == names[i - 1] {
            return true;
        }
    }
    false
}
