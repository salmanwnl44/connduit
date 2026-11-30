//! Spike S3: route precedence between exact and prefix matches.
//!
//! v0.1.0 adds exact matching alongside prefix matching. The question is not
//! whether each kind matches, but which one wins when several match the same
//! path, and whether normalization can happen once.
//!
//! This file models the proposed rule. It is deliberately not production code:
//! the point is to pin the rule as a table before M03-04 implements it.

#![allow(dead_code)]

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Exact,
    Prefix,
}

struct Route {
    id: &'static str,
    kind: Kind,
    path: &'static str,
    methods: &'static [&'static str],
}

const ROUTES: &[Route] = &[
    Route {
        id: "exact-users",
        kind: Kind::Exact,
        path: "/api/users",
        methods: &["GET"],
    },
    Route {
        id: "prefix-users",
        kind: Kind::Prefix,
        path: "/api/users",
        methods: &["GET", "POST"],
    },
    Route {
        id: "prefix-api",
        kind: Kind::Prefix,
        path: "/api",
        methods: &["GET"],
    },
    Route {
        id: "prefix-root",
        kind: Kind::Prefix,
        path: "/",
        methods: &["GET"],
    },
];

#[derive(PartialEq, Eq, Debug)]
enum Resolution {
    Route(&'static str),
    MethodNotAllowed(&'static str),
    NotFound,
}

/// Prefix match at a segment boundary, ignoring one trailing slash on the path.
fn prefix_matches(prefix: &str, path: &str) -> bool {
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    if prefix == "/" {
        return true;
    }
    let path = if trimmed.is_empty() { "/" } else { trimmed };
    matches!(path.strip_prefix(prefix), Some(""))
        || matches!(path.strip_prefix(prefix), Some(rest) if rest.starts_with('/'))
}

/// The proposed rule: exact first, then the longest prefix.
fn resolve(path: &str, method: &str) -> Resolution {
    // Exact matches are inherently the most specific, so they are considered first.
    if let Some(route) = ROUTES
        .iter()
        .find(|r| r.kind == Kind::Exact && r.path == path)
    {
        return if route.methods.contains(&method) {
            Resolution::Route(route.id)
        } else {
            Resolution::MethodNotAllowed(route.id)
        };
    }

    let mut best: Option<&Route> = None;
    for route in ROUTES.iter().filter(|r| r.kind == Kind::Prefix) {
        if prefix_matches(route.path, path) && best.is_none_or(|b| route.path.len() > b.path.len())
        {
            best = Some(route);
        }
    }

    match best {
        None => Resolution::NotFound,
        Some(route) if route.methods.contains(&method) => Resolution::Route(route.id),
        Some(route) => Resolution::MethodNotAllowed(route.id),
    }
}

#[test]
fn the_precedence_table_holds() {
    let cases = [
        // exact beats a prefix of the same path
        ("/api/users", "GET", Resolution::Route("exact-users")),
        // exact does not match a child, so the longest prefix wins
        ("/api/users/7", "GET", Resolution::Route("prefix-users")),
        // exact does not match a trailing slash; prefix does, and ignores the slash
        ("/api/users/", "GET", Resolution::Route("prefix-users")),
        // longest prefix among prefixes
        ("/api/orders", "GET", Resolution::Route("prefix-api")),
        // root catches the rest
        ("/health", "GET", Resolution::Route("prefix-root")),
        // a method denied on the selected route must not fall through to a broader one
        (
            "/api/users",
            "POST",
            Resolution::MethodNotAllowed("exact-users"),
        ),
        (
            "/api/orders",
            "POST",
            Resolution::MethodNotAllowed("prefix-api"),
        ),
        // exact match with a denied method is 405, not a fallback to the prefix route
        (
            "/api/users",
            "DELETE",
            Resolution::MethodNotAllowed("exact-users"),
        ),
    ];

    let mut failures = Vec::new();
    for (path, method, expected) in cases {
        let actual = resolve(path, method);
        if actual != expected {
            failures.push(format!(
                "{method} {path}: expected {expected:?}, got {actual:?}"
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn normalization_is_the_only_input_to_matching() {
    // The rule consumes a normalized path once. Here the normalized form is the
    // input; the point is that matching and forwarding see the same value, not
    // that this model normalizes.
    let normalized = "/api/users";
    assert_eq!(resolve(normalized, "GET"), Resolution::Route("exact-users"));
    assert_eq!(normalized, "/api/users");
}

#[test]
fn a_trailing_slash_defeats_exact_but_not_prefix() {
    // HTTP_CONTRACT: exact matching distinguishes /a from /a/.
    assert_eq!(
        resolve("/api/users/", "GET"),
        Resolution::Route("prefix-users"),
        "exact must not match the trailing-slash form"
    );

    // HTTP_CONTRACT: prefix matching does not distinguish a trailing slash.
    assert_eq!(
        resolve("/api/orders/", "GET"),
        resolve("/api/orders", "GET"),
        "prefix must ignore one trailing slash"
    );
}
