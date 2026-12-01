#![no_main]

//! Drives the same loader and validator as `connduit validate`.
//!
//! A panic here is a crash the binary would have too: the fuzz target calls the
//! public entry point, not a copy of it.

use std::path::Path;

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = connduit::config::parse_and_validate(text, Path::new("fuzz.toml"));
});
