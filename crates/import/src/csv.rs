//! Typed CSV profiles (CL-FR-06). The header declares types: `id:id,amount:decimal(12,2),qty:int?`
//! (`?` = nullable via empty cell). Untyped headers are only accepted with explicit inference,
//! and inferred types are reported as a hypothesis; a header that types only some columns is
//! rejected. Culture-dependent numbers and dates (decimal comma, `DD.MM.YYYY`) are never
//! guessed: sample rows of a typed header are checked against the declared types and every
//! mismatch is reported (`CSV_SAMPLE_TYPE`, `CSV_CULTURE`). Rows follow RFC 4180 (quoted fields
//! may contain the delimiter, doubled quotes and line breaks).
use crate::ImportOptions;
use contractlens_core::diag::{Diagnostic, Span};
use contractlens_core::schema::{Field, SchemaIr, SourceLoc, Ty};

/// At most this many sample rows are read.
const MAX_SAMPLE_ROWS: usize = 10_000;
/// At most this many per-cell sample diagnostics are reported (then one summary).
const MAX_SAMPLE_DIAGNOSTICS: usize = 50;

/// Split one line into cells (no embedded line breaks; see [`records`] for whole documents).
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

/// Split CSV text into records (RFC 4180): a quoted field may contain the delimiter, doubled
/// quotes and CR/LF line breaks. Returns each record with the 1-based line it starts on
/// (`first_line` is the line of the first byte of `text`). Blank lines are skipped.
pub fn records(
    text: &str,
    delim: char,
    first_line: usize,
    max: usize,
) -> Vec<(usize, Vec<String>)> {
    let mut out = vec![];
    let mut rec: Vec<String> = vec![];
    let mut cur = String::new();
    let mut q = false;
    let mut line = first_line;
    let mut start = first_line;
    let mut it = text.chars().peekable();
    fn push(
        out: &mut Vec<(usize, Vec<String>)>,
        rec: &mut Vec<String>,
        cur: &mut String,
        start: usize,
    ) {
        rec.push(std::mem::take(cur));
        let blank = rec.len() == 1 && rec[0].trim().is_empty();
        if !blank {
            out.push((start, std::mem::take(rec)));
        } else {
            rec.clear();
        }
    }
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
                if c == '\n' {
                    line += 1;
                }
                cur.push(c);
            }
        } else if c == '"' {
            q = true;
        } else if c == delim {
            rec.push(std::mem::take(&mut cur));
        } else if c == '\r' && it.peek() == Some(&'\n') {
            // CRLF: the LF ends the record.
        } else if c == '\n' {
            push(&mut out, &mut rec, &mut cur, start);
            line += 1;
            start = line;
            if out.len() >= max {
                return out;
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() || !rec.is_empty() {
        push(&mut out, &mut rec, &mut cur, start);
    }
    out.truncate(max);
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

fn is_int(v: &str) -> bool {
    let d = v.strip_prefix('-').unwrap_or(v);
    !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit())
}

/// `-?digits(.digits)?`: the only number syntax accepted in cells (no exponent, no sign `+`,
/// no grouping), parsed exactly.
fn plain_decimal(v: &str) -> Option<(i128, u32)> {
    let d = v.strip_prefix('-').unwrap_or(v);
    let (ip, fp) = d.split_once('.').unwrap_or((d, ""));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits(ip) || (d.contains('.') && !digits(fp)) {
        return None;
    }
    contractlens_core::decimal::parse_decimal(v).ok()
}

/// A number written with a decimal comma or grouping separators (`1,50`, `1.234,5`, `1 000`).
fn culture_number(v: &str) -> bool {
    let d = v.strip_prefix('-').unwrap_or(v);
    let has_digit = d.bytes().any(|b| b.is_ascii_digit());
    has_digit
        && d.contains([',', '\u{a0}', ' ', '\''])
        && d.chars()
            .all(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | ' ' | '\u{a0}' | '\''))
}

/// A date in a culture-specific order (`31.12.2024`, `12/31/2024`, `31-12-2024`).
fn culture_date(v: &str) -> bool {
    let parts: Vec<&str> = v.split(['.', '/', '-']).collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
        && parts[2].len() == 4
        && parts[0].len() <= 2
        && parts[1].len() <= 2
}

/// Check one cell against a declared column type: `Err((code, message))` on a mismatch.
fn check_cell(cell: &str, ty: &Ty, nullable: bool) -> Result<(), (&'static str, String)> {
    let bad = |m: String| Err(("CSV_SAMPLE_TYPE", m));
    if cell.is_empty() {
        // An empty cell is null in a nullable column, the empty string in a string column.
        return if nullable || (matches!(ty, Ty::String { .. }) && ty.check_string("").is_ok()) {
            Ok(())
        } else {
            bad("empty cell in a non-nullable column (declare it with `?`)".into())
        };
    }
    match ty {
        Ty::Int { .. } => {
            if is_int(cell) && cell.parse::<i64>().is_ok() {
                Ok(())
            } else if culture_number(cell) {
                Err((
                    "CSV_CULTURE",
                    format!("'{cell}' uses a culture-specific number format"),
                ))
            } else {
                bad(format!("'{cell}' is not a 64-bit integer"))
            }
        }
        Ty::Decimal { scale, .. } => match plain_decimal(cell) {
            Some((u, s)) => {
                if s > *scale {
                    return bad(format!("'{cell}' has more than {scale} fraction digits"));
                }
                let units = contractlens_core::decimal::rescale_exact(u, s, *scale)
                    .ok_or(("CSV_SAMPLE_TYPE", format!("'{cell}' is out of range")))?;
                ty.check_decimal_units(units)
                    .map_err(|m| ("CSV_SAMPLE_TYPE", m))
            }
            None if culture_number(cell) => Err((
                "CSV_CULTURE",
                format!("'{cell}' uses a decimal comma or grouping separators (culture unknown)"),
            )),
            None => bad(format!("'{cell}' is not an exact decimal")),
        },
        Ty::Bool => {
            if cell == "true" || cell == "false" {
                Ok(())
            } else {
                bad(format!("'{cell}' is not a boolean (true/false)"))
            }
        }
        Ty::Date | Ty::Timestamp { .. } => match ty.check_string(cell) {
            Ok(()) => Ok(()),
            Err(_) if culture_date(cell.split([' ', 'T']).next().unwrap_or(cell)) => Err((
                "CSV_CULTURE",
                format!("'{cell}' uses a culture-specific date format (ISO 8601 required)"),
            )),
            Err(m) => bad(format!("'{cell}': {m}")),
        },
        other => other.check_string(cell).map_err(|m| ("CSV_SAMPLE_TYPE", m)),
    }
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
        return (
            Ty::int(),
            nullable,
            Some("integer limited to the 64-bit range".into()),
        );
    }
    if non_empty.iter().all(|v| culture_number(v)) {
        return (
            Ty::Opaque {
                reason: "decimal comma or thousands separator: culture unknown".into(),
            },
            nullable,
            Some("culture-dependent number".into()),
        );
    }
    if non_empty.iter().all(|v| plain_decimal(v).is_some()) {
        let scale = non_empty
            .iter()
            .map(|v| v.split('.').nth(1).map(|f| f.len()).unwrap_or(0))
            .max()
            .unwrap_or(0) as u32;
        let scale = scale.min(18);
        return (
            Ty::Decimal {
                precision: 18,
                scale,
                min: None,
                max: None,
                max_fraction_digits: None,
            },
            nullable,
            Some(format!(
                "precision defaulted to 18 digits: |x| < 10^{}",
                18 - scale
            )),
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
    if non_empty.iter().all(|v| culture_date(v)) {
        return (
            Ty::Opaque {
                reason: "culture-specific date format: day/month order unknown".into(),
            },
            nullable,
            Some("culture-dependent date".into()),
        );
    }
    (Ty::string(), nullable, None)
}

pub fn import(
    name: &str,
    text: &str,
    digest: &str,
    opts: &ImportOptions,
) -> Result<SchemaIr, Vec<Diagnostic>> {
    // The header is the first non-blank line; it never contains line breaks.
    let mut offset = 0usize;
    let mut header_line = 0usize;
    let mut header = None;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        offset += l.len();
        if !l.trim().is_empty() {
            header = Some(l.trim_end_matches(['\r', '\n']));
            header_line = i + 1;
            break;
        }
    }
    let Some(header) = header else {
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
    let rows = records(&text[offset..], delim, header_line + 1, MAX_SAMPLE_ROWS);
    let mut s = SchemaIr::new(name, "csv", "typed-header-v1", digest.to_string());
    let typed_count = cols.iter().filter(|c| c.contains(':')).count();
    let typed = typed_count == cols.len();
    if typed_count > 0 && !typed {
        return Err(vec![Diagnostic::error(
            "CSV_PARTIAL_TYPES",
            "/header",
            format!(
                "{typed_count} of {} header columns declare a type (name:type); declare a type for every column",
                cols.len()
            ),
        )]);
    }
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
                Ok(ty) => {
                    if matches!(
                        ty,
                        Ty::Int {
                            min: None,
                            max: None
                        }
                    ) {
                        s.diagnostics.push(Diagnostic::warning(
                            "SCHEMA_NUMERIC_NARROWED",
                            &ptr,
                            format!(
                                "column '{}' is an integer without bounds; it is limited to the 64-bit range",
                                n.trim()
                            ),
                        ));
                    }
                    (n.trim().to_string(), ty, nul)
                }
                Err(m) => {
                    errs.push(Diagnostic::error("CSV_TYPE", ptr, m));
                    continue;
                }
            }
        } else {
            let vals: Vec<&str> = rows
                .iter()
                .map(|r| r.1.get(i).map(|x| x.as_str()).unwrap_or(""))
                .collect();
            let (ty, nul, note) = infer(&vals);
            let mut msg = format!(
                "type of column '{c}' inferred from {} sample rows; this is a hypothesis to review",
                rows.len()
            );
            if let Some(n) = &note {
                msg.push_str(&format!(" ({n})"));
            }
            s.diagnostics
                .push(Diagnostic::warning("CSV_INFERRED_HYPOTHESIS", &ptr, msg));
            if matches!(ty, Ty::Decimal { .. }) {
                s.diagnostics.push(Diagnostic::warning(
                    "DECIMAL_PRECISION_DEFAULT",
                    &ptr,
                    format!(
                        "column '{c}': {}",
                        note.as_deref()
                            .unwrap_or("precision defaulted to 18 digits")
                    ),
                ));
            }
            if matches!(ty, Ty::Int { .. }) {
                s.diagnostics.push(Diagnostic::warning(
                    "SCHEMA_NUMERIC_NARROWED",
                    &ptr,
                    format!("column '{c}' is inferred as an integer limited to the 64-bit range"),
                ));
            }
            (c.trim().to_string(), ty, nul)
        };
        let mut f = Field::new(&fname, ty, true, nullable);
        f.source = Some(SourceLoc {
            pointer: ptr,
            line: Some(header_line),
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
    let mut sample_diags = 0usize;
    let mut suppressed = 0usize;
    for (line, r) in &rows {
        let at = |d: &mut Diagnostic| {
            d.span = Some(Span {
                line: *line,
                col: 1,
            })
        };
        if r.len() != fields.len() {
            let mut d = Diagnostic::warning(
                "CSV_ROW_WIDTH",
                format!("/rows/{line}"),
                format!("row has {} cells, header has {}", r.len(), fields.len()),
            );
            at(&mut d);
            s.diagnostics.push(d);
        }
        if !typed {
            continue;
        }
        for (ci, (f, cell)) in fields.iter().zip(r.iter()).enumerate() {
            if let Err((code, msg)) = check_cell(cell, &f.ty, f.nullable) {
                if sample_diags >= MAX_SAMPLE_DIAGNOSTICS {
                    suppressed += 1;
                    continue;
                }
                sample_diags += 1;
                let mut d = Diagnostic::warning(
                    code,
                    format!("/rows/{line}/{ci}"),
                    format!(
                        "sample value of column '{}' does not match its declared type: {msg}",
                        f.name
                    ),
                );
                at(&mut d);
                s.diagnostics.push(d);
            }
        }
    }
    if suppressed > 0 {
        s.diagnostics.push(Diagnostic::warning(
            "CSV_SAMPLE_TYPE",
            "/rows",
            format!("{suppressed} further sample cells do not match their declared types"),
        ));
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
/// be fed to the runtime. Every cell is checked strictly against its column type: numbers stay
/// exact text, booleans are `true`/`false` only, and an empty (or missing) cell becomes null
/// only in a nullable column; anything else is an error naming the column.
pub fn row_to_json(row: &[String], ty: &Ty) -> Result<serde_json::Value, String> {
    let Ty::Record { fields, .. } = ty else {
        return Err("row type must be a record".into());
    };
    if row.len() > fields.len() {
        return Err(format!(
            "row has {} cells, the row type has {} columns",
            row.len(),
            fields.len()
        ));
    }
    let mut m = serde_json::Map::new();
    for (i, f) in fields.iter().enumerate() {
        let Some(cell) = row.get(i).map(|s| s.as_str()) else {
            return Err(format!("column {}: missing cell", f.name));
        };
        check_cell(cell, &f.ty, f.nullable).map_err(|(_, m)| format!("column {}: {m}", f.name))?;
        let v = if cell.is_empty() && f.nullable {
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
