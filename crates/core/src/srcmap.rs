//! Restricted YAML/JSON front-end with source spans (CL-FR-11, §11 YAML injection).
//!
//! Accepts YAML 1.2 core-schema data only: no anchors/aliases, no tags, no duplicate keys,
//! no multi-document streams; enforces byte/node/depth limits. JSON is accepted because it
//! is a YAML subset. Numbers are kept as exact text (no float conversion).
use crate::diag::{Diagnostic, Span};
use crate::limits::Limits;
use serde_json::{Map, Number, Value};
use std::collections::BTreeMap;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

#[derive(Debug)]
pub struct Parsed {
    pub value: Value,
    /// JSON pointer -> span of the node.
    pub spans: BTreeMap<String, Span>,
}

impl Parsed {
    pub fn span_of(&self, pointer: &str) -> Option<Span> {
        // Walk up the pointer until we find a known span.
        let mut p = pointer.to_string();
        loop {
            if let Some(s) = self.spans.get(&p) {
                return Some(s.clone());
            }
            match p.rfind('/') {
                Some(i) => p.truncate(i),
                None => return self.spans.get("").cloned(),
            }
        }
    }

    /// Like [`Parsed::span_of`], but never falls back to the document root for a pointer below
    /// it: a location the document does not contain (e.g. `/inverse/x` of a synthesized
    /// inverse, or `/preserve` when there is no `preserve` key) gets no span.
    pub fn span_within(&self, pointer: &str) -> Option<Span> {
        let mut p = pointer.to_string();
        loop {
            if p.is_empty() {
                return if pointer.is_empty() {
                    self.spans.get("").cloned()
                } else {
                    None
                };
            }
            if let Some(s) = self.spans.get(&p) {
                return Some(s.clone());
            }
            let i = p.rfind('/')?;
            p.truncate(i);
        }
    }
}

enum Frame {
    Seq(Vec<Value>, String),
    Map(Map<String, Value>, String, Option<String>),
}

struct Recv {
    stack: Vec<Frame>,
    root: Option<Value>,
    spans: BTreeMap<String, Span>,
    err: Option<Diagnostic>,
    nodes: usize,
    docs: usize,
    limits: Limits,
}

fn esc(k: &str) -> String {
    k.replace('~', "~0").replace('/', "~1")
}

fn scalar(s: String, style: TScalarStyle) -> Value {
    if style != TScalarStyle::Plain {
        return Value::String(s);
    }
    match s.as_str() {
        "" | "~" | "null" | "Null" | "NULL" => return Value::Null,
        "true" | "True" | "TRUE" => return Value::Bool(true),
        "false" | "False" | "FALSE" => return Value::Bool(false),
        _ => {}
    }
    if is_number(&s)
        && let Ok(n) = s.parse::<Number>()
    {
        return Value::Number(n);
    }
    Value::String(s)
}

fn is_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let st = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == st {
        return false;
    }
    if b[st] == b'0' && i - st > 1 {
        return false;
    } // leading zeros => string (e.g. "007")
    if i < b.len() && b[i] == b'.' {
        i += 1;
        let f = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == f {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let e = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == e {
            return false;
        }
    }
    i == b.len()
}

impl Recv {
    fn fail(&mut self, code: &str, m: Marker, msg: &str) {
        if self.err.is_none() {
            let mut d = Diagnostic::error(code, "", msg);
            d.span = Some(Span {
                line: m.line(),
                col: m.col() + 1,
            });
            self.err = Some(d);
        }
    }
    fn child_ptr(&self) -> String {
        match self.stack.last() {
            None => String::new(),
            Some(Frame::Seq(v, p)) => format!("{p}/{}", v.len()),
            Some(Frame::Map(_, p, Some(k))) => format!("{p}/{}", esc(k)),
            Some(Frame::Map(_, p, None)) => format!("{p}/<key>"),
        }
    }
    fn push_value(&mut self, v: Value, m: Marker) {
        match self.stack.last_mut() {
            None => self.root = Some(v),
            Some(Frame::Seq(a, _)) => a.push(v),
            Some(Frame::Map(map, _, key)) => match key.take() {
                None => match v {
                    Value::String(s) => {
                        if map.contains_key(&s) {
                            let s2 = s.clone();
                            self.fail("YAML_DUPLICATE_KEY", m, &format!("duplicate key '{s2}'"));
                        } else if let Some(Frame::Map(_, _, k)) = self.stack.last_mut() {
                            *k = Some(s);
                        }
                    }
                    Value::Number(n) => {
                        if let Some(Frame::Map(_, _, k)) = self.stack.last_mut() {
                            *k = Some(n.to_string());
                        }
                    }
                    Value::Bool(b) => {
                        if let Some(Frame::Map(_, _, k)) = self.stack.last_mut() {
                            *k = Some(b.to_string());
                        }
                    }
                    _ => self.fail("YAML_KEY", m, "mapping keys must be scalars"),
                },
                Some(k) => {
                    map.insert(k, v);
                }
            },
        }
    }
    fn is_key_position(&self) -> bool {
        matches!(self.stack.last(), Some(Frame::Map(_, _, None)))
    }
}

impl MarkedEventReceiver for Recv {
    fn on_event(&mut self, ev: Event, m: Marker) {
        if self.err.is_some() {
            return;
        }
        match &ev {
            Event::Scalar(..) | Event::SequenceStart(..) | Event::MappingStart(..) => {
                self.nodes += 1;
                if self.nodes > self.limits.max_nodes {
                    self.fail(
                        "LIMIT_NODES",
                        m,
                        &format!("document exceeds {} nodes", self.limits.max_nodes),
                    );
                    return;
                }
            }
            _ => {}
        }
        match ev {
            Event::DocumentStart => {
                self.docs += 1;
                if self.docs > 1 {
                    self.fail("YAML_MULTI_DOC", m, "multiple documents are not allowed");
                }
            }
            Event::Alias(_) => self.fail("YAML_ALIAS", m, "YAML aliases are not allowed"),
            Event::Scalar(s, style, anchor, tag) => {
                if anchor != 0 {
                    return self.fail("YAML_ANCHOR", m, "YAML anchors are not allowed");
                }
                if tag.is_some() {
                    return self.fail("YAML_TAG", m, "YAML tags are not allowed");
                }
                let key_pos = self.is_key_position();
                if !key_pos {
                    let p = self.child_ptr();
                    self.spans.insert(
                        p,
                        Span {
                            line: m.line(),
                            col: m.col() + 1,
                        },
                    );
                }
                let v = if key_pos {
                    Value::String(s)
                } else {
                    scalar(s, style)
                };
                self.push_value(v, m);
            }
            Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag)
                if anchor != 0 || tag.is_some() =>
            {
                self.fail("YAML_TAG", m, "YAML anchors/tags are not allowed");
            }
            Event::SequenceStart(..) => {
                if self.is_key_position() {
                    return self.fail("YAML_KEY", m, "mapping keys must be scalars");
                }
                if self.stack.len() >= self.limits.max_depth {
                    return self.fail(
                        "LIMIT_DEPTH",
                        m,
                        &format!("nesting deeper than {}", self.limits.max_depth),
                    );
                }
                let p = self.child_ptr();
                self.spans.insert(
                    p.clone(),
                    Span {
                        line: m.line(),
                        col: m.col() + 1,
                    },
                );
                self.stack.push(Frame::Seq(vec![], p));
            }
            Event::MappingStart(..) => {
                if self.is_key_position() {
                    return self.fail("YAML_KEY", m, "mapping keys must be scalars");
                }
                if self.stack.len() >= self.limits.max_depth {
                    return self.fail(
                        "LIMIT_DEPTH",
                        m,
                        &format!("nesting deeper than {}", self.limits.max_depth),
                    );
                }
                let p = self.child_ptr();
                self.spans.insert(
                    p.clone(),
                    Span {
                        line: m.line(),
                        col: m.col() + 1,
                    },
                );
                self.stack.push(Frame::Map(Map::new(), p, None));
            }
            Event::SequenceEnd => {
                if let Some(Frame::Seq(v, _)) = self.stack.pop() {
                    self.push_value(Value::Array(v), m);
                }
            }
            Event::MappingEnd => {
                if let Some(Frame::Map(v, _, _)) = self.stack.pop() {
                    self.push_value(Value::Object(v), m);
                }
            }
            _ => {}
        }
    }
}

/// Parse YAML or JSON text into a JSON value with spans.
pub fn parse(text: &str, limits: &Limits) -> Result<Parsed, Diagnostic> {
    if text.len() > limits.max_bytes {
        return Err(Diagnostic::error(
            "LIMIT_BYTES",
            "",
            format!(
                "document is {} bytes; limit is {}",
                text.len(),
                limits.max_bytes
            ),
        ));
    }
    let mut r = Recv {
        stack: vec![],
        root: None,
        spans: BTreeMap::new(),
        err: None,
        nodes: 0,
        docs: 0,
        limits: limits.clone(),
    };
    // Pull events one at a time instead of `Parser::load`: its loader recurses once per nesting
    // level, so deep block nesting (`- - - … x`) overflowed the stack and aborted the process
    // before the depth limit applied. The parser's own state machine is iterative. Stop at the
    // first limit or syntax error rather than scanning the rest of the document.
    let mut p = Parser::new_from_str(text);
    loop {
        match p.next_token() {
            Ok((ev, mark)) => {
                let end = ev == Event::StreamEnd;
                r.on_event(ev, mark);
                if end || r.err.is_some() {
                    break;
                }
            }
            Err(e) => {
                let mut d = Diagnostic::error("SYNTAX", "", e.to_string());
                d.span = Some(Span {
                    line: e.marker().line(),
                    col: e.marker().col() + 1,
                });
                return Err(d);
            }
        }
    }
    if let Some(e) = r.err {
        return Err(e);
    }
    Ok(Parsed {
        value: r.root.unwrap_or(Value::Null),
        spans: r.spans,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_yaml_with_spans_and_exact_numbers() {
        let p = parse(
            "a: 1.005\nb:\n  - x\n  - '007'\nc: 007\n",
            &Limits::default(),
        )
        .unwrap();
        assert_eq!(p.value["a"].to_string(), "1.005");
        assert_eq!(p.value["b"][1], Value::String("007".into()));
        assert_eq!(p.value["c"], Value::String("007".into()));
        assert_eq!(p.spans["/b/1"].line, 4);
    }
    #[test]
    fn rejects_unsafe_constructs() {
        let l = Limits::default();
        assert_eq!(
            parse("a: &x 1\nb: *x\n", &l).unwrap_err().code,
            "YAML_ANCHOR"
        );
        assert_eq!(
            parse("a: !!python/object 1\n", &l).unwrap_err().code,
            "YAML_TAG"
        );
        assert_eq!(
            parse("a: 1\na: 2\n", &l).unwrap_err().code,
            "YAML_DUPLICATE_KEY"
        );
        assert_eq!(
            parse("a: 1\n---\nb: 2\n", &l).unwrap_err().code,
            "YAML_MULTI_DOC"
        );
        let deep = "[".repeat(100) + &"]".repeat(100);
        assert_eq!(parse(&deep, &l).unwrap_err().code, "LIMIT_DEPTH");
        let big = format!("[{}]", vec!["1"; 5000].join(","));
        assert_eq!(parse(&big, &l).unwrap_err().code, "LIMIT_NODES");
    }
    #[test]
    fn parses_json() {
        let p = parse(r#"{"a": [1, 2.50, "s", null, true]}"#, &Limits::default()).unwrap();
        assert_eq!(p.value["a"][1].to_string(), "2.50");
    }
}
