//! Path-prefix matching and the route table.
//!
//! The contract is `HTTP_CONTRACT.md` §Routing: a prefix matches itself and its
//! descendants **at a segment boundary**, the longest matching prefix wins, and
//! matching is case-sensitive on the raw encoded path.
//!
//! The path arrives as a [`NormalizedPath`], never as
//! a bare string: normalizing
//! once, before routing, is what keeps the route decision and the forwarded
//! target identical. See `docs/operations/PATH_NORMALIZATION.md`.
//!
//! This module is pure: no I/O, no allocation per lookup, and no method
//! awareness. Method policy is applied by the caller.
//!
//! What a route points at is the caller's type, not this module's: [`Route`]
//! is generic over it and nothing here reads it. That is what lets the gateway
//! store an upstream it has already resolved — matching stays a comparison of
//! paths, and the request path gets a handle rather than an identifier it has
//! to look up (#396). The parameter defaults to [`String`], the configured
//! upstream id, so a caller that only needs matching can ignore it.

use http::Method;

pub mod normalize;

pub use normalize::{NormalizedPath, PathError};

/// Returns `true` when `path` is `prefix` itself or a descendant of it.
///
/// A match requires the following character after the prefix to be `/`, so
/// `/api/users` does not match `/api/users-old`.
///
/// The root prefix `/` matches every absolute path. A path that does not begin
/// with `/` never matches, because a request target used for routing is always
/// origin-form.
#[must_use]
pub fn matches_prefix(prefix: &str, path: &str) -> bool {
    if !path.starts_with('/') {
        return false;
    }

    if prefix == "/" {
        return true;
    }

    if !path.starts_with(prefix) {
        return false;
    }

    // Validation rejects non-root prefixes that end in `/`, so this is a
    // defensive branch: the slash is already the segment boundary.
    if prefix.ends_with('/') {
        return true;
    }

    // Exact match, or the next character must begin a new segment. `get` keeps
    // this in-bounds without indexing or panicking.
    path.len() == prefix.len() || path.as_bytes().get(prefix.len()) == Some(&b'/')
}

/// How a route compares the request path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchType {
    /// The path must equal the route path exactly, so `/a` and `/a/` differ.
    Exact,
    /// The path must equal the route path or descend from it at a segment
    /// boundary. A trailing slash does not change a prefix match.
    Prefix,
}

/// One configured route, without any request-specific state.
///
/// `U` is whatever the route points at. Matching reads `path` and
/// `match_type` only, so this module never inspects it and the caller decides
/// what it holds: the configured upstream id by default, or — as the gateway
/// does — a handle resolved once when the state was built, so that forwarding
/// never searches for an upstream per request.
#[derive(Debug, Clone)]
pub struct Route<U = String> {
    /// Stable identifier from the configuration.
    pub id: String,
    /// Absolute path, matched at a segment boundary or exactly.
    pub path: String,
    /// Whether matching is exact or prefix.
    pub match_type: MatchType,
    /// Whether the matched prefix is removed before forwarding.
    pub strip_prefix: bool,
    /// The upstream that serves this route: its configured identifier, or
    /// whatever the caller resolved that identifier to.
    pub upstream: U,
    /// Methods this route accepts. Never empty for a validated route.
    pub methods: Vec<Method>,
}

impl<U> Route<U> {
    /// Returns `true` when `method` is explicitly allowed by this route.
    ///
    /// The comparison is exact. `HEAD` and `OPTIONS` are never implied by
    /// another method, which keeps route policy explicit.
    #[must_use]
    pub fn allows(&self, method: &Method) -> bool {
        self.methods.contains(method)
    }
}

/// The outcome of matching one request against the route table.
///
/// The caller maps this to a response: `404` for [`RouteMatch::NotFound`], `405`
/// with the `Allow` header for [`RouteMatch::MethodNotAllowed`].
#[derive(Debug)]
pub enum RouteMatch<'a, U = String> {
    /// The path matched and the method is allowed.
    Matched(&'a Route<U>),
    /// No route prefix matched the path.
    NotFound,
    /// The path matched but the method is not allowed.
    ///
    /// `allow` holds exactly the configured methods, for the `Allow` header.
    MethodNotAllowed {
        /// The route whose prefix matched.
        route: &'a Route<U>,
        /// Methods the route accepts, in configuration order.
        allow: &'a [Method],
    },
}

/// Routes ordered so that the longest prefix is considered first.
///
/// The table is built once at startup and is immutable afterwards, so a lookup
/// is a linear scan over a short, pre-sorted list. Duplicate prefixes are
/// impossible here because configuration validation rejects them.
#[derive(Debug, Clone)]
pub struct RouteTable<U = String> {
    routes: Vec<Route<U>>,
}

impl RouteTable {
    /// Builds a table from validated routes that carry their upstream's
    /// configured identifier.
    ///
    /// This is the only constructor that fixes what a route points at, which
    /// is what lets `RouteTable::new(Vec::new())` compile: with the type
    /// parameter otherwise unconstrained, an empty table would have no way to
    /// say what its routes would have pointed at. Resolved upstreams go
    /// through [`RouteTable::with_upstreams`], the same split `HashMap` makes
    /// between `new` and `with_hasher`.
    #[must_use]
    pub fn new(routes: Vec<Route>) -> Self {
        Self::with_upstreams(routes)
    }
}

impl<U> RouteTable<U> {
    /// Builds a table from validated routes pointing at anything.
    ///
    /// Routes are sorted by descending prefix length, so the first match found
    /// by a linear scan is the longest one. The sort is stable, so equal lengths
    /// keep their input order; validation guarantees equal lengths cannot occur.
    #[must_use]
    pub fn with_upstreams(mut routes: Vec<Route<U>>) -> Self {
        // Descending length, so the first match found is the longest one.
        routes.sort_by_key(|route| std::cmp::Reverse(route.path.len()));
        Self { routes }
    }

    /// Returns the route that matches `path`.
    ///
    /// Precedence is exact first, then longest prefix. An exact route beats
    /// every prefix route, even a longer one; among prefixes the longest wins.
    /// Returns `None` when no route matches, which the caller maps to `404`.
    #[must_use]
    pub fn route_for(&self, path: &str) -> Option<&Route<U>> {
        // Exact first: `/a` and `/a/` are different paths, and an exact route
        // is a stronger statement than any prefix.
        if let Some(route) = self
            .routes
            .iter()
            .find(|route| route.match_type == MatchType::Exact && route.path == path)
        {
            return Some(route);
        }

        // The table is sorted by descending length, so the first prefix match is
        // the longest one. A trailing slash in the request is still a boundary.
        self.routes.iter().find(|route| {
            route.match_type == MatchType::Prefix && matches_prefix(&route.path, path)
        })
    }

    /// Resolves a request to a routing outcome.
    ///
    /// Takes the normalized path, so the value used for the route decision is
    /// the same one forwarding will use.
    ///
    /// A path match with a disallowed method is [`RouteMatch::MethodNotAllowed`],
    /// never `NotFound`: the path exists, the method does not.
    #[must_use]
    pub fn resolve(&self, path: &NormalizedPath, method: &Method) -> RouteMatch<'_, U> {
        match self.route_for(path.as_str()) {
            None => RouteMatch::NotFound,
            Some(route) if route.allows(method) => RouteMatch::Matched(route),
            Some(route) => RouteMatch::MethodNotAllowed {
                route,
                allow: &route.methods,
            },
        }
    }

    /// Returns the number of routes in the table.
    #[must_use]
    pub fn len(&self) -> usize {
        self.routes.len()
    }

    /// Returns `true` when the table holds no routes.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use http::Method;

    use super::{MatchType, NormalizedPath, Route, RouteMatch, RouteTable, matches_prefix};

    /// The table from `HTTP_BEHAVIOR.md` §3, verbatim.
    const CONTRACT: &[(&str, &str, bool)] = &[
        ("/api/users", "/api/users", true),
        ("/api/users", "/api/users/7", true),
        ("/api/users", "/api/users-old", false),
        ("/api", "/api/users", true),
        ("/api", "/apix", false),
    ];

    fn path(raw: &str) -> NormalizedPath {
        NormalizedPath::parse(raw).expect("the test path is valid")
    }

    fn route(id: &str, path: &str) -> Route {
        Route {
            id: id.to_owned(),
            path: path.to_owned(),
            match_type: MatchType::Prefix,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods: vec![Method::GET],
        }
    }

    fn exact(id: &str, path: &str, methods: Vec<Method>) -> Route {
        Route {
            id: id.to_owned(),
            path: path.to_owned(),
            match_type: MatchType::Exact,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods,
        }
    }

    // ---------- prefix matching ----------

    #[test]
    fn matches_the_documented_table() {
        let mut failures = Vec::new();

        for (prefix, path, expected) in CONTRACT {
            let actual = matches_prefix(prefix, path);
            if actual != *expected {
                failures.push(format!(
                    "prefix {prefix:?} path {path:?}: expected {expected}, got {actual}"
                ));
            }
        }

        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn root_prefix_matches_every_absolute_path() {
        for path in ["/", "/api", "/deep/nested/path", "/a?b=c", "/ "] {
            assert!(matches_prefix("/", path), "root must match {path:?}");
        }
    }

    #[test]
    fn root_prefix_rejects_non_absolute_paths() {
        assert!(!matches_prefix("/", "api"));
        assert!(!matches_prefix("/api", "api/users"));
        assert!(!matches_prefix("/api", ""));
    }

    #[test]
    fn matches_the_exact_prefix() {
        assert!(matches_prefix("/api/users", "/api/users"));
        assert!(matches_prefix("/", "/"));
    }

    #[test]
    fn matches_descendants_at_a_segment_boundary() {
        assert!(matches_prefix("/api/users", "/api/users/7"));
        assert!(matches_prefix("/api/users", "/api/users/7/posts"));
        assert!(matches_prefix("/api", "/api/"));
    }

    #[test]
    fn rejects_a_partial_segment() {
        assert!(!matches_prefix("/api/users", "/api/users-old"));
        assert!(!matches_prefix("/api", "/apix"));
        assert!(!matches_prefix("/api/v1", "/api/v2"));
    }

    #[test]
    fn rejects_a_shorter_path() {
        assert!(!matches_prefix("/api/users", "/api"));
        assert!(!matches_prefix("/api", "/"));
    }

    #[test]
    fn is_case_sensitive() {
        assert!(!matches_prefix("/API", "/api/users"));
        assert!(!matches_prefix("/api/Users", "/api/users"));
        assert!(matches_prefix("/API", "/API/users"));
    }

    #[test]
    fn does_not_percent_decode() {
        assert!(!matches_prefix("/api/users", "/api/us%65rs"));
        assert!(matches_prefix("/api/us%65rs", "/api/us%65rs/7"));
    }

    #[test]
    fn a_trailing_slash_prefix_treats_the_slash_as_a_boundary() {
        // Validation rejects such prefixes. If that rule ever relaxes, the
        // matcher must still behave coherently rather than silently failing.
        assert!(matches_prefix("/api/", "/api/users"));
        assert!(matches_prefix("/api/", "/api/"));
        assert!(matches_prefix("/api/", "/api/7"));
        assert!(!matches_prefix("/api/", "/apix"));
    }

    // ---------- route table ----------

    #[test]
    fn selects_the_longest_matching_prefix() {
        let table = RouteTable::new(vec![
            route("root", "/"),
            route("api", "/api"),
            route("users", "/api/users"),
        ]);

        assert_eq!(
            table
                .route_for("/api/users/7")
                .map(|route| route.id.as_str()),
            Some("users")
        );
        assert_eq!(
            table
                .route_for("/api/orders")
                .map(|route| route.id.as_str()),
            Some("api")
        );
        assert_eq!(
            table.route_for("/health").map(|route| route.id.as_str()),
            Some("root")
        );
    }

    #[test]
    fn input_order_does_not_change_the_result() {
        let ascending = RouteTable::new(vec![
            route("root", "/"),
            route("api", "/api"),
            route("users", "/api/users"),
        ]);
        let descending = RouteTable::new(vec![
            route("users", "/api/users"),
            route("api", "/api"),
            route("root", "/"),
        ]);

        for path in ["/api/users/7", "/api/orders", "/health", "/"] {
            assert_eq!(
                ascending.route_for(path).map(|route| route.id.as_str()),
                descending.route_for(path).map(|route| route.id.as_str()),
                "path {path} must resolve identically regardless of input order"
            );
        }
    }

    #[test]
    fn an_exact_match_beats_its_parent() {
        let table = RouteTable::new(vec![route("api", "/api"), route("users", "/api/users")]);

        assert_eq!(
            table.route_for("/api/users").map(|route| route.id.as_str()),
            Some("users")
        );
    }

    #[test]
    fn returns_none_when_no_route_matches() {
        let table = RouteTable::new(vec![route("api", "/api")]);

        assert!(table.route_for("/other").is_none());
        assert!(table.route_for("/apix").is_none());
    }

    #[test]
    fn an_empty_table_matches_nothing() {
        let table = RouteTable::new(Vec::new());

        assert!(table.is_empty());
        assert_eq!(table.len(), 0);
        assert!(table.route_for("/").is_none());
    }

    #[test]
    fn reports_its_size() {
        let table = RouteTable::new(vec![route("api", "/api"), route("root", "/")]);

        assert_eq!(table.len(), 2);
        assert!(!table.is_empty());
    }

    // ---------- exact matching ----------

    #[test]
    fn an_exact_route_matches_only_its_own_path() {
        let table = RouteTable::new(vec![exact("a", "/a", vec![Method::GET])]);

        assert_eq!(
            table.route_for("/a").map(|route| route.id.as_str()),
            Some("a")
        );
        // A trailing slash is a different path for exact matching.
        assert!(table.route_for("/a/").is_none());
        assert!(table.route_for("/a/b").is_none());
    }

    #[test]
    fn an_exact_route_beats_a_longer_prefix() {
        let table = RouteTable::new(vec![
            route("prefix", "/a/b/c"),
            exact("exact", "/a", vec![Method::GET]),
        ]);

        assert_eq!(
            table.route_for("/a").map(|route| route.id.as_str()),
            Some("exact")
        );
        assert_eq!(
            table.route_for("/a/b/c").map(|route| route.id.as_str()),
            Some("prefix")
        );
    }

    #[test]
    fn a_prefix_ignores_a_request_trailing_slash() {
        let table = RouteTable::new(vec![route("a", "/a")]);

        assert_eq!(
            table.route_for("/a").map(|route| route.id.as_str()),
            Some("a")
        );
        assert_eq!(
            table.route_for("/a/").map(|route| route.id.as_str()),
            Some("a")
        );
    }

    #[test]
    fn an_exact_route_denies_a_method_without_falling_through() {
        // The prefix allows POST; the exact route does not. The exact match is
        // the path decision, so POST is 405 rather than falling through.
        let table = RouteTable::new(vec![
            route("prefix", "/a"),
            exact("exact", "/a", vec![Method::GET]),
        ]);

        match table.resolve(&path("/a"), &Method::POST) {
            RouteMatch::MethodNotAllowed { route, allow } => {
                assert_eq!(route.id, "exact");
                assert_eq!(allow, [Method::GET]);
            }
            other => panic!("expected 405 from the exact route, got {other:?}"),
        }

        match table.resolve(&path("/a"), &Method::GET) {
            RouteMatch::Matched(route) => assert_eq!(route.id, "exact"),
            other => panic!("expected the exact route, got {other:?}"),
        }
    }

    // ---------- method decision ----------

    fn table_with(methods: Vec<Method>) -> RouteTable {
        RouteTable::new(vec![Route {
            id: "api".to_owned(),
            path: "/api".to_owned(),
            match_type: MatchType::Prefix,
            strip_prefix: false,
            upstream: "upstream".to_owned(),
            methods,
        }])
    }

    #[test]
    fn a_matching_path_with_an_allowed_method_is_matched() {
        let table = table_with(vec![Method::GET, Method::POST]);

        match table.resolve(&path("/api/users"), &Method::GET) {
            RouteMatch::Matched(route) => assert_eq!(route.id, "api"),
            other => panic!("expected Matched, got {other:?}"),
        }
    }

    #[test]
    fn no_matching_path_is_not_found() {
        let table = table_with(vec![Method::GET]);

        assert!(matches!(
            table.resolve(&path("/other"), &Method::GET),
            RouteMatch::NotFound
        ));
    }

    #[test]
    fn a_matching_path_with_a_denied_method_is_method_not_allowed() {
        let table = table_with(vec![Method::GET, Method::POST]);

        match table.resolve(&path("/api/users"), &Method::DELETE) {
            RouteMatch::MethodNotAllowed { route, allow } => {
                assert_eq!(route.id, "api");
                assert_eq!(allow, [Method::GET, Method::POST]);
            }
            other => panic!("expected MethodNotAllowed, got {other:?}"),
        }
    }

    #[test]
    fn a_denied_method_is_405_not_404() {
        let table = table_with(vec![Method::GET]);

        // The path exists, so this must not be reported as a missing route.
        assert!(!matches!(
            table.resolve(&path("/api/users"), &Method::PUT),
            RouteMatch::NotFound
        ));
    }

    #[test]
    fn the_allow_list_holds_exactly_the_configured_methods() {
        let table = table_with(vec![Method::GET]);

        match table.resolve(&path("/api"), &Method::POST) {
            RouteMatch::MethodNotAllowed { allow, .. } => {
                assert_eq!(allow, [Method::GET], "HEAD and OPTIONS must not be implied");
            }
            other => panic!("expected MethodNotAllowed, got {other:?}"),
        }
    }

    #[test]
    fn head_is_not_implied_by_get() {
        let table = table_with(vec![Method::GET]);

        assert!(matches!(
            table.resolve(&path("/api"), &Method::HEAD),
            RouteMatch::MethodNotAllowed { .. }
        ));
    }

    #[test]
    fn options_is_not_implied() {
        let table = table_with(vec![Method::GET, Method::POST]);

        assert!(matches!(
            table.resolve(&path("/api"), &Method::OPTIONS),
            RouteMatch::MethodNotAllowed { .. }
        ));
    }

    #[test]
    fn method_matching_is_case_sensitive() {
        let table = table_with(vec![Method::GET]);

        // `Method::from_bytes(b"get")` is a legitimate extension method, but it
        // is not `GET`.
        let lowercase = Method::from_bytes(b"get").expect("extension method parses");
        assert!(matches!(
            table.resolve(&path("/api"), &lowercase),
            RouteMatch::MethodNotAllowed { .. }
        ));
    }

    #[test]
    fn resolve_uses_the_longest_prefix_before_checking_the_method() {
        let table = RouteTable::new(vec![
            Route {
                id: "api".to_owned(),
                path: "/api".to_owned(),
                match_type: MatchType::Prefix,
                strip_prefix: false,
                upstream: "upstream".to_owned(),
                methods: vec![Method::GET],
            },
            Route {
                id: "users".to_owned(),
                path: "/api/users".to_owned(),
                match_type: MatchType::Prefix,
                strip_prefix: false,
                upstream: "upstream".to_owned(),
                methods: vec![Method::POST],
            },
        ]);

        // `/api` would allow GET, but the longer `/api/users` wins and denies it.
        match table.resolve(&path("/api/users"), &Method::GET) {
            RouteMatch::MethodNotAllowed { route, .. } => assert_eq!(route.id, "users"),
            other => panic!("expected MethodNotAllowed for the longer route, got {other:?}"),
        }
    }
}
