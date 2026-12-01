#![no_main]

//! Exercises normalization, route selection, and method policy together.
//!
//! The table mixes exact and prefix routes with overlapping paths so a change
//! in precedence is reachable from the corpus.

use connduit::routing::{MatchType, NormalizedPath, Route, RouteTable};
use http::Method;
use libfuzzer_sys::fuzz_target;

fn table() -> RouteTable {
    RouteTable::new(vec![
        Route {
            id: "root".to_owned(),
            path: "/".to_owned(),
            match_type: MatchType::Prefix,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods: vec![Method::GET],
        },
        Route {
            id: "api".to_owned(),
            path: "/api".to_owned(),
            match_type: MatchType::Prefix,
            strip_prefix: true,
            upstream: "upstream".to_owned(),
            methods: vec![Method::GET, Method::POST],
        },
        Route {
            id: "users".to_owned(),
            path: "/api/users".to_owned(),
            match_type: MatchType::Exact,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods: vec![Method::GET],
        },
    ])
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let Ok(path) = NormalizedPath::parse(text) else {
        return;
    };

    let table = table();

    let _ = table.route_for(path.as_str());
    let _ = table.resolve(&path, &Method::GET);
    let _ = table.resolve(&path, &Method::DELETE);

    if let connduit::routing::RouteMatch::Matched(route) = table.resolve(&path, &Method::GET) {
        let _ = path.strip_prefix(&route.path);
    }
});
