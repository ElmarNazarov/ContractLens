//! The restricted YAML/JSON reader never panics and every span it reports is inside the text.
#![no_main]
use contractlens_core::limits::Limits;
use contractlens_core::srcmap::parse;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    if let Ok(p) = parse(text, &Limits::default()) {
        let lines = text.lines().count().max(1);
        for s in p.spans.values() {
            assert!(s.line >= 1 && s.line <= lines + 1, "span outside the text");
        }
    }
});
