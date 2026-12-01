#![no_main]

//! Exercises the HTTP/1 request-head parser the gateway runs on.
//!
//! The gateway never parses headers itself: Hyper does, through `httparse`.
//! Fuzzing the parser directly is therefore the honest way to cover the layer a
//! malformed request reaches first.

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut headers = [httparse::EMPTY_HEADER; 32];
    let mut request = httparse::Request::new(&mut headers);

    let _ = request.parse(data);
});
