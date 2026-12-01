#![no_main]

//! Exercises path validation and dot-segment resolution.
//!
//! `%` sequences, raw separators, and NUL bytes are all reachable from the
//! corpus, so the rejection table is fuzzed as well as the RFC 3986 loop.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = connduit::routing::NormalizedPath::parse(text);
});
