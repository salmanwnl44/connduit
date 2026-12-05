//! Property suites for the configuration, path, routing, and header layers.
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
use connduit::forwarding::{ForwardContext, filter_request_headers, filter_response_headers};
use connduit::routing::{MatchType, NormalizedPath, Route, RouteTable};
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use proptest::prelude::*;
use proptest::test_runner::Config as ProptestConfig;
use std::net::{IpAddr, Ipv4Addr};
use url::Url;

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

/// Every hop-by-hop header the filters must remove, spelled as the contract
/// writes them. `content-length` is end-to-end and has its own property.
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Names that appear in the header contract, including every hop-by-hop name
/// and the forwarding metadata the request filter rewrites.
const HEADER_NAMES: [&str; 20] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "content-length",
    "upgrade",
    "host",
    "via",
    "forwarded",
    "x-forwarded-for",
    "x-forwarded-proto",
    "x-forwarded-host",
    "user-agent",
    "content-type",
    "accept",
    "x-custom",
];

fn header_name_strategy() -> impl Strategy<Value = HeaderName> {
    proptest::sample::select(&HEADER_NAMES[..]).prop_map(HeaderName::from_static)
}

/// Printable ASCII only: `HeaderValue` refuses control characters, and a
/// strategy that generates rejected values would fuzz the constructor instead of
/// the filter.
fn header_value_strategy() -> impl Strategy<Value = HeaderValue> {
    proptest::collection::vec(
        proptest::sample::select(&b"abcXYZ019 ,;:-./=\"'"[..]),
        0..16,
    )
    .prop_map(|bytes| HeaderValue::from_bytes(&bytes).expect("printable ASCII is a valid value"))
}

fn header_map_strategy() -> impl Strategy<Value = HeaderMap> {
    proptest::collection::vec((header_name_strategy(), header_value_strategy()), 0..10).prop_map(
        |entries| {
            let mut map = HeaderMap::new();
            for (name, value) in entries {
                map.append(name, value);
            }
            map
        },
    )
}

fn upstream() -> Url {
    Url::parse("http://upstream.internal:8080").expect("the literal URL parses")
}

fn context<'a>(
    target: &'a Url,
    peer: IpAddr,
    trusted: bool,
    preserve_host: bool,
) -> ForwardContext<'a> {
    ForwardContext {
        target,
        peer,
        trusted,
        preserve_host,
        scheme: connduit::listener::Scheme::Http,
    }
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

    /// No hop-by-hop header may leave the response filter, whatever the upstream
    /// sent. A surviving `transfer-encoding` or `connection` is the framing
    /// confusion the contract exists to prevent.
    #[test]
    fn the_response_filter_drops_every_hop_by_hop_header(headers in header_map_strategy()) {
        let filtered = filter_response_headers(&headers);

        for name in HOP_BY_HOP {
            prop_assert!(
                filtered.get(name).is_none(),
                "{} survived the response filter",
                name
            );
        }
    }

    /// A second pass records one more hop in `Via` and changes nothing else.
    /// Full idempotence is a false invariant here: `Via` grows by one entry per
    /// proxy hop, which is what RFC 9110 requires, and the first draft of this
    /// property failed for exactly that reason.
    #[test]
    fn a_second_pass_only_records_another_hop(headers in header_map_strategy()) {
        let once = filter_response_headers(&headers);
        let twice = filter_response_headers(&once);

        // Same input, same output: no hidden state between calls.
        prop_assert_eq!(filter_response_headers(&headers), once.clone());

        let mut once_rest = once.clone();
        let mut twice_rest = twice.clone();
        once_rest.remove("via");
        twice_rest.remove("via");
        prop_assert_eq!(once_rest, twice_rest);

        let once_via = once
            .get("via")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let twice_via = twice
            .get("via")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        prop_assert!(
            twice_via.starts_with(&once_via) && twice_via != once_via,
            "{twice_via:?} does not extend exactly one hop onto {once_via:?}"
        );
    }

    /// A forwarded `Content-Length` is always a single decimal value, and never
    /// accompanies a message that carried `Transfer-Encoding` (ADR-0015).
    #[test]
    fn a_forwarded_length_is_unambiguous(headers in header_map_strategy()) {
        let filtered = filter_response_headers(&headers);
        let lengths: Vec<_> = filtered.get_all("content-length").iter().collect();

        prop_assert!(lengths.len() <= 1, "more than one length survived");
        if let Some(length) = lengths.first() {
            prop_assert!(headers.get("transfer-encoding").is_none());
            prop_assert_eq!(headers.get_all("content-length").iter().count(), 1);
            let text = length.to_str().expect("a kept length is ASCII");
            prop_assert!(text.parse::<u64>().is_ok(), "{:?} is not a length", text);
        }
    }

    /// The request filter removes the same hop-by-hop set, and always sets `Host`
    /// to the configured upstream authority when the inbound value is not
    /// preserved.
    #[test]
    fn the_request_filter_drops_hop_by_hop_and_sets_the_upstream_host(
        headers in header_map_strategy(),
        octets in any::<[u8; 4]>(),
    ) {
        let target = upstream();
        let peer = IpAddr::V4(Ipv4Addr::from(octets));
        let context = context(&target, peer, false, false);

        let filtered = filter_request_headers(&headers, &context);

        for name in HOP_BY_HOP {
            prop_assert!(
                filtered.get(name).is_none(),
                "{} survived the request filter",
                name
            );
        }

        let host = filtered.get("host").expect("the filter always sets a Host");
        let authority = target[url::Position::BeforeHost..url::Position::AfterPort].as_bytes();
        prop_assert_eq!(host.as_bytes(), authority);
    }

    /// A header named by `Connection` is dropped even though its own name is not
    /// hop-by-hop. This is the `Connection: keep-alive, X-Custom` case that a
    /// whole-value comparison would miss.
    #[test]
    fn a_connection_nominated_header_does_not_survive(mut headers in header_map_strategy()) {
        headers.insert("connection", HeaderValue::from_static("x-nominated"));
        headers.insert("x-nominated", HeaderValue::from_static("secret"));

        let target = upstream();
        let context = context(&target, IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)), false, false);
        let filtered = filter_request_headers(&headers, &context);

        prop_assert!(filtered.get("x-nominated").is_none());
    }

    /// An untrusted peer cannot claim a forwarding identity: whatever it sent in
    /// `X-Forwarded-For` and `X-Forwarded-Proto` is replaced by what this hop
    /// observed.
    #[test]
    fn an_untrusted_peer_cannot_supply_forwarding_metadata(
        mut headers in header_map_strategy(),
        octets in any::<[u8; 4]>(),
    ) {
        headers.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.9"));
        headers.insert("x-forwarded-proto", HeaderValue::from_static("https"));

        let target = upstream();
        let peer = IpAddr::V4(Ipv4Addr::from(octets));
        let context = context(&target, peer, false, false);
        let filtered = filter_request_headers(&headers, &context);

        let forwarded_for = filtered
            .get("x-forwarded-for")
            .expect("the filter always sets X-Forwarded-For");
        let expected = peer.to_string();
        prop_assert_eq!(forwarded_for, expected.as_str());

        let proto = filtered
            .get("x-forwarded-proto")
            .expect("the filter always sets X-Forwarded-Proto");
        prop_assert_eq!(proto, "http");
    }

    /// `preserve_host = true` is the one path where the inbound `Host` survives;
    /// the filter must not rewrite it to the upstream authority.
    #[test]
    fn preserved_host_survives_the_request_filter(mut headers in header_map_strategy()) {
        headers.insert("host", HeaderValue::from_static("public.example:8080"));

        let target = upstream();
        let context = context(&target, IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), false, true);
        let filtered = filter_request_headers(&headers, &context);

        prop_assert_eq!(filtered.get("host"), Some(&HeaderValue::from_static("public.example:8080")));
    }
}
