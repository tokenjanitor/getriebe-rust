//! A reader for traces in the Informal Trace Format (ITF), the JSON format in which Quint writes runs of a model
//! (`quint run --out-itf`, `quint test --out-itf`; https://apalache-mc.org/docs/adr/015adr-trace.html).
//!
//! It has two parts: a small JSON parser and the decoding of the ITF forms on top of it: integers as `{"#bigint":
//! "..."}`, tuples as `{"#tup": [...]}`, sets as `{"#set": [...]}` and maps as `{"#map": [[key, value], ...]}`; other
//! objects are records. The traces are written by the Quint release that the repository pins, so the parser accepts
//! JSON as the standard defines it but does not aim to be fast or to report errors in detail.

use std::collections::BTreeMap;

/// A value of a trace.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Str(String),
    List(Vec<Value>),
    Tup(Vec<Value>),
    /// The elements in the order of the trace.
    Set(Vec<Value>),
    /// The pairs in the order of the trace.
    Map(Vec<(Value, Value)>),
    Record(BTreeMap<String, Value>),
}

/// A trace: the names of its state variables, the metadata of the trace and its states, each a record of the
/// variables. The metadata are those of the top level (`#meta`), decoded like the states; an empty record if there
/// are none.
#[derive(Debug)]
pub struct Trace {
    pub vars: Vec<String>,
    pub meta: Value,
    pub states: Vec<Value>,
}

impl Value {
    /// Field `name` of a record; panics if there is none, as a trace of another model would.
    pub fn get(&self, name: &str) -> &Value {
        match self {
            Value::Record(r) => r
                .get(name)
                .unwrap_or_else(|| panic!("no field {name} in {self:?}")),
            other => panic!("not a record: {other:?}"),
        }
    }

    pub fn int(&self) -> i64 {
        match self {
            Value::Int(n) => *n,
            other => panic!("not an integer: {other:?}"),
        }
    }

    pub fn bool(&self) -> bool {
        match self {
            Value::Bool(b) => *b,
            other => panic!("not a Boolean: {other:?}"),
        }
    }

    pub fn str(&self) -> &str {
        match self {
            Value::Str(s) => s,
            other => panic!("not a string: {other:?}"),
        }
    }

    /// The elements of a list, a tuple or a set.
    pub fn items(&self) -> &[Value] {
        match self {
            Value::List(v) | Value::Tup(v) | Value::Set(v) => v,
            other => panic!("not a list, tuple or set: {other:?}"),
        }
    }

    /// The pairs of a map.
    pub fn pairs(&self) -> &[(Value, Value)] {
        match self {
            Value::Map(m) => m,
            other => panic!("not a map: {other:?}"),
        }
    }

    /// The value of a map at `key`, if any.
    pub fn at(&self, key: &Value) -> Option<&Value> {
        self.pairs().iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

/// Reads a trace from the text of an ITF file. The state variables are named by their last segment: Quint writes
/// `scenarios::protocol::db` for the variable `db` of the module `protocol` imported in `scenarios`.
pub fn parse_trace(text: &str) -> Result<Trace, String> {
    let mut json = Parser::new(text).document()?;
    let meta = match &mut json {
        Json::Object(fields) => match fields.iter().position(|(k, _)| k == "#meta") {
            Some(k) => itf(fields.remove(k).1)?,
            None => Value::Record(BTreeMap::new()),
        },
        _ => return Err("a trace is not a JSON object".to_string()),
    };
    let top = itf(json)?;
    let field = |name: &str| match &top {
        Value::Record(r) => match r.get(name) {
            Some(Value::List(items)) => Ok(items),
            _ => Err(format!("a trace has no list {name}")),
        },
        _ => Err("a trace is not a JSON object".to_string()),
    };
    let vars = field("vars")?
        .iter()
        .map(|v| short(v.str()).to_string())
        .collect();
    let states = field("states")?
        .iter()
        .map(|s| match s {
            Value::Record(r) => Value::Record(
                r.iter()
                    .filter(|(k, _)| !k.starts_with('#'))
                    .map(|(k, v)| (short(k).to_string(), v.clone()))
                    .collect(),
            ),
            other => panic!("a state is not a record: {other:?}"),
        })
        .collect();
    Ok(Trace { vars, meta, states })
}

fn short(name: &str) -> &str {
    name.rsplit("::").next().unwrap_or(name)
}

/// A JSON value.
#[derive(Debug)]
enum Json {
    Null,
    Bool(bool),
    Number(String),
    Str(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

/// Decodes the ITF forms of a JSON value.
fn itf(json: Json) -> Result<Value, String> {
    Ok(match json {
        Json::Null => return Err("null is not an ITF value".to_string()),
        Json::Bool(b) => Value::Bool(b),
        Json::Number(n) => Value::Int(n.parse().map_err(|_| format!("not an integer: {n}"))?),
        Json::Str(s) => Value::Str(s),
        Json::Array(a) => Value::List(a.into_iter().map(itf).collect::<Result<_, _>>()?),
        Json::Object(mut fields) => {
            let form = match fields.as_slice() {
                [(k, _)] if k.starts_with('#') && k != "#meta" => Some(k.clone()),
                _ => None,
            };
            match form.as_deref() {
                Some("#bigint") => match fields.pop() {
                    Some((_, Json::Str(n))) => Value::Int(
                        n.parse()
                            .map_err(|_| format!("integer out of range: {n}"))?,
                    ),
                    other => return Err(format!("bad #bigint: {other:?}")),
                },
                Some("#tup") => Value::Tup(elements(fields.pop())?),
                Some("#set") => Value::Set(elements(fields.pop())?),
                Some("#map") => Value::Map(
                    elements(fields.pop())?
                        .into_iter()
                        .map(|pair| match pair {
                            Value::List(mut kv) if kv.len() == 2 => {
                                let v = kv.pop().unwrap();
                                Ok((kv.pop().unwrap(), v))
                            }
                            other => Err(format!("bad #map entry: {other:?}")),
                        })
                        .collect::<Result<_, _>>()?,
                ),
                Some(other) => return Err(format!("unsupported ITF form {other}")),
                None => Value::Record(
                    fields
                        .into_iter()
                        .map(|(k, v)| {
                            // `#meta` holds data of the tool, not of the model; keep it out of the way as a string.
                            let v = if k.starts_with('#') {
                                Value::Str(format!("{v:?}"))
                            } else {
                                itf(v)?
                            };
                            Ok((k, v))
                        })
                        .collect::<Result<_, String>>()?,
                ),
            }
        }
    })
}

fn elements(field: Option<(String, Json)>) -> Result<Vec<Value>, String> {
    match field {
        Some((_, Json::Array(a))) => a.into_iter().map(itf).collect(),
        other => Err(format!("expected an array: {other:?}")),
    }
}

/// A recursive-descent parser for JSON (RFC 8259).
struct Parser<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Parser<'a> {
        Parser {
            text: text.as_bytes(),
            pos: 0,
        }
    }

    fn document(&mut self) -> Result<Json, String> {
        let v = self.value()?;
        self.space();
        if self.pos != self.text.len() {
            return Err(self.error("text after the value"));
        }
        Ok(v)
    }

    fn error(&self, what: &str) -> String {
        format!("{what} at byte {}", self.pos)
    }

    fn space(&mut self) {
        while let Some(b' ' | b'\t' | b'\n' | b'\r') = self.text.get(self.pos) {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.space();
        self.text.get(self.pos).copied()
    }

    fn expect(&mut self, c: u8) -> Result<(), String> {
        if self.peek() == Some(c) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(&format!("expected '{}'", c as char)))
        }
    }

    fn literal(&mut self, word: &str, value: Json) -> Result<Json, String> {
        if self.text[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error("unknown literal"))
        }
    }

    fn value(&mut self) -> Result<Json, String> {
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Json::Str(self.string()?)),
            Some(b't') => self.literal("true", Json::Bool(true)),
            Some(b'f') => self.literal("false", Json::Bool(false)),
            Some(b'n') => self.literal("null", Json::Null),
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error("expected a value")),
        }
    }

    fn object(&mut self) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut fields = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(fields));
        }
        loop {
            if self.peek() != Some(b'"') {
                return Err(self.error("expected a field name"));
            }
            let k = self.string()?;
            self.expect(b':')?;
            fields.push((k, self.value()?));
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Object(fields));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }

    fn array(&mut self) -> Result<Json, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }
        loop {
            items.push(self.value()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.pos;
        while let Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') = self.text.get(self.pos) {
            self.pos += 1;
        }
        let n = std::str::from_utf8(&self.text[start..self.pos]).map_err(|e| e.to_string())?;
        Ok(Json::Number(n.to_string()))
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = Vec::new();
        loop {
            let Some(&c) = self.text.get(self.pos) else {
                return Err(self.error("unterminated string"));
            };
            self.pos += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.text.get(self.pos) else {
                        return Err(self.error("unterminated escape"));
                    };
                    self.pos += 1;
                    let ch = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) {
                                if !self.text[self.pos..].starts_with(b"\\u") {
                                    return Err(self.error("lone surrogate"));
                                }
                                self.pos += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF)
                            } else {
                                hi
                            };
                            char::from_u32(code).ok_or_else(|| self.error("bad \\u escape"))?
                        }
                        _ => return Err(self.error("bad escape")),
                    };
                    let mut buf = [0; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                _ => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|e| e.to_string())
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self
            .text
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| self.error("short \\u escape"))?;
        let s = std::str::from_utf8(digits).map_err(|e| e.to_string())?;
        let n = u32::from_str_radix(s, 16).map_err(|_| self.error("bad \\u escape"))?;
        self.pos += 4;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_itf_forms() {
        let t = parse_trace(
            r##"{"#meta":{"format":"ITF"},"vars":["m::x"],"states":[{"#meta":{"index":0},
              "m::x":{"n":{"#bigint":"-12"},"t":{"#tup":["a",1]},"s":{"#set":[true,false]},
                      "m":{"#map":[["k",[]]]},"e":"é\"\\"}}]}"##,
        )
        .unwrap();
        assert_eq!(t.vars, vec!["x"]);
        assert_eq!(t.meta.get("format").str(), "ITF");
        let x = t.states[0].get("x");
        assert_eq!(x.get("n").int(), -12);
        assert_eq!(
            x.get("t"),
            &Value::Tup(vec![Value::Str("a".into()), Value::Int(1)])
        );
        assert_eq!(x.get("s").items().len(), 2);
        assert_eq!(
            x.get("m").at(&Value::Str("k".into())),
            Some(&Value::List(vec![]))
        );
        assert_eq!(x.get("e").str(), "é\"\\");
    }

    #[test]
    fn rejects_broken_json() {
        for text in [
            "{",
            "[1,]",
            r#"{"a" 1}"#,
            r#""abc"#,
            "nul",
            r#"{"vars":[],"states":[]} x"#,
            r#"{"vars":[]}"#,
            "[]",
        ] {
            assert!(parse_trace(text).is_err(), "{text}");
        }
    }
}
