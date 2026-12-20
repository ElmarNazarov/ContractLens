// Lossless JSON for API responses. The server writes integers and decimals as exact JSON
// numbers (`0.10`, `9007199254740993`); `JSON.parse` would turn them into floats (`0.1`,
// `9007199254740992`), so a displayed counterexample would no longer be the value the
// interpreter replayed. A number whose text a JS number does not print back unchanged is
// kept as an `ExactNumber` holding its source text. Kept free of imports for unit tests.

const NUMBER = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?$/;
const MAX_DEPTH = 512;

/** A JSON number kept as its exact source text. */
export class ExactNumber {
  readonly text: string;
  constructor(text: string) {
    if (!NUMBER.test(text)) throw new SyntaxError(`not a JSON number: ${text}`);
    this.text = text;
  }
  toString(): string {
    return this.text;
  }
}

export const isExact = (v: unknown): v is ExactNumber => v instanceof ExactNumber;

/** The exact text of a JSON number (plain or exact), or null for anything else. */
export function numberText(v: unknown): string | null {
  if (v instanceof ExactNumber) return v.text;
  if (typeof v === "number" && Number.isFinite(v)) return String(v);
  return null;
}

const ESC: Record<string, string> = { '"': '"', "\\": "\\", "/": "/", b: "\b", f: "\f", n: "\n", r: "\r", t: "\t" };

/** Parse JSON text like `JSON.parse`, keeping numbers exact (see `ExactNumber`). */
export function parse(text: string): unknown {
  let i = 0;
  const fail = (what: string): never => {
    throw new SyntaxError(`${what} at position ${i}`);
  };
  const ws = () => {
    for (;;) {
      const c = text.charCodeAt(i);
      if (c === 0x20 || c === 0x0a || c === 0x0d || c === 0x09) i++;
      else return;
    }
  };
  const str = (): string => {
    i++; // opening quote
    let out = "";
    let start = i;
    for (;;) {
      if (i >= text.length) fail("unterminated string");
      const c = text.charCodeAt(i);
      if (c === 0x22) {
        out += text.slice(start, i);
        i++;
        return out;
      }
      if (c < 0x20) fail("control character in string");
      if (c === 0x5c) {
        out += text.slice(start, i);
        const e = text[i + 1];
        if (e === "u") {
          const hex = text.slice(i + 2, i + 6);
          if (!/^[0-9a-fA-F]{4}$/.test(hex)) fail("invalid \\u escape");
          out += String.fromCharCode(parseInt(hex, 16));
          i += 6;
        } else if (e !== undefined && e in ESC) {
          out += ESC[e];
          i += 2;
        } else fail("invalid escape");
        start = i;
        continue;
      }
      i++;
    }
  };
  const num = (): number | ExactNumber => {
    const m = /^-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(text.slice(i, i + 4096));
    if (!m) fail("invalid number");
    const tok = m![0];
    i += tok.length;
    const n = Number(tok);
    return Number.isFinite(n) && String(n) === tok ? n : new ExactNumber(tok);
  };
  const lit = (word: string, v: unknown) => {
    if (text.startsWith(word, i)) {
      i += word.length;
      return v;
    }
    return fail("unexpected token");
  };
  const value = (depth: number): unknown => {
    if (depth > MAX_DEPTH) fail("nesting too deep");
    ws();
    const c = text[i];
    if (c === "{") {
      i++;
      const o: Record<string, unknown> = {};
      ws();
      if (text[i] === "}") {
        i++;
        return o;
      }
      for (;;) {
        ws();
        if (text[i] !== '"') fail("expected a string key");
        const k = str();
        ws();
        if (text[i] !== ":") fail("expected ':'");
        i++;
        // defineProperty: a "__proto__" key stays an ordinary own property.
        Object.defineProperty(o, k, { value: value(depth + 1), enumerable: true, writable: true, configurable: true });
        ws();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] === "}") {
          i++;
          return o;
        }
        fail("expected ',' or '}'");
      }
    }
    if (c === "[") {
      i++;
      const a: unknown[] = [];
      ws();
      if (text[i] === "]") {
        i++;
        return a;
      }
      for (;;) {
        a.push(value(depth + 1));
        ws();
        if (text[i] === ",") {
          i++;
          continue;
        }
        if (text[i] === "]") {
          i++;
          return a;
        }
        fail("expected ',' or ']'");
      }
    }
    if (c === '"') return str();
    if (c === "t") return lit("true", true);
    if (c === "f") return lit("false", false);
    if (c === "n") return lit("null", null);
    if (c === "-" || (c !== undefined && c >= "0" && c <= "9")) return num();
    return fail(c === undefined ? "unexpected end of input" : "unexpected token");
  };
  const v = value(0);
  ws();
  if (i !== text.length) fail("unexpected trailing text");
  return v;
}

/** `JSON.stringify` that writes `ExactNumber`s verbatim. */
export function stringify(v: unknown): string {
  const out = (x: unknown, inArray: boolean): string | undefined => {
    if (x instanceof ExactNumber) return x.text;
    if (x === null) return "null";
    switch (typeof x) {
      case "string":
        return JSON.stringify(x);
      case "number":
        return Number.isFinite(x) ? String(x) : "null";
      case "boolean":
        return x ? "true" : "false";
      case "undefined":
      case "function":
      case "symbol":
        return inArray ? "null" : undefined;
      case "bigint":
        return x.toString();
    }
    if (Array.isArray(x)) return `[${x.map((e) => out(e, true)).join(",")}]`;
    const o = x as Record<string, unknown> & { toJSON?: () => unknown };
    if (typeof o.toJSON === "function") return out(o.toJSON(), inArray);
    const parts: string[] = [];
    for (const k of Object.keys(o)) {
      const s = out(o[k], false);
      if (s !== undefined) parts.push(`${JSON.stringify(k)}:${s}`);
    }
    return `{${parts.join(",")}}`;
  };
  return out(v, false) ?? "null";
}
