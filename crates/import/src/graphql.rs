//! GraphQL SDL typed objects/enums (CL-FR-04). Object, input and enum types are modeled, and
//! `extend type|input|enum` definitions are merged into them. Input fields that are nullable or
//! have a default value may be omitted (not required); output fields are always present.
//! A union of object types is a tagged union whose discriminator is `__typename` (the field a
//! client selects to tell the members apart) with the member type names as tags. Interfaces,
//! `Float` and unknown custom scalars are retained as opaque.
//! Recursive object references are flagged (no implicit unrolling).
use crate::ImportOptions;
use contractlens_core::diag::Diagnostic;
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty, UnionCase};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Punct(char),
    Str,
}

struct Lexer {
    toks: Vec<(Tok, usize)>,
}

fn lex(text: &str, max_tokens: usize) -> Result<Lexer, Diagnostic> {
    let b: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut line = 1;
    let mut toks = vec![];
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() || c == ',' || c == '\u{feff}' {
            i += 1;
        } else if c == '#' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '"' {
            let block = i + 2 < b.len() && b[i + 1] == '"' && b[i + 2] == '"';
            if block {
                i += 3;
                while i + 2 < b.len() && !(b[i] == '"' && b[i + 1] == '"' && b[i + 2] == '"') {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    i += 1;
                }
                i += 3;
            } else {
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            toks.push((Tok::Str, line));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            toks.push((Tok::Name(b[s..i].iter().collect()), line));
        } else if c == '.' && i + 2 < b.len() && b[i + 1] == '.' && b[i + 2] == '.' {
            toks.push((Tok::Punct('.'), line));
            i += 3;
        } else if "{}[]()!:=@|&$".contains(c) || c == '-' || c.is_ascii_digit() {
            toks.push((Tok::Punct(c), line));
            i += 1;
        } else {
            let mut d =
                Diagnostic::error("GRAPHQL_SYNTAX", "", format!("unexpected character '{c}'"));
            d.span = Some(contractlens_core::diag::Span { line, col: 1 });
            return Err(d);
        }
        if toks.len() > max_tokens {
            return Err(Diagnostic::error(
                "LIMIT_NODES",
                "",
                "SDL exceeds token limit",
            ));
        }
    }
    Ok(Lexer { toks })
}

struct P {
    t: Vec<(Tok, usize)>,
    i: usize,
}

impl P {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i).map(|x| &x.0)
    }
    fn line(&self) -> usize {
        self.t
            .get(self.i)
            .or(self.t.last())
            .map(|x| x.1)
            .unwrap_or(0)
    }
    fn err(&self, m: &str) -> Diagnostic {
        let mut d = Diagnostic::error("GRAPHQL_SYNTAX", "", m);
        d.span = Some(contractlens_core::diag::Span {
            line: self.line(),
            col: 1,
        });
        d
    }
    fn name(&mut self) -> Result<String, Diagnostic> {
        match self.t.get(self.i).cloned() {
            Some((Tok::Name(n), _)) => {
                self.i += 1;
                Ok(n)
            }
            _ => Err(self.err("expected a name")),
        }
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(&Tok::Punct(c)) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, c: char) -> Result<(), Diagnostic> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(self.err(&format!("expected '{c}'")))
        }
    }
    fn skip_desc(&mut self) {
        while self.peek() == Some(&Tok::Str) {
            self.i += 1;
        }
    }
    /// Skip a balanced group starting at the current opening char.
    fn skip_group(&mut self, open: char, close: char) -> Result<(), Diagnostic> {
        if !self.eat(open) {
            return Ok(());
        }
        let mut depth = 1;
        while depth > 0 {
            match self.peek() {
                None => return Err(self.err("unbalanced brackets")),
                Some(Tok::Punct(c)) if *c == open => depth += 1,
                Some(Tok::Punct(c)) if *c == close => depth -= 1,
                _ => {}
            }
            self.i += 1;
        }
        Ok(())
    }
    fn directives(&mut self) -> Result<Vec<String>, Diagnostic> {
        let mut v = vec![];
        while self.eat('@') {
            v.push(self.name()?);
            self.skip_group('(', ')')?;
        }
        Ok(v)
    }
}

#[derive(Debug)]
enum TRef {
    Named(String, bool),
    List(Box<TRef>, bool),
}

fn type_ref(p: &mut P) -> Result<TRef, Diagnostic> {
    let t = if p.eat('[') {
        let inner = type_ref(p)?;
        p.expect(']')?;
        TRef::List(Box::new(inner), false)
    } else {
        TRef::Named(p.name()?, false)
    };
    let nn = p.eat('!');
    Ok(match t {
        TRef::Named(n, _) => TRef::Named(n, nn),
        TRef::List(i, _) => TRef::List(i, nn),
    })
}

fn non_null(t: &TRef) -> bool {
    match t {
        TRef::Named(_, n) | TRef::List(_, n) => *n,
    }
}

fn to_ty(t: &TRef, enums: &[String], objects: &[String], scalars: &[String]) -> Ty {
    match t {
        TRef::List(inner, _) => {
            if !non_null(inner) {
                return Ty::Opaque {
                    reason: "list with nullable items".into(),
                };
            }
            Ty::Vector {
                item: Box::new(to_ty(inner, enums, objects, scalars)),
                min_len: 0,
                max_len: None,
                unique: false,
            }
        }
        TRef::Named(n, _) => match n.as_str() {
            "Int" => Ty::Int {
                min: Some(i32::MIN as i64),
                max: Some(i32::MAX as i64),
            },
            "String" => Ty::string(),
            "Boolean" => Ty::Bool,
            "ID" => Ty::Identifier {
                namespace: "graphql".into(),
                max_len: None,
                pattern: None,
            },
            "Float" => Ty::Opaque {
                reason: "GraphQL Float is binary floating point".into(),
            },
            "DateTime" | "Timestamp" => Ty::timestamp(),
            "Date" => Ty::Date,
            other if enums.iter().any(|e| e == other) || objects.iter().any(|e| e == other) => {
                Ty::Ref { name: other.into() }
            }
            other if scalars.iter().any(|e| e == other) => Ty::Opaque {
                reason: format!("custom scalar {other} without declared semantics"),
            },
            other => Ty::Opaque {
                reason: format!("unknown type {other}"),
            },
        },
    }
}

/// One field of an object or input type: (name, type, line, has a default value).
type FieldDef = (String, TRef, usize, bool);

/// Parse `[implements A & B] [@dirs] [{ fields }]` after an object/input/interface name.
fn type_body(p: &mut P, s: &mut SchemaIr, n: &str) -> Result<Vec<FieldDef>, Diagnostic> {
    if p.peek() == Some(&Tok::Name("implements".into())) {
        p.i += 1;
        p.eat('&');
        p.name()?;
        while p.eat('&') {
            p.name()?;
        }
    }
    p.directives()?;
    let mut fields = vec![];
    if p.eat('{') {
        while !p.eat('}') {
            if p.peek().is_none() {
                return Err(p.err("unterminated type body"));
            }
            p.skip_desc();
            let fl = p.line();
            let fname = p.name()?;
            p.skip_group('(', ')')?;
            p.expect(':')?;
            let t = type_ref(p)?;
            let has_default = p.eat('=');
            if has_default {
                // input default value: skip one value token or group
                if !p
                    .peek()
                    .is_some_and(|t| matches!(t, Tok::Punct('[') | Tok::Punct('{')))
                {
                    p.i += 1;
                } else if p.peek() == Some(&Tok::Punct('[')) {
                    p.skip_group('[', ']')?;
                } else {
                    p.skip_group('{', '}')?;
                }
            }
            let dirs = p.directives()?;
            for d in dirs {
                if d != "deprecated" {
                    s.unsupported.push(OpaqueConstraint {
                        path: format!("{n}.{fname}"),
                        keyword: format!("@{d}"),
                        value: serde_json::Value::Null,
                        reason: "directive not modeled".into(),
                    });
                }
            }
            fields.push((fname, t, fl, has_default));
        }
    }
    Ok(fields)
}

/// Parse `[@dirs] { VALUE ... }` after an enum name (the body is optional in an extension).
fn enum_body(p: &mut P, extension: bool) -> Result<Vec<String>, Diagnostic> {
    p.directives()?;
    let mut vals = vec![];
    if extension && p.peek() != Some(&Tok::Punct('{')) {
        return Ok(vals);
    }
    p.expect('{')?;
    while !p.eat('}') {
        if p.peek().is_none() {
            return Err(p.err("unterminated enum"));
        }
        p.skip_desc();
        vals.push(p.name()?);
        p.directives()?;
    }
    Ok(vals)
}

/// Parse `[@dirs] [= A | B]` after a union name.
fn union_body(p: &mut P) -> Result<Vec<String>, Diagnostic> {
    p.directives()?;
    let mut members = vec![];
    if p.eat('=') {
        p.eat('|');
        members.push(p.name()?);
        while p.eat('|') {
            members.push(p.name()?);
        }
    }
    Ok(members)
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let lx = lex(text, opts.limits.max_nodes * 20).map_err(|d| vec![d])?;
    let mut p = P { t: lx.toks, i: 0 };
    let mut s = SchemaIr::new(name, "graphql", "October2021", digest.to_string());
    struct Obj {
        name: String,
        fields: Vec<FieldDef>,
        input: bool,
    }
    let mut objs: Vec<Obj> = vec![];
    let mut enums: Vec<(String, Vec<String>)> = vec![];
    let mut scalars: Vec<String> = vec![];
    // `extend type|input|enum` definitions, merged into their base once everything is parsed.
    let mut ext_objs: Vec<(String, Vec<FieldDef>, usize)> = vec![];
    let mut ext_enums: Vec<(String, Vec<String>, usize)> = vec![];
    let mut unions: Vec<(String, Vec<String>)> = vec![];
    let mut ext_unions: Vec<(String, Vec<String>, usize)> = vec![];
    while p.peek().is_some() {
        p.skip_desc();
        let line = p.line();
        let kw = p.name().map_err(|d| vec![d])?;
        match kw.as_str() {
            "type" | "input" | "interface" => {
                let n = p.name().map_err(|d| vec![d])?;
                let fields = type_body(&mut p, &mut s, &n).map_err(|d| vec![d])?;
                if kw == "interface" {
                    s.entities.insert(
                        n.clone(),
                        Ty::Opaque {
                            reason: "interface types are not in the certified subset".into(),
                        },
                    );
                } else {
                    objs.push(Obj {
                        name: n,
                        fields,
                        input: kw == "input",
                    });
                }
            }
            "extend" if matches!(p.peek(), Some(Tok::Name(k)) if ["type", "input", "enum", "union"].contains(&k.as_str())) =>
            {
                let sub = p.name().map_err(|d| vec![d])?;
                let n = p.name().map_err(|d| vec![d])?;
                if sub == "enum" {
                    let vals = enum_body(&mut p, true).map_err(|d| vec![d])?;
                    ext_enums.push((n, vals, line));
                } else if sub == "union" {
                    let members = union_body(&mut p).map_err(|d| vec![d])?;
                    ext_unions.push((n, members, line));
                } else {
                    let fields = type_body(&mut p, &mut s, &n).map_err(|d| vec![d])?;
                    ext_objs.push((n, fields, line));
                }
            }
            "enum" => {
                let n = p.name().map_err(|d| vec![d])?;
                let mut vals = enum_body(&mut p, false).map_err(|d| vec![d])?;
                vals.sort();
                enums.push((n, vals));
            }
            "scalar" => {
                scalars.push(p.name().map_err(|d| vec![d])?);
                p.directives().map_err(|d| vec![d])?;
            }
            "union" => {
                let n = p.name().map_err(|d| vec![d])?;
                let members = union_body(&mut p).map_err(|d| vec![d])?;
                unions.push((n, members));
            }
            "schema" | "extend" | "directive" => {
                // Not part of the data shape (schema/directive definitions, or extensions of
                // interfaces and scalars, which are opaque anyway). Skip to the end of
                // the definition.
                s.diagnostics.push(Diagnostic::info(
                    "GRAPHQL_SKIPPED",
                    "",
                    format!("'{kw}' definition ignored (not a data shape)"),
                ));
                while let Some(t) = p.peek() {
                    if matches!(t, Tok::Punct('{')) {
                        p.skip_group('{', '}').map_err(|d| vec![d])?;
                        break;
                    }
                    if matches!(t, Tok::Name(n) if ["type", "input", "enum", "scalar", "union", "interface", "schema", "directive", "extend"].contains(&n.as_str()))
                        && kw == "directive"
                    {
                        break;
                    }
                    p.i += 1;
                }
            }
            other => return Err(vec![p.err(&format!("unsupported definition '{other}'"))]),
        }
    }
    // Merge extensions. An extension without a base definition is retained as unsupported.
    let orphan = |s: &mut SchemaIr, n: &str, line: usize| {
        s.unsupported.push(OpaqueConstraint {
            path: n.to_string(),
            keyword: "extend".into(),
            value: serde_json::Value::Null,
            reason: "extension of an undeclared or non-modeled type".into(),
        });
        let mut d = Diagnostic::warning(
            "GRAPHQL_EXTENSION_UNRESOLVED",
            n,
            format!("extension of '{n}' has no matching object, input, enum or union definition"),
        );
        d.span = Some(contractlens_core::diag::Span { line, col: 1 });
        s.diagnostics.push(d);
    };
    for (n, fields, line) in ext_objs {
        match objs.iter_mut().find(|o| o.name == n) {
            Some(o) => o.fields.extend(fields),
            None => orphan(&mut s, &n, line),
        }
    }
    for (n, vals, line) in ext_enums {
        match enums.iter_mut().find(|e| e.0 == n) {
            Some(e) => {
                e.1.extend(vals);
                e.1.sort();
                e.1.dedup();
            }
            None => orphan(&mut s, &n, line),
        }
    }
    for (n, members, line) in ext_unions {
        match unions.iter_mut().find(|u| u.0 == n) {
            Some(u) => u.1.extend(members),
            None => orphan(&mut s, &n, line),
        }
    }
    let enum_names: Vec<String> = enums.iter().map(|e| e.0.clone()).collect();
    let mut obj_names: Vec<String> = objs.iter().map(|o| o.name.clone()).collect();
    for (n, mut members) in unions {
        members.sort();
        members.dedup();
        let is_object = |m: &String| objs.iter().any(|o| &o.name == m && !o.input);
        let ty = if !members.is_empty() && members.iter().all(is_object) {
            Ty::TaggedUnion {
                discriminator: "__typename".into(),
                cases: members
                    .into_iter()
                    .map(|m| UnionCase {
                        ty: Ty::Ref { name: m.clone() },
                        tag: m,
                    })
                    .collect(),
            }
        } else {
            s.diagnostics.push(Diagnostic::warning(
                "UNION_NOT_TAGGED",
                n.clone(),
                "union is kept opaque: not every member is an object type of this document",
            ));
            Ty::Opaque {
                reason: "union with members that are not modeled object types".into(),
            }
        };
        obj_names.push(n.clone());
        s.entities.insert(n, ty);
    }
    for (n, v) in enums {
        s.entities.insert(n, Ty::Enum { values: v });
    }
    for o in objs {
        let fields = o
            .fields
            .iter()
            .map(|(fname, t, line, has_default)| {
                // Output fields are always present in a response. An input field may be
                // omitted by the client when it is nullable or has a default value.
                let required = !o.input || (non_null(t) && !has_default);
                let mut f = Field::new(
                    fname,
                    to_ty(t, &enum_names, &obj_names, &scalars),
                    required,
                    !non_null(t),
                );
                f.source = Some(SourceLoc {
                    pointer: format!("{}.{}", o.name, fname),
                    line: Some(*line),
                });
                f
            })
            .collect();
        s.entities.insert(
            o.name,
            Ty::Record {
                fields,
                closed: true,
            },
        );
    }
    if s.entities.is_empty() {
        return Err(vec![Diagnostic::error(
            "SCHEMA_EMPTY",
            "",
            "no GraphQL types found",
        )]);
    }
    Ok(crate::finish(s))
}
