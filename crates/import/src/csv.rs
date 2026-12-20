//! Typed CSV profiles (CL-FR-06). The header declares types: `id:id,amount:decimal(12,2),qty:int?`
//! (`?` = nullable via empty cell). Untyped headers are only accepted with explicit inference,
//! and inferred types are reported as a hypothesis. Culture-dependent numbers (decimal comma)
//! are never guessed.
use crate::ImportOptions;
use contractlens_core::diag::Diagnostic;
use contractlens_core::schema::{Field, SchemaIr, SourceLoc, Ty};

pub fn split_line(line: &str, delim: char) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut q = false;
    let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        if q {
            if c == '"' {
                if it.peek() == Some(&'"') {
                    cur.push('"');
                    it.next();
                } else {
                    q = false;
                }
            } else {
                cur.push(c);
            }
        } else if c == '"' {
            q = true;
        } else if c == delim {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out
}

/// Header cells may contain the delimiter inside type arguments, e.g. `decimal(12,2)`.
fn split_header(line: &str, delim: char) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut depth = 0;
    for c in line.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if c == delim && depth == 0 {
            out.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    out.push(cur);
    out.into_iter()
        .map(|s| s.trim().trim_matches('"').to_string())
        .collect()
}

pub fn parse_type(t: &str) -> Result<Ty, String> {
    let t = t.trim();
    let lower = t.to_ascii_lowercase();
    Ok(match lower.as_str() {
        "string" | "text" => Ty::string(),
        "int" | "integer" => Ty::int(),
        "bool" | "boolean" => Ty::Bool,
        "date" => Ty::Date,
        "timestamp" | "datetime" => Ty::timestamp(),
        "id" | "identifier" => Ty::Identifier {
            namespace: "csv".into(),
            max_len: None,
            pattern: None,
        },
        _ => {
            if let Some(args) = lower
                .strip_prefix("decimal(")
                .and_then(|x| x.strip_suffix(')'))
            {
                let p: Vec<u32> = args
                    .split(',')
                    .filter_map(|x| x.trim().parse().ok())
                    .collect();
                if p.len() != 2 || p[0] > 18 || p[1] > p[0] {
                    return Err(format!("invalid decimal type '{t}'"));
                }
                Ty::Decimal {
                    precision: p[0],
                    scale: p[1],
                    min: None,
                    max: None,
                    max_fraction_digits: None,
                }
            } else if let Some(args) = t.strip_prefix("enum(").and_then(|x| x.strip_suffix(')')) {
                let mut v: Vec<String> = args
                    .split('|')
                    .map(|x| x.trim().to_string())
                    .filter(|x| !x.is_empty())
                    .collect();
                v.sort();
                v.dedup();
                Ty::Enum { values: v }
            } else {
                return Err(format!("unknown column type '{t}'"));
            }
        }
    })
}

fn infer(values: &[&str]) -> (Ty, bool, Option<String>) {
    let non_empty: Vec<&str> = values.iter().copied().filter(|v| !v.is_empty()).collect();
    let nullable = non_empty.len() != values.len();
    if non_empty.is_empty() {
        return (
            Ty::Opaque {
                reason: "no sample values".into(),
            },
            true,
            None,
        );
    }
    let is_int = |v: &str| {
        let d = v.strip_prefix('-').unwrap_or(v);
        !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
    };
    if non_empty
        .iter()
        .any(|v| v.len() > 1 && v.starts_with('0') && is_int(v))
    {
        return (
            Ty::string(),
            nullable,
            Some("leading zeros: kept as string identifier".into()),
        );
    }
    if non_empty.iter().all(|v| is_int(v)) {
        return (Ty::int(), nullable, None);
    }
    if non_empty.iter().all(|v| {
        let parts: Vec<&str> = v.split(',').collect();
        parts.len() == 2 && is_int(parts[0]) && parts[1].bytes().all(|b| b.is_ascii_digit())
    }) {
        return (
            Ty::Opaque {
                reason: "decimal comma or thousands separator: culture unknown".into(),
            },
            nullable,
            Some("culture-dependent number".into()),
        );
    }
    if non_empty
        .iter()
        .all(|v| contractlens_core::decimal::parse_decimal(v).is_ok() && !v.contains(['e', 'E']))
    {
        let scale = non_empty
            .iter()
            .map(|v| v.split('.').nth(1).map(|f| f.len()).unwrap_or(0))
            .max()
            .unwrap_or(0) as u32;
        return (
            Ty::Decimal {
                precision: 18,
                scale: scale.min(18),
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            nullable,
            None,
        );
    }
    if non_empty.iter().all(|v| *v == "true" || *v == "false") {
        return (Ty::Bool, nullable, None);
    }
    if non_empty
        .iter()
        .all(|v| contractlens_core::schema::parse_date(v).is_some())
    {
        return (Ty::Date, nullable, None);
    }
    if non_empty
        .iter()
        .all(|v| contractlens_core::schema::parse_timestamp(v).is_some())
    {
        return (Ty::timestamp(), nullable, None);
    }
    (Ty::string(), nullable, None)
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let Some(header) = lines.next() else {
        return Err(vec![Diagnostic::error("SCHEMA_EMPTY", "", "empty CSV")]);
    };
    // Count delimiters outside type arguments such as `decimal(12,2)`.
    let top_level = |d: char| {
        let mut depth = 0i32;
        header
            .chars()
            .filter(|&c| {
                match c {
                    '(' => depth += 1,
                    ')' => depth -= 1,
                    _ => {}
                }
                c == d && depth == 0
            })
            .count()
    };
    let delim = if top_level(';') > top_level(',') {
        ';'
    } else {
        ','
    };
    let cols = split_header(header.trim_start_matches('\u{feff}'), delim);
    if cols.len() > opts.limits.max_nodes {
        return Err(vec![Diagnostic::error(
            "LIMIT_NODES",
            "",
            "too many columns",
        )]);
    }
    let rows: Vec<Vec<String>> = lines.take(10_000).map(|l| split_line(l, delim)).collect();
    let mut s = SchemaIr::new(name, "csv", "typed-header-v1", digest.to_string());
    let typed = cols.iter().all(|c| c.contains(':'));
    if !typed && !opts.csv_infer {
        return Err(vec![Diagnostic::error(
            "CSV_UNTYPED",
            "/header",
            "CSV header has no declared types (name:type); enable inference explicitly to get a type hypothesis",
        )]);
    }
    let mut fields = vec![];
    let mut errs = vec![];
    for (i, c) in cols.iter().enumerate() {
        let ptr = format!("/header/{i}");
        let (fname, ty, nullable) = if typed {
            let (n, t) = c.split_once(':').unwrap_or((c, ""));
            let (t, nul) = match t.strip_suffix('?') {
                Some(x) => (x, true),
                None => (t, false),
            };
            match parse_type(t) {
                Ok(ty) => (n.trim().to_string(), ty, nul),
                Err(m) => {
                    errs.push(Diagnostic::error("CSV_TYPE", ptr, m));
                    continue;
                }
            }
        } else {
            let vals: Vec<&str> = rows
                .iter()
                .map(|r| r.get(i).map(|x| x.as_str()).unwrap_or(""))
                .collect();
            let (ty, nul, note) = infer(&vals);
            let mut msg = format!(
                "type of column '{c}' inferred from {} sample rows; this is a hypothesis to review",
                rows.len()
            );
            if let Some(n) = note {
                msg.push_str(&format!(" ({n})"));
            }
            s.diagnostics
                .push(Diagnostic::warning("CSV_INFERRED_HYPOTHESIS", &ptr, msg));
            (c.trim().to_string(), ty, nul)
        };
        let mut f = Field::new(&fname, ty, true, nullable);
        f.source = Some(SourceLoc {
            pointer: ptr,
            line: Some(1),
        });
        fields.push(f);
    }
    // Duplicate names (also differing only in case) cannot be represented as distinct keys.
    for (i, f) in fields.iter().enumerate() {
        if let Some(g) = fields[..i]
            .iter()
            .find(|g| g.name.eq_ignore_ascii_case(&f.name))
        {
            errs.push(Diagnostic::error(
                "CSV_DUPLICATE_COLUMN",
                f.source
                    .as_ref()
                    .map(|l| l.pointer.clone())
                    .unwrap_or_default(),
                format!("column '{}' duplicates column '{}'", f.name, g.name),
            ));
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    for (ri, r) in rows.iter().enumerate() {
        if r.len() != fields.len() {
            s.diagnostics.push(Diagnostic::warning(
                "CSV_ROW_WIDTH",
                format!("/rows/{}", ri + 2),
                format!("row has {} cells, header has {}", r.len(), fields.len()),
            ));
        }
    }
    s.entities.insert(
        "Row".into(),
        Ty::Record {
            fields,
            closed: true,
        },
    );
    s.root = Some("Row".into());
    Ok(s)
}

/// Convert a CSV row (strings) into a JSON object shaped by the declared row type, so it can
/// be fed to the runtime. Empty cells become null; numbers stay exact text.
pub fn row_to_json(row: &[String], ty: &Ty) -> Result<serde_json::Value, String> {
    let Ty::Record { fields, .. } = ty else {
        return Err("row type must be a record".into());
    };
    let mut m = serde_json::Map::new();
    for (i, f) in fields.iter().enumerate() {
        let cell = row.get(i).map(|s| s.as_str()).unwrap_or("");
        let v = if cell.is_empty() {
            serde_json::Value::Null
        } else {
            match &f.ty {
                Ty::Int { .. } | Ty::Decimal { .. } => serde_json::Value::Number(
                    cell.parse()
                        .map_err(|_| format!("column {}: '{cell}' is not a number", f.name))?,
                ),
                Ty::Bool => serde_json::Value::Bool(cell == "true"),
                _ => serde_json::Value::String(cell.to_string()),
            }
        };
        m.insert(f.name.clone(), v);
    }
    Ok(serde_json::Value::Object(m))
}
