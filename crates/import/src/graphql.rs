//! GraphQL SDL typed objects/enums (CL-FR-04). Object, input and enum types are modeled, and
//! `extend type|input|enum|scalar|union` definitions are merged into them. Input fields that are
//! nullable or have a default value may be omitted (not required); output fields are always
//! present. A union of object types is a tagged union whose discriminator is `__typename` (the
//! field a client selects to tell the members apart) with the member type names as tags.
//! Interfaces, `Float` and custom scalars are retained as opaque; a custom scalar becomes
//! `Timestamp` or `Date` only when it is declared with `@specifiedBy` pointing to the GraphQL
//! Scalars date-time or local-date specification (never because of its name).
//! Recursive object references are flagged (no implicit unrolling). A list whose elements may be
//! null has nullable items; it stays opaque when the element type is opaque or recursive.
//!
//! Directives: `@deprecated` is modeled (field/enum value deprecation). The Apollo Federation
//! directives in [`NON_VALUE_DIRECTIVES`] describe ownership, keys and query planning, never the
//! values of a payload, and are ignored. Every other directive on a field, type, enum, enum
//! value or scalar (e.g. `@oneOf`) is retained as an unsupported constraint with its location.
//! `schema` and `directive` definitions and extensions of interfaces, unions and the schema are
//! not data shapes: they are skipped with an info note.
use crate::ImportOptions;
use contractlens_core::diag::{Diagnostic, Span};
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty, UnionCase};

/// Directives that do not restrict the values of a payload (Apollo Federation 2 structure:
/// entity keys, field ownership, query planning, tagging, schema linking). `@inaccessible` and
/// the authorization directives are deliberately not listed: they can remove fields or null
/// them out in responses, so they stay retained.
pub const NON_VALUE_DIRECTIVES: &[&str] = &[
    "key",
    "shareable",
    "external",
    "provides",
    "requires",
    "extends",
    "tag",
    "link",
    "composeDirective",
    "interfaceObject",
    "override",
];

/// `@specifiedBy` URLs of scalars whose values are RFC 3339 date-times with offset.
const DATE_TIME_SPECS: &[&str] = &["https://scalars.graphql.org/andimarek/date-time"];
/// `@specifiedBy` URLs of scalars whose values are ISO `YYYY-MM-DD` dates.
const DATE_SPECS: &[&str] = &["https://scalars.graphql.org/andimarek/local-date"];

const DEFINITION_KEYWORDS: &[&str] = &[
    "type",
    "input",
    "enum",
    "scalar",
    "union",
    "interface",
    "schema",
    "directive",
    "extend",
];

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Name(String),
    Punct(char),
    Str(String),
    Num(String),
}

fn syntax(line: usize, m: impl Into<String>) -> Diagnostic {
    let mut d = Diagnostic::error("GRAPHQL_SYNTAX", "", m);
    d.span = Some(Span { line, col: 1 });
    d
}

fn lex(text: &str, max_tokens: usize) -> Result<Vec<(Tok, usize)>, Diagnostic> {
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
            let start_line = line;
            let block = i + 2 < b.len() && b[i + 1] == '"' && b[i + 2] == '"';
            let mut s = String::new();
            if block {
                i += 3;
                while i + 2 < b.len() && !(b[i] == '"' && b[i + 1] == '"' && b[i + 2] == '"') {
                    if b[i] == '\n' {
                        line += 1;
                    }
                    s.push(b[i]);
                    i += 1;
                }
                i += 3;
            } else {
                i += 1;
                while i < b.len() && b[i] != '"' {
                    if b[i] == '\n' {
                        return Err(syntax(line, "unterminated string"));
                    }
                    if b[i] == '\\' && i + 1 < b.len() {
                        i += 1;
                        match b[i] {
                            'n' => s.push('\n'),
                            't' => s.push('\t'),
                            'r' => s.push('\r'),
                            'b' => s.push('\u{8}'),
                            'f' => s.push('\u{c}'),
                            'u' => {
                                let hex: String = b[i + 1..(i + 5).min(b.len())].iter().collect();
                                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                    Some(ch) if hex.len() == 4 => {
                                        s.push(ch);
                                        i += 4;
                                    }
                                    _ => return Err(syntax(line, "invalid unicode escape")),
                                }
                            }
                            other => s.push(other),
                        }
                    } else {
                        s.push(b[i]);
                    }
                    i += 1;
                }
                i += 1;
            }
            toks.push((Tok::Str(s), start_line));
        } else if c.is_ascii_alphabetic() || c == '_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == '_') {
                i += 1;
            }
            toks.push((Tok::Name(b[s..i].iter().collect()), line));
        } else if c.is_ascii_digit()
            || (c == '-' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit()))
        {
            // IntValue / FloatValue: -?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?
            let s = i;
            if c == '-' {
                i += 1;
            }
            let digits = |i: &mut usize| {
                let st = *i;
                while *i < b.len() && b[*i].is_ascii_digit() {
                    *i += 1;
                }
                *i - st
            };
            digits(&mut i);
            if i < b.len() && b[i] == '.' {
                i += 1;
                if digits(&mut i) == 0 {
                    return Err(syntax(line, "malformed number"));
                }
            }
            if i < b.len() && (b[i] == 'e' || b[i] == 'E') {
                i += 1;
                if i < b.len() && (b[i] == '+' || b[i] == '-') {
                    i += 1;
                }
                if digits(&mut i) == 0 {
                    return Err(syntax(line, "malformed number"));
                }
            }
            if i < b.len() && (b[i].is_ascii_alphabetic() || b[i] == '_' || b[i] == '.') {
                return Err(syntax(line, "malformed number"));
            }
            toks.push((Tok::Num(b[s..i].iter().collect()), line));
        } else if c == '.' && i + 2 < b.len() && b[i + 1] == '.' && b[i + 2] == '.' {
            toks.push((Tok::Punct('.'), line));
            i += 3;
        } else if "{}[]()!:=@|&$".contains(c) || c == '-' {
            toks.push((Tok::Punct(c), line));
            i += 1;
        } else {
            return Err(syntax(line, format!("unexpected character '{c}'")));
        }
        if toks.len() > max_tokens {
            return Err(Diagnostic::error(
                "LIMIT_NODES",
                "",
                "SDL exceeds token limit",
            ));
        }
    }
    Ok(toks)
}

/// A directive application: its name and, for `@specifiedBy`, the `url` argument.
#[derive(Debug, Clone)]
struct Dir {
    name: String,
    url: Option<String>,
}

struct P {
    t: Vec<(Tok, usize)>,
    i: usize,
    max_depth: usize,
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
        syntax(self.line(), m)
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
        while matches!(self.peek(), Some(Tok::Str(_))) {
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
    /// Skip one value: a scalar token, `$var`, a list or an object.
    fn skip_value(&mut self) -> Result<(), Diagnostic> {
        match self.peek() {
            Some(Tok::Punct('[')) => self.skip_group('[', ']'),
            Some(Tok::Punct('{')) => self.skip_group('{', '}'),
            Some(Tok::Punct('$')) => {
                self.i += 1;
                self.name().map(|_| ())
            }
            Some(Tok::Str(_) | Tok::Num(_) | Tok::Name(_)) => {
                self.i += 1;
                Ok(())
            }
            _ => Err(self.err("expected a value")),
        }
    }
    fn directives(&mut self) -> Result<Vec<Dir>, Diagnostic> {
        let mut v = vec![];
        while self.eat('@') {
            let name = self.name()?;
            let mut url = None;
            if self.eat('(') {
                while !self.eat(')') {
                    let arg = self.name()?;
                    self.expect(':')?;
                    if arg == "url"
                        && let Some(Tok::Str(s)) = self.peek()
                    {
                        url = Some(s.clone());
                    }
                    self.skip_value()?;
                }
            }
            v.push(Dir { name, url });
        }
        Ok(v)
    }
    /// Skip the rest of a non-data definition: stop after its body or at the next top-level
    /// definition keyword; argument lists and lists are skipped as a whole.
    fn skip_definition(&mut self) -> Result<(), Diagnostic> {
        while let Some(t) = self.peek() {
            match t {
                Tok::Punct('{') => return self.skip_group('{', '}'),
                Tok::Punct('(') => self.skip_group('(', ')')?,
                Tok::Punct('[') => self.skip_group('[', ']')?,
                Tok::Name(n) if DEFINITION_KEYWORDS.contains(&n.as_str()) => return Ok(()),
                _ => self.i += 1,
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
enum TRef {
    Named(String, bool),
    List(Box<TRef>, bool),
}

/// Parse a type reference. List nesting is bounded by the depth limit (CL-NFR-02); parsing is
/// iterative so a hostile `[[[[...` cannot exhaust the stack.
fn type_ref(p: &mut P) -> Result<TRef, Diagnostic> {
    let mut opens = 0usize;
    while p.eat('[') {
        opens += 1;
        if opens > p.max_depth {
            let mut d = Diagnostic::error(
                "LIMIT_DEPTH",
                "",
                format!("list type nesting exceeds the depth limit {}", p.max_depth),
            );
            d.span = Some(Span {
                line: p.line(),
                col: 1,
            });
            return Err(d);
        }
    }
    let mut t = TRef::Named(p.name()?, p.eat('!'));
    for _ in 0..opens {
        p.expect(']')?;
        t = TRef::List(Box::new(t), p.eat('!'));
    }
    Ok(t)
}

fn non_null(t: &TRef) -> bool {
    match t {
        TRef::Named(_, n) | TRef::List(_, n) => *n,
    }
}

/// Reason of a list with nullable elements whose element type is not modeled.
const NULLABLE_ITEMS: &str = "list with nullable items";

/// Declared custom scalars: name and `@specifiedBy` URL.
type Scalars = Vec<(String, Option<String>)>;

fn to_ty(t: &TRef, enums: &[String], objects: &[String], scalars: &Scalars) -> Ty {
    match t {
        TRef::List(inner, _) => {
            let mut item = to_ty(inner, enums, objects, scalars);
            if !non_null(inner) {
                if matches!(item, Ty::Opaque { .. }) {
                    return Ty::Opaque {
                        reason: NULLABLE_ITEMS.into(),
                    };
                }
                item = Ty::Nullable { of: Box::new(item) };
            }
            Ty::Vector {
                item: Box::new(item),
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
            other if enums.iter().any(|e| e == other) || objects.iter().any(|e| e == other) => {
                Ty::Ref { name: other.into() }
            }
            other => match scalars.iter().find(|(s, _)| s == other) {
                Some((_, Some(url))) if DATE_TIME_SPECS.contains(&url.trim_end_matches('/')) => {
                    Ty::timestamp()
                }
                Some((_, Some(url))) if DATE_SPECS.contains(&url.trim_end_matches('/')) => Ty::Date,
                Some(_) => Ty::Opaque {
                    reason: format!("custom scalar {other} without declared semantics"),
                },
                None => Ty::Opaque {
                    reason: format!("unknown type {other}"),
                },
            },
        },
    }
}

/// One field of an object or input type.
struct FieldDef {
    name: String,
    ty: TRef,
    line: usize,
    has_default: bool,
    deprecated: bool,
}

/// Record the directives of `path` that are neither modeled nor known not to restrict values.
/// Returns whether `@deprecated` was among them.
fn retain_dirs(s: &mut SchemaIr, path: &str, dirs: &[Dir], what: &str) -> bool {
    let mut deprecated = false;
    for d in dirs {
        if d.name == "deprecated" {
            deprecated = true;
        } else if !NON_VALUE_DIRECTIVES.contains(&d.name.as_str()) {
            s.unsupported.push(OpaqueConstraint {
                path: path.to_string(),
                keyword: format!("@{}", d.name),
                value: serde_json::Value::Null,
                reason: format!("{what} directive not modeled"),
            });
        }
    }
    deprecated
}

/// Parse `[implements A & B] [@dirs] [{ fields }]` after an object/input/interface name.
/// Type-level directives are retained unless `opaque` (the type is not modeled anyway).
fn type_body(
    p: &mut P,
    s: &mut SchemaIr,
    n: &str,
    opaque: bool,
) -> Result<Vec<FieldDef>, Diagnostic> {
    if p.peek() == Some(&Tok::Name("implements".into())) {
        p.i += 1;
        p.eat('&');
        p.name()?;
        while p.eat('&') {
            p.name()?;
        }
    }
    let dirs = p.directives()?;
    if !opaque {
        retain_dirs(s, n, &dirs, "type-level");
    }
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
                p.skip_value()?;
            }
            let dirs = p.directives()?;
            let deprecated = if opaque {
                false
            } else {
                retain_dirs(s, &format!("{n}.{fname}"), &dirs, "field")
            };
            fields.push(FieldDef {
                name: fname,
                ty: t,
                line: fl,
                has_default,
                deprecated,
            });
        }
    }
    Ok(fields)
}

/// Parse `[@dirs] { VALUE ... }` after an enum name (the body is optional in an extension).
/// Returns the values and the deprecated ones.
fn enum_body(
    p: &mut P,
    s: &mut SchemaIr,
    n: &str,
    extension: bool,
) -> Result<(Vec<String>, Vec<String>), Diagnostic> {
    let dirs = p.directives()?;
    retain_dirs(s, n, &dirs, "enum-level");
    let mut vals = vec![];
    let mut deprecated = vec![];
    if extension && p.peek() != Some(&Tok::Punct('{')) {
        return Ok((vals, deprecated));
    }
    p.expect('{')?;
    while !p.eat('}') {
        if p.peek().is_none() {
            return Err(p.err("unterminated enum"));
        }
        p.skip_desc();
        let v = p.name()?;
        let dirs = p.directives()?;
        if retain_dirs(s, &format!("{n}.{v}"), &dirs, "enum value") {
            deprecated.push(v.clone());
        }
        vals.push(v);
    }
    Ok((vals, deprecated))
}

/// Record the `@specifiedBy` URL of a scalar declaration or extension and retain its other
/// directives.
fn scalar_dirs(s: &mut SchemaIr, n: &str, dirs: &[Dir]) -> Option<String> {
    let mut url = None;
    let rest: Vec<Dir> = dirs
        .iter()
        .filter(|d| {
            if d.name == "specifiedBy" {
                url = d.url.clone();
                false
            } else {
                true
            }
        })
        .cloned()
        .collect();
    retain_dirs(s, n, &rest, "scalar");
    url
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
    let toks = lex(text, opts.limits.max_nodes * 20).map_err(|d| vec![d])?;
    let mut p = P {
        t: toks,
        i: 0,
        max_depth: opts.limits.max_depth,
    };
    let mut s = SchemaIr::new(name, "graphql", "October2021", digest.to_string());
    struct Obj {
        name: String,
        fields: Vec<FieldDef>,
        input: bool,
    }
    let mut objs: Vec<Obj> = vec![];
    let mut enums: Vec<(String, Vec<String>, Vec<String>)> = vec![];
    let mut scalars: Scalars = vec![];
    // `extend type|input|enum|scalar` definitions, merged into their base once everything is
    // parsed.
    let mut ext_objs: Vec<(String, Vec<FieldDef>, usize)> = vec![];
    let mut ext_enums: Vec<(String, Vec<String>, Vec<String>, usize)> = vec![];
    let mut ext_scalars: Vec<(String, Option<String>, usize)> = vec![];
    let skipped = |s: &mut SchemaIr, what: &str, line: usize| {
        let mut d = Diagnostic::info(
            "GRAPHQL_SKIPPED",
            "",
            format!("'{what}' definition ignored (not a data shape)"),
        );
        d.span = Some(Span { line, col: 1 });
        s.diagnostics.push(d);
    };
    let mut unions: Vec<(String, Vec<String>)> = vec![];
    let mut ext_unions: Vec<(String, Vec<String>, usize)> = vec![];
    while p.peek().is_some() {
        p.skip_desc();
        if p.peek().is_none() {
            break;
        }
        let line = p.line();
        let kw = p.name().map_err(|d| vec![d])?;
        match kw.as_str() {
            "type" | "input" | "interface" => {
                let n = p.name().map_err(|d| vec![d])?;
                let fields =
                    type_body(&mut p, &mut s, &n, kw == "interface").map_err(|d| vec![d])?;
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
            "extend" if matches!(p.peek(), Some(Tok::Name(k)) if ["type", "input", "enum", "scalar", "union"].contains(&k.as_str())) =>
            {
                let sub = p.name().map_err(|d| vec![d])?;
                let n = p.name().map_err(|d| vec![d])?;
                match sub.as_str() {
                    "enum" => {
                        let (vals, dep) =
                            enum_body(&mut p, &mut s, &n, true).map_err(|d| vec![d])?;
                        ext_enums.push((n, vals, dep, line));
                    }
                    "scalar" => {
                        let dirs = p.directives().map_err(|d| vec![d])?;
                        let url = scalar_dirs(&mut s, &n, &dirs);
                        ext_scalars.push((n, url, line));
                    }
                    "union" => {
                        let members = union_body(&mut p).map_err(|d| vec![d])?;
                        ext_unions.push((n, members, line));
                    }
                    _ => {
                        let fields = type_body(&mut p, &mut s, &n, false).map_err(|d| vec![d])?;
                        ext_objs.push((n, fields, line));
                    }
                }
            }
            "enum" => {
                let n = p.name().map_err(|d| vec![d])?;
                let (mut vals, dep) = enum_body(&mut p, &mut s, &n, false).map_err(|d| vec![d])?;
                vals.sort();
                enums.push((n, vals, dep));
            }
            "scalar" => {
                let n = p.name().map_err(|d| vec![d])?;
                let dirs = p.directives().map_err(|d| vec![d])?;
                let url = scalar_dirs(&mut s, &n, &dirs);
                scalars.push((n, url));
            }
            "union" => {
                let n = p.name().map_err(|d| vec![d])?;
                let members = union_body(&mut p).map_err(|d| vec![d])?;
                unions.push((n, members));
            }
            "extend" => {
                // Extensions of the schema, interfaces and unions (not data shapes, or opaque
                // anyway).
                let sub = match p.peek() {
                    Some(Tok::Name(k)) => k.clone(),
                    _ => String::new(),
                };
                if !sub.is_empty() {
                    p.i += 1;
                }
                skipped(&mut s, &format!("extend {sub}"), line);
                p.skip_definition().map_err(|d| vec![d])?;
            }
            "schema" | "directive" => {
                skipped(&mut s, &kw, line);
                p.skip_definition().map_err(|d| vec![d])?;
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
            format!(
                "extension of '{n}' has no matching object, input, enum, scalar or union definition"
            ),
        );
        d.span = Some(Span { line, col: 1 });
        s.diagnostics.push(d);
    };
    for (n, fields, line) in ext_objs {
        match objs.iter_mut().find(|o| o.name == n) {
            Some(o) => o.fields.extend(fields),
            None => orphan(&mut s, &n, line),
        }
    }
    for (n, vals, dep, line) in ext_enums {
        match enums.iter_mut().find(|e| e.0 == n) {
            Some(e) => {
                e.1.extend(vals);
                e.1.sort();
                e.1.dedup();
                e.2.extend(dep);
            }
            None => orphan(&mut s, &n, line),
        }
    }
    for (n, url, line) in ext_scalars {
        match scalars.iter_mut().find(|x| x.0 == n) {
            Some(x) => {
                if url.is_some() {
                    x.1 = url;
                }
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
    for (n, v, mut dep) in enums {
        if !dep.is_empty() {
            dep.sort();
            dep.dedup();
            s.deprecated_values.insert(n.clone(), dep);
        }
        s.entities.insert(n, Ty::Enum { values: v });
    }
    for o in objs {
        let fields = o
            .fields
            .iter()
            .map(|fd| {
                // Output fields are always present in a response. An input field may be
                // omitted by the client when it is nullable or has a default value.
                let required = !o.input || (non_null(&fd.ty) && !fd.has_default);
                let mut f = Field::new(
                    &fd.name,
                    to_ty(&fd.ty, &enum_names, &obj_names, &scalars),
                    required,
                    !non_null(&fd.ty),
                );
                f.deprecated = fd.deprecated;
                f.source = Some(SourceLoc {
                    pointer: format!("{}.{}", o.name, fd.name),
                    line: Some(fd.line),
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
    crate::keep_unreadable_lists_opaque(&mut s, NULLABLE_ITEMS);
    Ok(s)
}
