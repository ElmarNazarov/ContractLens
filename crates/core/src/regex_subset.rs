//! Certified regular-expression subset (CL-FR-07, spec 7.1 "String(max_len, charset / supported
//! regex subset)", spec 8.2 "certified regex subset").
//!
//! IR patterns (`Ty::String.pattern`, `Ty::Identifier.pattern`) and charsets are written in
//! ECMA-262 pattern syntax (the dialect of JSON Schema and OpenAPI, with the `u` flag that
//! JSON Schema 2020-12 section 6.4 asks for), restricted to the subset below, and always match
//! the **whole** string. They are translated into the Rust `regex` dialect with the ECMA
//! meaning of every construct; nothing is guessed:
//!
//! * `\d` = `[0-9]`, `\w` = `[0-9A-Za-z_]` and `\b`/`\B` are ASCII (ECMA), never Unicode;
//! * `\s` is the ECMA WhiteSpace and LineTerminator set (it contains U+FEFF and not U+0085,
//!   unlike Unicode `White_Space`);
//! * `.` is any code point except the line terminators `\n`, `\r`, U+2028 and U+2029;
//! * `^` and `$` are input anchors (no multiline flag).
//!
//! Supported: literals, the syntax-character escapes, `\t \n \v \f \r`, `\xHH`, `\uHHHH` and
//! `\u{H...}` (no surrogates), `\d \D \w \W \s \S`, `.`, bracket classes with ranges and class
//! escapes, `^ $ \b \B`, groups `(...)`, `(?:...)` and `(?<name>...)`, alternation and the
//! quantifiers `* + ? {n} {n,} {n,m}` (bounds at most [`MAX_REPEAT`]) with their lazy forms.
//! Everything else is outside the subset and rejected with a reason: backreferences,
//! lookahead/lookbehind, Unicode property escapes, `\cX`, `\0`, `[\b]`, flags and modifiers,
//! empty classes `[]`/`[^]`, and any escape or lone `{ } ]` that ECMA's `u` mode refuses.
//! Importers record a rejected pattern as an `OpaqueConstraint` instead of keeping it.

/// Largest repetition bound accepted in a quantifier.
pub const MAX_REPEAT: u32 = 1000;
/// Deepest group nesting accepted (keeps parsing of hostile patterns off the stack limit).
pub const MAX_GROUP_DEPTH: usize = 64;

/// ECMA-262 `\s` (WhiteSpace and LineTerminator) as the contents of a Rust character class.
const WS: &str = r"\t\n\x0B\x0C\r\x20\xA0\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";
/// ECMA-262 `.` without the `s` flag (line terminators excluded).
const DOT: &str = r"[^\n\r\x{2028}\x{2029}]";
const DIGIT: &str = "0-9";
const WORD: &str = "0-9A-Za-z_";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TermKind {
    Start,
    End,
    Other,
}

enum ClassAtom {
    Char(char),
    /// A class escape rendered as Rust class contents (possibly a nested negated class).
    Set(String),
}

struct Parser {
    s: Vec<char>,
    i: usize,
    depth: usize,
}

fn hex_char(c: char) -> String {
    format!("\\x{{{:X}}}", c as u32)
}

fn literal(c: char) -> String {
    if c.is_ascii_alphanumeric() {
        c.to_string()
    } else {
        hex_char(c)
    }
}

impl Parser {
    fn new(p: &str) -> Self {
        Parser {
            s: p.chars().collect(),
            i: 0,
            depth: 0,
        }
    }
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }
    fn peek2(&self) -> Option<char> {
        self.s.get(self.i + 1).copied()
    }
    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.i += 1;
        }
        c
    }
    fn at(&self) -> usize {
        self.i
    }

    fn disjunction(&mut self, out: &mut String) -> Result<Vec<Vec<TermKind>>, String> {
        let mut alts = vec![vec![]];
        while let Some(c) = self.peek() {
            match c {
                ')' => break,
                '|' => {
                    self.i += 1;
                    out.push('|');
                    alts.push(vec![]);
                }
                _ => {
                    let k = self.term(out)?;
                    alts.last_mut().expect("one alternative").push(k);
                }
            }
        }
        Ok(alts)
    }

    fn term(&mut self, out: &mut String) -> Result<TermKind, String> {
        let pos = self.at();
        let c = self.next().ok_or("unexpected end of pattern")?;
        match c {
            '^' => {
                out.push('^');
                return Ok(TermKind::Start);
            }
            '$' => {
                out.push('$');
                return Ok(TermKind::End);
            }
            '\\' if matches!(self.peek(), Some('b' | 'B')) => {
                let b = self.next().expect("peeked");
                out.push_str(&format!("(?-u:\\{b})"));
                return Ok(TermKind::Other);
            }
            '\\' => {
                let e = self.atom_escape(pos)?;
                out.push_str(&e);
            }
            '.' => out.push_str(DOT),
            '[' => {
                let cls = self.class(pos)?;
                out.push_str(&cls);
            }
            '(' => {
                if self.peek() == Some('?') {
                    match (self.peek2(), self.s.get(self.i + 2).copied()) {
                        (Some(':'), _) => self.i += 2,
                        (Some('<'), Some(n)) if n != '=' && n != '!' => {
                            self.i += 2;
                            let mut name = 0;
                            loop {
                                match self.next() {
                                    Some('>') if name > 0 => break,
                                    Some(ch) if ch == '_' || ch == '$' || ch.is_alphanumeric() => {
                                        name += 1
                                    }
                                    _ => return Err(format!("malformed group name at {pos}")),
                                }
                            }
                        }
                        (Some('=' | '!'), _) | (Some('<'), _) => {
                            return Err(format!(
                                "lookahead/lookbehind at {pos} is outside the certified subset"
                            ));
                        }
                        _ => {
                            return Err(format!(
                                "group modifier or flag at {pos} is outside the certified subset"
                            ));
                        }
                    }
                }
                self.depth += 1;
                if self.depth > MAX_GROUP_DEPTH {
                    return Err(format!("groups nested deeper than {MAX_GROUP_DEPTH}"));
                }
                out.push_str("(?:");
                self.disjunction(out)?;
                if self.next() != Some(')') {
                    return Err(format!("unterminated group opened at {pos}"));
                }
                out.push(')');
                self.depth -= 1;
            }
            ')' => return Err(format!("unbalanced ')' at {pos}")),
            '*' | '+' | '?' => return Err(format!("nothing to repeat at {pos}")),
            '{' => return Err(format!("lone '{{' at {pos} (not a quantifier)")),
            '}' | ']' => return Err(format!("lone '{c}' at {pos}")),
            ch => out.push_str(&literal(ch)),
        }
        self.quantifier(out)?;
        Ok(TermKind::Other)
    }

    /// One character class (`[...]`, `\d`, `\w`, `\s`, their negations, or `.`), translated.
    fn single_class(&mut self) -> Option<String> {
        match self.next()? {
            '[' => self.class(0).ok(),
            '.' => Some(DOT.into()),
            '\\' if matches!(self.peek(), Some('d' | 'D' | 'w' | 'W' | 's' | 'S')) => {
                self.atom_escape(0).ok()
            }
            _ => None,
        }
    }

    fn number(&mut self) -> Option<u32> {
        let start = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if self.i == start || self.i - start > 6 {
            return None;
        }
        self.s[start..self.i]
            .iter()
            .collect::<String>()
            .parse()
            .ok()
    }

    /// The quantifier at the cursor, if any; returns its bounds (`(1, Some(1))` without one).
    fn quantifier(&mut self, out: &mut String) -> Result<(u32, Option<u32>), String> {
        let pos = self.at();
        let bounds = match self.peek() {
            Some(c @ ('*' | '+' | '?')) => {
                self.i += 1;
                out.push(c);
                (u32::from(c == '+'), (c == '?').then_some(1))
            }
            Some('{') => {
                self.i += 1;
                let bad = || format!("malformed quantifier at {pos}");
                let n = self.number().ok_or_else(bad)?;
                let m = if self.peek() == Some(',') {
                    self.i += 1;
                    if self.peek() == Some('}') {
                        None
                    } else {
                        Some(self.number().ok_or_else(bad)?)
                    }
                } else {
                    Some(n)
                };
                if self.next() != Some('}') {
                    return Err(bad());
                }
                if n > MAX_REPEAT || m.is_some_and(|m| m > MAX_REPEAT) {
                    return Err(format!(
                        "repetition bound above {MAX_REPEAT} at {pos} is outside the certified subset"
                    ));
                }
                if m.is_some_and(|m| m < n) {
                    return Err(format!("quantifier range out of order at {pos}"));
                }
                // `{n}` was written as `{n}` or `{n,}`: keep the author's form.
                let written_open = self.s[pos..self.i].contains(&',');
                out.push_str(&match (written_open, m) {
                    (false, _) => format!("{{{n}}}"),
                    (true, None) => format!("{{{n},}}"),
                    (true, Some(m)) => format!("{{{n},{m}}}"),
                });
                (n, m)
            }
            _ => return Ok((1, Some(1))),
        };
        if self.peek() == Some('?') {
            self.i += 1;
            out.push('?');
        }
        Ok(bounds)
    }

    fn hex(&mut self, n: usize, pos: usize) -> Result<u32, String> {
        let mut v = 0u32;
        for _ in 0..n {
            let d = self
                .next()
                .and_then(|c| c.to_digit(16))
                .ok_or_else(|| format!("malformed hex escape at {pos}"))?;
            v = v * 16 + d;
        }
        Ok(v)
    }

    fn code_point(&mut self, kind: char, pos: usize) -> Result<char, String> {
        let v = match kind {
            'x' => self.hex(2, pos)?,
            _ if self.peek() == Some('{') => {
                self.i += 1;
                let mut v = 0u32;
                let mut k = 0;
                loop {
                    match self.next() {
                        Some('}') if k > 0 => break,
                        Some(c) if c.is_ascii_hexdigit() && k < 6 => {
                            v = v * 16 + c.to_digit(16).expect("hex digit");
                            k += 1;
                        }
                        _ => return Err(format!("malformed \\u{{...}} escape at {pos}")),
                    }
                }
                v
            }
            _ => self.hex(4, pos)?,
        };
        char::from_u32(v).ok_or_else(|| {
            format!("escape at {pos} names a surrogate or an invalid code point (outside the certified subset)")
        })
    }

    /// Escape after `\` outside a class (`\b`/`\B` are handled by the caller).
    fn atom_escape(&mut self, pos: usize) -> Result<String, String> {
        let c = self.next().ok_or("pattern ends with '\\'")?;
        Ok(match c {
            'd' => format!("[{DIGIT}]"),
            'D' => format!("[^{DIGIT}]"),
            'w' => format!("[{WORD}]"),
            'W' => format!("[^{WORD}]"),
            's' => format!("[{WS}]"),
            'S' => format!("[^{WS}]"),
            _ => literal(self.char_escape(c, pos)?),
        })
    }

    /// Escapes that denote one character (shared by atoms and classes).
    fn char_escape(&mut self, c: char, pos: usize) -> Result<char, String> {
        Ok(match c {
            't' => '\t',
            'n' => '\n',
            'v' => '\u{0B}',
            'f' => '\u{0C}',
            'r' => '\r',
            'x' | 'u' => self.code_point(c, pos)?,
            '^' | '$' | '\\' | '.' | '*' | '+' | '?' | '(' | ')' | '[' | ']' | '{' | '}' | '|'
            | '/' => c,
            '0'..='9' => {
                return Err(format!(
                    "backreference or octal escape at {pos} is outside the certified subset"
                ));
            }
            'k' => {
                return Err(format!(
                    "named backreference at {pos} is outside the certified subset"
                ));
            }
            'p' | 'P' => {
                return Err(format!(
                    "Unicode property escape at {pos} is outside the certified subset"
                ));
            }
            'c' => {
                return Err(format!(
                    "control escape at {pos} is outside the certified subset"
                ));
            }
            other => {
                return Err(format!(
                    "escape '\\{other}' at {pos} is outside the certified subset"
                ));
            }
        })
    }

    fn class_atom(&mut self, c: char, pos: usize) -> Result<ClassAtom, String> {
        if c != '\\' {
            return Ok(ClassAtom::Char(c));
        }
        let e = self.next().ok_or("pattern ends with '\\'")?;
        Ok(match e {
            'd' => ClassAtom::Set(DIGIT.into()),
            'w' => ClassAtom::Set(WORD.into()),
            's' => ClassAtom::Set(WS.into()),
            'D' => ClassAtom::Set(format!("[^{DIGIT}]")),
            'W' => ClassAtom::Set(format!("[^{WORD}]")),
            'S' => ClassAtom::Set(format!("[^{WS}]")),
            '-' => ClassAtom::Char('-'),
            'b' => {
                return Err(format!("'[\\b]' at {pos} is outside the certified subset"));
            }
            other => ClassAtom::Char(self.char_escape(other, pos)?),
        })
    }

    /// Bracket class after `[`.
    fn class(&mut self, pos: usize) -> Result<String, String> {
        let negated = self.peek() == Some('^');
        if negated {
            self.i += 1;
        }
        if self.peek() == Some(']') {
            return Err(format!(
                "empty class at {pos} ('[]' or '[^]') is outside the certified subset"
            ));
        }
        let mut items = String::new();
        loop {
            let c = self
                .next()
                .ok_or_else(|| format!("unterminated class opened at {pos}"))?;
            if c == ']' {
                break;
            }
            let a = self.class_atom(c, pos)?;
            if self.peek() == Some('-') && self.peek2().is_some_and(|n| n != ']') {
                self.i += 1;
                let c2 = self
                    .next()
                    .ok_or_else(|| format!("unterminated class opened at {pos}"))?;
                let b = self.class_atom(c2, pos)?;
                match (a, b) {
                    (ClassAtom::Char(lo), ClassAtom::Char(hi)) if lo <= hi => {
                        items.push_str(&format!("{}-{}", hex_char(lo), hex_char(hi)));
                    }
                    (ClassAtom::Char(_), ClassAtom::Char(_)) => {
                        return Err(format!("class range out of order at {pos}"));
                    }
                    _ => return Err(format!("class escape used in a range at {pos}")),
                }
            } else {
                match a {
                    ClassAtom::Char(ch) => items.push_str(&hex_char(ch)),
                    ClassAtom::Set(s) => items.push_str(&s),
                }
            }
        }
        Ok(format!("[{}{items}]", if negated { "^" } else { "" }))
    }
}

fn parse(p: &str) -> Result<(String, Vec<Vec<TermKind>>), String> {
    let mut ps = Parser::new(p);
    let mut out = String::new();
    let alts = ps.disjunction(&mut out)?;
    if ps.peek().is_some() {
        return Err(format!("unbalanced ')' at {}", ps.at()));
    }
    Ok((out, alts))
}

/// Translate an IR pattern (certified subset, whole-string match) into an anchored Rust
/// `regex` pattern with the same meaning.
pub fn to_rust(pat: &str) -> Result<String, String> {
    let (body, _) = parse(pat)?;
    Ok(format!("^(?:{body})$"))
}

/// Translate a charset (exactly one character class of the subset: `[...]`, `\d`, `\w`, `\s`,
/// their negations, or `.`) into an anchored Rust pattern matching strings made only of its
/// characters.
pub fn charset_to_rust(cs: &str) -> Result<String, String> {
    let mut ps = Parser::new(cs);
    match ps.single_class() {
        Some(out) if ps.peek().is_none() => Ok(format!("^(?:{out})*$")),
        _ => Err(format!(
            "charset '{cs}' is not a single character class of the certified subset"
        )),
    }
}

/// A charset with length bounds: (charset, least length, greatest length).
pub type RepeatedClass = (String, u32, Option<u32>);

/// Split a pattern that is exactly `^`, one character class with an optional quantifier, and
/// `$` into the class and the bounds of the quantifier. A string matches the pattern exactly when
/// all its characters belong to the class and its length is within the bounds. `None` for every
/// other pattern.
pub fn repeated_class(pat: &str) -> Option<RepeatedClass> {
    let mut ps = Parser::new(pat);
    if ps.next() != Some('^') {
        return None;
    }
    let start = ps.i;
    ps.single_class()?;
    let class: String = ps.s[start..ps.i].iter().collect();
    let (min, max) = ps.quantifier(&mut String::new()).ok()?;
    (ps.next() == Some('$') && ps.peek().is_none()).then_some((class, min, max))
}

/// Translate a JSON Schema / OpenAPI `pattern` (ECMA-262, *search* semantics: the pattern may
/// match anywhere in the string) into an IR pattern (whole-string match). A pattern whose only
/// alternative already starts with `^` and ends with `$` is kept as written; any other pattern
/// is wrapped as `[\s\S]*(?:p)[\s\S]*`. Patterns outside the subset are rejected with a reason.
pub fn from_ecma_search(pat: &str) -> Result<String, String> {
    let (_, alts) = parse(pat)?;
    let anchored = alts.len() == 1
        && alts[0].first() == Some(&TermKind::Start)
        && alts[0].last() == Some(&TermKind::End);
    let ir = if anchored {
        pat.to_string()
    } else {
        format!(r"[\s\S]*(?:{pat})[\s\S]*")
    };
    // The wrapped form must itself be in the subset (it always is when `pat` is).
    to_rust(&ir)?;
    Ok(ir)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(p: &str, s: &str) -> bool {
        let r = to_rust(p).unwrap_or_else(|e| panic!("{p}: {e}"));
        regex::Regex::new(&r)
            .unwrap_or_else(|e| panic!("{p} -> {r}: {e}"))
            .is_match(s)
    }

    #[test]
    fn perl_classes_have_ecma_ascii_meaning() {
        assert!(m(r"^\d{5}$", "12345"));
        // Fullwidth and Arabic-Indic digits are Unicode digits but not ECMA `\d`.
        assert!(!m(r"^\d{5}$", "\u{FF11}\u{FF12}\u{FF13}\u{FF14}\u{FF15}"));
        assert!(!m(r"\d+", "\u{0661}\u{0662}"));
        assert!(m(r"\D+", "\u{0661}\u{0662}"));
        assert!(m(r"\w+", "abc_09"));
        assert!(!m(r"\w+", "\u{e9}t\u{e9}"));
        assert!(m(r"\W", "\u{e9}"));
        assert!(m(r"[\d]+", "42"));
        assert!(!m(r"[\d]+", "\u{FF14}"));
        assert!(m(r"[^\d]+", "\u{FF14}"));
        assert!(m(r"[\D]", "x"));
        assert!(!m(r"[^\D]", "x"));
        assert!(m(r"[^\D]", "7"));
    }

    #[test]
    fn whitespace_and_dot_follow_ecma() {
        // ECMA \s contains U+FEFF but not U+0085; Unicode White_Space is the opposite.
        assert!(m(r"\s", "\u{FEFF}"));
        assert!(!m(r"\s", "\u{85}"));
        assert!(m(r"\s", "\u{3000}"));
        assert!(m(r"[\s]", "\t"));
        assert!(m(r"\S", "\u{85}"));
        // `.` excludes all four line terminators, nothing else.
        for lt in ["\n", "\r", "\u{2028}", "\u{2029}"] {
            assert!(!m(".", lt), "{lt:?}");
        }
        assert!(m(".", "\u{1F600}"));
        assert!(m(".", "\u{85}"));
    }

    #[test]
    fn word_boundaries_are_ascii() {
        assert!(m(r"[\s\S]*\bcat\b[\s\S]*", "a cat sat"));
        assert!(!m(r"[\s\S]*\bcat\b[\s\S]*", "concatenate"));
        // `é` is not an ECMA word character, so there is a boundary before `cat`.
        assert!(m(r"[\s\S]*\bcat[\s\S]*", "\u{e9}cat"));
        assert!(m(r"[\s\S]*\Bcat[\s\S]*", "xcat"));
    }

    #[test]
    fn literals_and_classes_are_escaped_for_rust() {
        // Characters that are special only in Rust classes stay literal.
        assert!(m(r"[a&&b]", "&"));
        assert!(m(r"[[:]+", "[:["));
        assert!(m(r"[~-]", "-"));
        assert!(m(r"[a-c]", "b"));
        assert!(!m(r"[a-c]", "d"));
        assert!(m(r"a\.b", "a.b"));
        assert!(!m(r"a\.b", "axb"));
        assert!(m(r"#\x41\u0042\u{43}", "#ABC"));
        assert!(m(r"(?<year>\d{4})-(?:\d{2})", "2024-01"));
        assert!(m(r"a{2,}", "aaaa"));
        assert!(m(r"a{0,1}?b|c", "c"));
        assert!(m(r"\/", "/"));
        assert!(m("", ""));
        assert!(!m("", "x"));
    }

    #[test]
    fn constructs_outside_the_subset_are_rejected() {
        for p in [
            r"(?=a)", r"(?!a)", r"(?<=a)b", r"(?<!a)b", r"(a)\1", r"\k<x>", r"\p{L}", r"\P{Lu}",
            r"\cA", r"\0", r"[\b]", r"(?i)a", r"(?i:a)", "[]", "[^]", r"\A", r"\z", r"a{,3}",
            r"a**", "a{2", "}", "]", "(", ")", r"[z-a]", r"[\d-z]", r"\uD83D", r"a{1001}", r"\-",
            "\\",
        ] {
            assert!(to_rust(p).is_err(), "{p} should be outside the subset");
        }
        let deep = "(".repeat(100) + &")".repeat(100);
        assert!(to_rust(&deep).is_err());
    }

    #[test]
    fn json_schema_patterns_get_search_semantics() {
        let ir = from_ecma_search("[0-9]").unwrap();
        assert!(m(&ir, "abc1"));
        assert!(!m(&ir, "abc"));
        // Already anchored: kept as written.
        assert_eq!(from_ecma_search(r"^\d+$").unwrap(), r"^\d+$");
        // `^a|b` is not anchored as a whole: `b` may match anywhere.
        let ir = from_ecma_search("^a|b").unwrap();
        assert!(m(&ir, "xxb"));
        assert!(m(&ir, "ax"));
        assert!(!m(&ir, "xa"));
        // A `$` in the middle is still an input anchor.
        let ir = from_ecma_search("a$").unwrap();
        assert!(m(&ir, "xa"));
        assert!(!m(&ir, "ax"));
        assert!(m(&from_ecma_search("").unwrap(), "anything"));
        assert!(from_ecma_search("(?=x)").is_err());
    }

    #[test]
    fn repeated_classes_are_split_only_when_exact() {
        let r = |p: &str| repeated_class(p);
        let one = |c: &str, min, max| Some((c.to_string(), min, max));
        assert_eq!(r("^[A-Z]{2,3}$"), one("[A-Z]", 2, Some(3)));
        assert_eq!(r("^[A-Z]{2,}?$"), one("[A-Z]", 2, None));
        assert_eq!(r(r"^\S$"), one(r"\S", 1, Some(1)));
        assert_eq!(r(r"^[\]$]*$"), one(r"[\]$]", 0, None));
        for p in [
            "[a]",
            "^[a]",
            "[a]$",
            "^[a]$$",
            "^[a]+[b]$",
            "^[a]|b$",
            "^(?:[a])$",
            "^a$",
            r"^\b$",
            "^[a]{3,2}$",
            "^[a]{1001}$",
            "^[a]**$",
            "^$",
            "",
        ] {
            assert_eq!(r(p), None, "{p}");
        }
    }

    #[test]
    fn charsets_are_single_classes() {
        let r = regex::Regex::new(&charset_to_rust("[A-Z0-9 ]").unwrap()).unwrap();
        assert!(r.is_match("AB 12"));
        assert!(r.is_match(""));
        assert!(!r.is_match("ab"));
        let r = regex::Regex::new(&charset_to_rust(r"\w").unwrap()).unwrap();
        assert!(!r.is_match("\u{e9}"));
        for bad in ["[a-z]+", "ab", "[a-z][0-9]", "", r"\p{L}", "(a)"] {
            assert!(charset_to_rust(bad).is_err(), "{bad}");
        }
    }
}
