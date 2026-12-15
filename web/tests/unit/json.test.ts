import { describe, expect, test } from "vitest";
import { ExactNumber, parse, stringify, isExact, numberText } from "../../lib/json";

describe("lossless JSON", () => {
  test("decimals keep their scale and big integers stay exact", () => {
    const v = parse('{"amount":0.10,"big":9007199254740993,"neg":-0.000,"exp":1e3}') as Record<string, unknown>;
    expect(isExact(v.amount)).toBe(true);
    expect(numberText(v.amount)).toBe("0.10");
    expect(numberText(v.big)).toBe("9007199254740993");
    expect(numberText(v.neg)).toBe("-0.000");
    expect(numberText(v.exp)).toBe("1e3");
  });

  test("numbers that print back unchanged stay plain numbers", () => {
    const v = parse('{"size":6182,"at":1797770521828,"r":1.5,"n":-3}') as Record<string, unknown>;
    expect(v).toEqual({ size: 6182, at: 1797770521828, r: 1.5, n: -3 });
  });

  test("strings, escapes, surrogate pairs and nesting", () => {
    const text = '{"s":"a\\"b\\\\c\\/d\\n\\t\\u00e9\\ud83d\\ude00","a":[true,false,null,[],{}],"e":""}';
    expect(parse(text)).toEqual(JSON.parse(text));
  });

  test("whitespace around tokens is accepted", () => {
    expect(parse(' \n\t{ "a" : [ 1 , 2 ] }\r\n')).toEqual({ a: [1, 2] });
  });

  test.each([
    "", "{", "[1,]", '{"a":1,}', "01", "1.", ".5", "-", "+1", "NaN", "'x'", '"\\x"', '"a', "[1] x", '{"a" 1}', "\u0000",
    '"tab\there"',
  ])("rejects malformed JSON %j", (bad) => {
    expect(() => parse(bad)).toThrow(SyntaxError);
  });

  test("a duplicate key keeps the last value, like JSON.parse", () => {
    expect(parse('{"a":1,"a":2}')).toEqual({ a: 2 });
  });

  test("__proto__ is an ordinary key and never changes the prototype", () => {
    const v = parse('{"__proto__":{"polluted":true}}') as Record<string, unknown>;
    expect(Object.getPrototypeOf(v)).toBe(Object.prototype);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
    expect(Object.keys(v)).toEqual(["__proto__"]);
  });

  test("deeply nested input is refused instead of overflowing the stack", () => {
    expect(() => parse("[".repeat(10_000) + "]".repeat(10_000))).toThrow(SyntaxError);
  });

  test("stringify writes exact numbers verbatim and round-trips", () => {
    const text = '{"amount":0.10,"big":9007199254740993,"list":[1,"x",null,true],"o":{"k":-0.000}}';
    expect(stringify(parse(text))).toBe(text);
  });

  test("stringify follows JSON.stringify for plain values", () => {
    const v = { a: "é\n\"", b: [1, undefined, () => 1], c: undefined, d: null, e: 2.5, f: false };
    expect(stringify(v)).toBe(JSON.stringify(v));
  });

  test("ExactNumber only accepts JSON number syntax", () => {
    expect(() => new ExactNumber("1,2")).toThrow();
    expect(() => new ExactNumber("1}")).toThrow();
    expect(new ExactNumber("12.50").toString()).toBe("12.50");
  });
});
