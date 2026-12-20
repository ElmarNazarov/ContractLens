//! PostgreSQL / MySQL DDL subset (CL-FR-05). The text is tokenized and parsed declaratively;
//! nothing is ever executed. Only `CREATE TABLE` and `CREATE TYPE ... AS ENUM` contribute
//! shapes; every other statement is reported and ignored.
use crate::ImportOptions;
use contractlens_core::decimal::parse_decimal;
use contractlens_core::diag::{Diagnostic, Span};
use contractlens_core::schema::{Field, OpaqueConstraint, SchemaIr, SourceLoc, Ty};

#[derive(Debug, Clone, PartialEq)]
enum T {
    Id(String),
    Quoted(String),
    Str(String),
    Num(String),
    P(char),
}

fn lex(text: &str, max: usize) -> Result<Vec<(T, usize)>, Diagnostic> {
    let b: Vec<char> = text.chars().collect();
    let (mut i, mut line, mut out) = (0, 1, vec![]);
    while i < b.len() {
        let c = b[i];
        if c == '\n' {
            line += 1;
            i += 1;
        } else if c.is_whitespace() {
            i += 1;
        } else if c == '-' && i + 1 < b.len() && b[i + 1] == '-' || c == '#' {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if c == '/' && i + 1 < b.len() && b[i + 1] == '*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                if b[i] == '\n' {
                    line += 1;
                }
                i += 1;
            }
            i += 2;
        } else if c == '\'' {
            let mut s = String::new();
            i += 1;
            loop {
                if i >= b.len() {
                    return Err(Diagnostic::error("SQL_SYNTAX", "", "unterminated string"));
                }
                if b[i] == '\'' {
                    if i + 1 < b.len() && b[i + 1] == '\'' {
                        s.push('\'');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                s.push(b[i]);
                i += 1;
            }
            out.push((T::Str(s), line));
        } else if c == '"' || c == '`' {
            let q = c;
            let s0 = i + 1;
            i += 1;
            while i < b.len() && b[i] != q {
                i += 1;
            }
            out.push((T::Quoted(b[s0..i.min(b.len())].iter().collect()), line));
            i += 1;
        } else if c.is_ascii_digit() || (c == '-' && i + 1 < b.len() && b[i + 1].is_ascii_digit()) {
            let s0 = i;
            i += 1;
            while i < b.len() && (b[i].is_ascii_digit() || b[i] == '.') {
                i += 1;
            }
            out.push((T::Num(b[s0..i].iter().collect()), line));
        } else if c.is_alphanumeric() || c == '_' {
            let s0 = i;
            while i < b.len() && (b[i].is_alphanumeric() || b[i] == '_' || b[i] == '$') {
                i += 1;
            }
            out.push((T::Id(b[s0..i].iter().collect()), line));
        } else {
            out.push((T::P(c), line));
            i += 1;
        }
        if out.len() > max {
            return Err(Diagnostic::error(
                "LIMIT_NODES",
                "",
                "DDL exceeds token limit",
            ));
        }
    }
    Ok(out)
}

fn kw(t: &T, k: &str) -> bool {
    matches!(t, T::Id(s) if s.eq_ignore_ascii_case(k))
}

fn ident(t: &T) -> Option<String> {
    match t {
        T::Id(s) | T::Quoted(s) => Some(s.clone()),
        _ => None,
    }
}

/// Split tokens of a parenthesized list at top-level commas.
fn split_top(toks: &[(T, usize)]) -> Vec<Vec<(T, usize)>> {
    let mut out = vec![vec![]];
    let mut depth = 0;
    for t in toks {
        match t.0 {
            T::P('(') => depth += 1,
            T::P(')') => depth -= 1,
            T::P(',') if depth == 0 => {
                out.push(vec![]);
                continue;
            }
            _ => {}
        }
        out.last_mut().expect("non-empty").push(t.clone());
    }
    out.retain(|v| !v.is_empty());
    out
}

/// Tokens inside the parenthesized group starting at index `i` (which must be '('); returns (inner, index after ')').
fn group(toks: &[(T, usize)], i: usize) -> Option<(Vec<(T, usize)>, usize)> {
    if toks.get(i).map(|t| &t.0) != Some(&T::P('(')) {
        return None;
    }
    let mut depth = 0;
    for (j, t) in toks.iter().enumerate().skip(i) {
        match t.0 {
            T::P('(') => depth += 1,
            T::P(')') => {
                depth -= 1;
                if depth == 0 {
                    return Some((toks[i + 1..j].to_vec(), j + 1));
                }
            }
            _ => {}
        }
    }
    None
}

fn nums(inner: &[(T, usize)]) -> Vec<u32> {
    inner
        .iter()
        .filter_map(|t| {
            if let T::Num(n) = &t.0 {
                n.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

fn strs(inner: &[(T, usize)]) -> Vec<String> {
    inner
        .iter()
        .filter_map(|t| {
            if let T::Str(n) = &t.0 {
                Some(n.clone())
            } else {
                None
            }
        })
        .collect()
}

/// Parse a column type starting at token index i; returns (type, next index).
fn col_type(toks: &[(T, usize)], mut i: usize, enum_types: &[String]) -> (Ty, usize) {
    let Some(name) = toks.get(i).and_then(|t| ident(&t.0)) else {
        return (
            Ty::Opaque {
                reason: "missing type".into(),
            },
            i,
        );
    };
    let lname = name.to_ascii_lowercase();
    i += 1;
    let mut args: Option<Vec<(T, usize)>> = None;
    if let Some((g, j)) = group(toks, i) {
        args = Some(g);
        i = j;
    }
    let follows = |i: usize, words: &[&str]| {
        words
            .iter()
            .enumerate()
            .all(|(k, w)| toks.get(i + k).is_some_and(|t| kw(&t.0, w)))
    };
    let ty = match lname.as_str() {
        "smallint" | "int2" => Ty::Int {
            min: Some(i16::MIN as i64),
            max: Some(i16::MAX as i64),
        },
        "tinyint" => Ty::Int {
            min: Some(-128),
            max: Some(127),
        },
        "int" | "integer" | "int4" | "mediumint" => Ty::Int {
            min: Some(i32::MIN as i64),
            max: Some(i32::MAX as i64),
        },
        "bigint" | "int8" => Ty::int(),
        "serial" => Ty::Int {
            min: Some(1),
            max: Some(i32::MAX as i64),
        },
        "bigserial" => Ty::Int {
            min: Some(1),
            max: None,
        },
        "numeric" | "decimal" | "dec" => match args.as_ref().map(|a| nums(a)) {
            Some(n) if n.len() == 2 && n[0] <= 18 => Ty::Decimal {
                precision: n[0],
                scale: n[1],
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            Some(n) if n.len() == 1 && n[0] <= 18 => Ty::Decimal {
                precision: n[0],
                scale: 0,
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            _ => Ty::Opaque {
                reason: "numeric without precision/scale ≤ 18".into(),
            },
        },
        "real" | "float" | "float4" | "float8" | "double" => {
            if follows(i, &["precision"]) {
                i += 1;
            }
            Ty::Opaque {
                reason: "binary floating point column".into(),
            }
        }
        "varchar" | "nvarchar" | "char" | "nchar" | "character" | "text" | "citext" | "string" => {
            if follows(i, &["varying"]) {
                i += 1;
                if let Some((g, j)) = group(toks, i) {
                    args = Some(g);
                    i = j;
                }
            }
            Ty::String {
                min_len: 0,
                max_len: args.as_ref().and_then(|a| nums(a).first().copied()),
                pattern: None,
                format: None,
                charset: None,
            }
        }
        "boolean" | "bool" => Ty::Bool,
        "date" => Ty::Date,
        "timestamptz" => Ty::timestamp(),
        "timestamp" | "datetime" => {
            if follows(i, &["with", "time", "zone"]) {
                i += 3;
                Ty::timestamp()
            } else {
                if follows(i, &["without", "time", "zone"]) {
                    i += 3;
                }
                Ty::Opaque {
                    reason: "timestamp without time zone (local time is ambiguous)".into(),
                }
            }
        }
        "uuid" => Ty::Identifier {
            namespace: "uuid".into(),
            max_len: Some(36),
            pattern: None,
        },
        "enum" => {
            let mut v = args.as_ref().map(|a| strs(a)).unwrap_or_default();
            v.sort();
            v.dedup();
            Ty::Enum { values: v }
        }
        other if enum_types.iter().any(|e| e.eq_ignore_ascii_case(other)) => Ty::Ref {
            name: enum_types
                .iter()
                .find(|e| e.eq_ignore_ascii_case(other))
                .cloned()
                .unwrap_or_default(),
        },
        other => Ty::Opaque {
            reason: format!("SQL type {other} not modeled"),
        },
    };
    // Postgres arrays: type[]
    if toks.get(i).map(|t| &t.0) == Some(&T::P('['))
        && toks.get(i + 1).map(|t| &t.0) == Some(&T::P(']'))
    {
        return (
            Ty::Vector {
                item: Box::new(ty),
                min_len: 0,
                max_len: None,
                unique: false,
            },
            i + 2,
        );
    }
    (ty, i)
}

/// Source text of a token run (for retained constraints).
fn tokens_text(toks: &[(T, usize)]) -> String {
    toks.iter()
        .map(|t| match &t.0 {
            T::Id(x) | T::Quoted(x) | T::Num(x) => x.clone(),
            T::Str(x) => format!("'{x}'"),
            T::P(c) => c.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether the column item names a known column type after its first token. `KEY` and `INDEX`
/// are not reserved in PostgreSQL, so `key varchar(10)` is a column, `KEY idx (a)` an index.
fn starts_column(item: &[(T, usize)], enum_types: &[String]) -> bool {
    // MySQL index definitions: `KEY (cols)`, `KEY name (cols)`, `KEY name USING ...`. A
    // parenthesised list of column names after the optional name is an index even when the
    // name happens to be a type name (`KEY date (d)`); type arguments are numbers.
    let names_list =
        |at: usize| group(item, at).is_some_and(|(g, _)| g.iter().any(|t| ident(&t.0).is_some()));
    if item.get(1).is_some_and(|t| t.0 == T::P('('))
        || (item.get(1).is_some_and(|t| ident(&t.0).is_some())
            && (item.get(2).is_some_and(|t| t.0 == T::P('(')) && names_list(2)
                || item.get(2).is_some_and(|t| kw(&t.0, "using"))))
    {
        return false;
    }
    let (t, _) = col_type(item, 1, enum_types);
    !matches!(&t, Ty::Opaque { reason } if reason.starts_with("SQL type ") || reason == "missing type")
}

/// Column attributes that are modeled (or deliberately skipped) by the column parser.
fn modeled_attr(item: &[(T, usize)], j: usize) -> bool {
    let t = &item[j].0;
    (kw(t, "not") && item.get(j + 1).is_some_and(|n| kw(&n.0, "null")))
        || [
            "null",
            "primary",
            "check",
            "constraint",
            "default",
            "references",
            "unsigned",
            "zerofill",
            "comment",
        ]
        .iter()
        .any(|k| kw(t, k))
}

/// Column attributes that are recognized but not modeled; each starts its own retained entry.
const UNMODELED_ATTRS: &[&str] = &[
    "unique",
    "collate",
    "auto_increment",
    "autoincrement",
    "generated",
    "character",
    "charset",
    "on",
    "invisible",
    "visible",
];

/// Index after the run of tokens starting at `j` that ends before the next column attribute.
fn attr_run_end(item: &[(T, usize)], mut j: usize) -> usize {
    j += 1;
    while j < item.len()
        && !modeled_attr(item, j)
        && !UNMODELED_ATTRS.iter().any(|k| kw(&item[j].0, k))
    {
        j = group(item, j).map_or(j + 1, |(_, k)| k);
    }
    j
}

/// MySQL `UNSIGNED`: shift a signed integer range to `0 ..= 2*max+1`.
fn apply_unsigned(ty: &mut Ty) -> bool {
    match ty {
        Ty::Int {
            min: Some(lo),
            max: Some(hi),
        } if *lo < 0 => {
            let Some(top) = hi.checked_sub(*lo) else {
                return false;
            };
            *ty = Ty::Int {
                min: Some(0),
                max: Some(top),
            };
            true
        }
        Ty::Int { min, max: Some(_) } => {
            *min = Some(min.unwrap_or(0).max(0));
            true
        }
        Ty::Decimal { min, .. } => {
            if min
                .as_deref()
                .is_none_or(|m| crate::dec_cmp(m, "0") == Some(std::cmp::Ordering::Less))
            {
                *min = Some("0".into());
            }
            true
        }
        // e.g. BIGINT UNSIGNED: the range exceeds 64-bit signed integers.
        _ => false,
    }
}

/// Try to interpret a simple CHECK expression on one column. Returns (column, applied?)
fn apply_check(expr: &[(T, usize)], fields: &mut [Field]) -> bool {
    let col = expr.first().and_then(|t| ident(&t.0));
    let Some(col) = col else { return false };
    let Some(f) = fields
        .iter_mut()
        .find(|f| f.name.eq_ignore_ascii_case(&col))
    else {
        return false;
    };
    let rest = &expr[1..];
    // col IN ('a', 'b')
    if rest.first().is_some_and(|t| kw(&t.0, "in")) {
        if let Some((g, j)) = group(rest, 1)
            && j == rest.len()
        {
            let vs = strs(&g);
            if !vs.is_empty() && f.ty.is_stringy() {
                let mut vs = vs;
                vs.sort();
                vs.dedup();
                f.ty = Ty::Enum { values: vs };
                return true;
            }
        }
        return false;
    }
    // col BETWEEN a AND b
    if rest.len() == 4
        && kw(&rest[0].0, "between")
        && kw(&rest[2].0, "and")
        && let (T::Num(a), T::Num(b)) = (&rest[1].0, &rest[3].0)
    {
        return set_bound(f, a, ">=") && set_bound(f, b, "<=");
    }
    // col OP n
    let op: String = rest
        .iter()
        .take_while(|t| matches!(t.0, T::P('<' | '>' | '=')))
        .map(|t| if let T::P(c) = t.0 { c } else { ' ' })
        .collect();
    if !op.is_empty()
        && rest.len() == op.len() + 1
        && let T::Num(n) = &rest[op.len()].0
    {
        return set_bound(f, n, &op);
    }
    false
}

fn set_bound(f: &mut Field, n: &str, op: &str) -> bool {
    let Ok((u, s)) = parse_decimal(n) else {
        return false;
    };
    match &mut f.ty {
        Ty::Int { min, max } => {
            let Ok(v) = i64::try_from(u) else {
                return false;
            };
            if s != 0 {
                return false;
            }
            let (Some(above), Some(below)) = (v.checked_add(1), v.checked_sub(1)) else {
                return false;
            };
            match op {
                ">=" => *min = Some(min.map_or(v, |m| m.max(v))),
                ">" => *min = Some(min.map_or(above, |m| m.max(above))),
                "<=" => *max = Some(max.map_or(v, |m| m.min(v))),
                "<" => *max = Some(max.map_or(below, |m| m.min(below))),
                _ => return false,
            }
            true
        }
        // Several CHECKs on one column all hold: keep the tighter bound.
        Ty::Decimal { min, max, .. } => {
            let (slot, keep_new_if) = match op {
                ">=" => (min, std::cmp::Ordering::Greater),
                "<=" => (max, std::cmp::Ordering::Less),
                _ => return false,
            };
            let tighter = match slot.as_deref() {
                None => true,
                Some(old) => match crate::dec_cmp(n, old) {
                    Some(o) => o == keep_new_if,
                    None => return false,
                },
            };
            if tighter {
                *slot = Some(n.to_string());
            }
            true
        }
        _ => false,
    }
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let toks = lex(text, opts.limits.max_nodes * 20).map_err(|d| vec![d])?;
    let mut s = SchemaIr::new(
        name,
        "sql-ddl",
        "postgresql/mysql subset",
        digest.to_string(),
    );
    let stmts: Vec<Vec<(T, usize)>> = toks
        .split(|t| t.0 == T::P(';'))
        .map(|x| x.to_vec())
        .filter(|x| !x.is_empty())
        .collect();
    let mut enum_types: Vec<String> = vec![];
    // First pass: enum types.
    for st in &stmts {
        if st.len() > 5
            && kw(&st[0].0, "create")
            && kw(&st[1].0, "type")
            && kw(&st[3].0, "as")
            && kw(&st[4].0, "enum")
            && let (Some(n), Some((g, _))) = (ident(&st[2].0), group(st, 5))
        {
            let mut v = strs(&g);
            v.sort();
            v.dedup();
            enum_types.push(n.clone());
            s.entities.insert(n, Ty::Enum { values: v });
        }
    }
    for st in &stmts {
        let line = st[0].1;
        let is_create_table =
            kw(&st[0].0, "create") && st.iter().take(4).any(|t| kw(&t.0, "table"));
        if !is_create_table {
            // Statements that add constraints after CREATE TABLE are not applied to the shape;
            // they are retained so that they never vanish.
            let alter = kw(&st[0].0, "alter") && st.get(1).is_some_and(|t| kw(&t.0, "table"));
            let unique_index = kw(&st[0].0, "create")
                && st.get(1).is_some_and(|t| kw(&t.0, "unique"))
                && st.get(2).is_some_and(|t| kw(&t.0, "index"));
            if alter || unique_index {
                let target = if alter {
                    st.iter()
                        .skip(2)
                        .find(|t| !kw(&t.0, "if") && !kw(&t.0, "exists") && !kw(&t.0, "only"))
                } else {
                    st.iter()
                        .position(|t| kw(&t.0, "on"))
                        .and_then(|k| st.get(k + 1))
                };
                s.unsupported.push(OpaqueConstraint {
                    path: target.and_then(|t| ident(&t.0)).unwrap_or_default(),
                    keyword: if alter {
                        "ALTER TABLE".into()
                    } else {
                        "CREATE UNIQUE INDEX".into()
                    },
                    value: serde_json::Value::String(tokens_text(st)),
                    reason: "constraints added after CREATE TABLE are not modeled".into(),
                });
            }
            if !(kw(&st[0].0, "create") && st.get(1).is_some_and(|t| kw(&t.0, "type"))) {
                let first = ident(&st[0].0).unwrap_or_default().to_uppercase();
                let mut d = Diagnostic::warning(
                    "SQL_STATEMENT_IGNORED",
                    "",
                    format!("{first} statement ignored; DDL is parsed, never executed"),
                );
                d.span = Some(Span { line, col: 1 });
                s.diagnostics.push(d);
            }
            continue;
        }
        let mut i = st.iter().position(|t| kw(&t.0, "table")).unwrap_or(0) + 1;
        if st.get(i).is_some_and(|t| kw(&t.0, "if")) {
            i += 3;
        }
        let Some(mut tname) = st.get(i).and_then(|t| ident(&t.0)) else {
            return Err(vec![Diagnostic::error(
                "SQL_SYNTAX",
                "",
                "CREATE TABLE without a name",
            )]);
        };
        i += 1;
        while st.get(i).map(|t| &t.0) == Some(&T::P('.')) {
            tname = st.get(i + 1).and_then(|t| ident(&t.0)).unwrap_or(tname);
            i += 2;
        }
        let Some((body, _)) = group(st, i) else {
            return Err(vec![Diagnostic::error(
                "SQL_SYNTAX",
                "",
                format!("CREATE TABLE {tname} without column list"),
            )]);
        };
        let mut fields: Vec<Field> = vec![];
        let mut checks: Vec<(Vec<(T, usize)>, String)> = vec![];
        let mut pk: Vec<String> = vec![];
        for item in split_top(&body) {
            let head = &item[0].0;
            if kw(head, "constraint")
                || kw(head, "primary")
                || kw(head, "unique")
                || kw(head, "check")
                || kw(head, "foreign")
                || ((kw(head, "key")
                    || kw(head, "index")
                    || kw(head, "fulltext")
                    || kw(head, "spatial"))
                    && !starts_column(&item, &enum_types))
            {
                let start = if kw(head, "constraint") { 2 } else { 0 };
                if item.get(start).is_some_and(|t| kw(&t.0, "primary")) {
                    if let Some(pos) = item.iter().position(|t| t.0 == T::P('('))
                        && let Some((g, _)) = group(&item, pos)
                    {
                        pk.extend(g.iter().filter_map(|t| ident(&t.0)));
                    }
                } else if item.get(start).is_some_and(|t| kw(&t.0, "check")) {
                    if let Some((g, _)) = group(&item, start + 1) {
                        checks.push((g, tname.to_string()));
                    }
                } else {
                    s.unsupported.push(OpaqueConstraint {
                        path: tname.clone(),
                        keyword: "table constraint".into(),
                        value: serde_json::Value::String(
                            item.iter()
                                .filter_map(|t| ident(&t.0))
                                .collect::<Vec<_>>()
                                .join(" "),
                        ),
                        reason: "table constraint not modeled".into(),
                    });
                }
                continue;
            }
            let Some(cname) = ident(head) else { continue };
            let (ty, mut j) = col_type(&item, 1, &enum_types);
            let mut nullable = true;
            let mut f = Field::new(&cname, ty, true, true);
            f.source = Some(SourceLoc {
                pointer: format!("{tname}.{cname}"),
                line: Some(item[0].1),
            });
            let col_path = format!("{tname}.{cname}");
            let retain = |s: &mut SchemaIr, keyword: &str, value: String, reason: &str| {
                s.unsupported.push(OpaqueConstraint {
                    path: col_path.clone(),
                    keyword: keyword.into(),
                    value: if value.is_empty() {
                        serde_json::Value::Null
                    } else {
                        serde_json::Value::String(value)
                    },
                    reason: reason.into(),
                })
            };
            while j < item.len() {
                let t = &item[j].0;
                if kw(t, "not") && item.get(j + 1).is_some_and(|t| kw(&t.0, "null")) {
                    nullable = false;
                    j += 2;
                } else if kw(t, "null") {
                    j += 1;
                } else if kw(t, "constraint") {
                    // Named column constraint: the constraint itself follows the name.
                    j += 2;
                } else if kw(t, "primary") {
                    nullable = false;
                    f.annotations.identity = true;
                    j += 2;
                } else if kw(t, "check") {
                    if let Some((g, k)) = group(&item, j + 1) {
                        checks.push((g, col_path.clone()));
                        j = k;
                    } else {
                        j += 1;
                    }
                } else if kw(t, "default") {
                    let end = attr_run_end(&item, j);
                    retain(
                        &mut s,
                        "DEFAULT",
                        String::new(),
                        "database defaults are never applied implicitly",
                    );
                    j = end;
                } else if kw(t, "references") {
                    let end = attr_run_end(&item, j);
                    retain(
                        &mut s,
                        "REFERENCES",
                        String::new(),
                        "foreign keys are not modeled",
                    );
                    j = end;
                } else if kw(t, "unsigned") || kw(t, "zerofill") {
                    if !apply_unsigned(&mut f.ty) {
                        retain(
                            &mut s,
                            "UNSIGNED",
                            String::new(),
                            "unsigned range of this column type is not modeled",
                        );
                    }
                    j += 1;
                } else if kw(t, "comment") {
                    // Documentation only.
                    j += 2;
                } else {
                    let end = attr_run_end(&item, j);
                    retain(
                        &mut s,
                        &ident(t)
                            .unwrap_or_else(|| tokens_text(&item[j..j + 1]))
                            .to_uppercase(),
                        tokens_text(&item[j..end]),
                        "column attribute not modeled",
                    );
                    j = end;
                }
            }
            f.nullable = nullable;
            fields.push(f);
        }
        for p in &pk {
            if let Some(f) = fields.iter_mut().find(|f| f.name.eq_ignore_ascii_case(p)) {
                f.nullable = false;
                f.annotations.identity = true;
            }
        }
        for (c, path) in checks {
            if !apply_check(&c, &mut fields) {
                s.unsupported.push(OpaqueConstraint {
                    path,
                    keyword: "CHECK".into(),
                    value: serde_json::Value::String(tokens_text(&c)),
                    reason: "CHECK expression outside the modeled forms (IN list, comparisons with constants, BETWEEN)".into(),
                });
            }
        }
        s.entities.insert(
            tname,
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
            "no CREATE TABLE statements found",
        )]);
    }
    Ok(crate::finish(s))
}
