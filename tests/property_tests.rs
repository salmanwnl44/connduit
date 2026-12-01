//! Property suites for the configuration, path, and routing layers.
//!
//! Gated behind the `property` feature so a default `cargo test` stays quick.
//! CI runs `--all-features`, so these execute on every pull request.
//!
//! Each property is chosen because a failure would be a defect the example-based
//! tests could miss: an input that panics, a match that depends on input order,
//! or a validator that aborts instead of reporting.

#![cfg(feature = "property")]

use std::path::Path;

use connduit::config::parse_and_validate;
use connduit::routing::{MatchType, NormalizedPath, Route, RouteTable};
use http::Method;
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;

/// Text assembled from the characters TOML and paths use, including the ones
/// that tend to break naive parsers.
fn document_strategy() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(
            &[
                '#', '[', ']', '"', '=', '\n', '\r', '.', '-', ' ', 'a', 'B', '1', '/', '\\', ':',
                '%', '2', 'F', '\0',
            ][..],
        ),
        0..64,
    )
    .prop_map(|characters| characters.into_iter().collect())
}

/// A route set with overlapping paths and both match types.
fn routes_strategy() -> impl Strategy<Value = Vec<Route>> {
    proptest::collection::vec(
        (
            proptest::sample::select(&["/", "/a", "/a/b", "/api", "/api/users"][..]),
            proptest::sample::select(&[MatchType::Prefix, MatchType::Exact][..]),
        ),
        0..6,
    )
    .prop_map(|specs| {
        specs
            .into_iter()
            .enumerate()
            .map(|(index, (path, match_type))| Route {
                id: format!("route-{index}"),
                path: path.to_owned(),
                match_type,
                strip_prefix: false,
                upstream: "upstream".to_owned(),
                methods: vec![Method::GET, Method::POST],
            })
            .collect()
    })
}

fn path_strategy() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(&['/', 'a', 'b', '.', '1', '-'][..]),
        0..16,
    )
    .prop_map(|characters| {
        let mut path = String::from("/");
        path.extend(characters);
        path
    })
}

proptest! {
    #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

    /// Feeding arbitrary text to the loader and validator must return an error,
    /// never panic. A panic is a failed test, so the assertion is the absence of
    /// one.
    #[test]
    fn validation_never_panics(text in document_strategy()) {
        let _ = parse_and_validate(&text, Path::new("property.toml"));
    }

    /// The same table and the same path always choose the same route, and
    /// building the table from the reversed input order does not change which
    /// path won.
    #[test]
    fn matching_is_deterministic(routes in routes_strategy(), raw in path_strategy()) {
        let path = NormalizedPath::parse(&raw).expect("the generated path is valid");

        let forward = RouteTable::new(routes.clone());
        let first = forward.route_for(path.as_str()).map(|route| route.id.clone());
        let second = forward.route_for(path.as_str()).map(|route| route.id.clone());
        prop_assert_eq!(first, second);

        let mut reversed = routes;
        reversed.reverse();
        let backward = RouteTable::new(reversed);

        let forward_key = forward
            .route_for(path.as_str())
            .map(|route| (route.path.clone(), route.match_type));
        let backward_key = backward
            .route_for(path.as_str())
            .map(|route| (route.path.clone(), route.match_type));
        prop_assert_eq!(forward_key, backward_key);
    }

    /// The matcher accepts any string, including ones that are not paths, and
    /// never panics. `route_for` takes a raw string, so this covers the input
    /// that has not been normalized yet.
    #[test]
    fn the_matcher_never_panics_on_arbitrary_text(text in document_strategy()) {
        let table = RouteTable::new(vec![Route {
            id: "root".to_owned(),
            path: "/".to_owned(),
            match_type: MatchType::Prefix,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods: vec![Method::GET],
        }]);

        let _ = table.route_for(&text);

        if let Ok(path) = NormalizedPath::parse(&text) {
            let _ = table.resolve(&path, &Method::GET);
        }
    }
}
