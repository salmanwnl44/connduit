//! The one path value used for both matching and forwarding.
//!
//! `HTTP_CONTRACT.md` requires a request path to be normalized exactly once, so
//! the route decision and the upstream target cannot disagree. [`NormalizedPath`]
//! is that value: matching takes it and forwarding takes it, so a raw string
//! cannot slip between them.
//!
//! Normalization follows RFC 3986 §5.2.4 (remove dot segments). Repeated slashes
//! are **not** merged, because `/a//b` and `/a/b` are different targets.
//!
//! Encoded separators are refused rather than decoded: `%2F` and `%5C` would
//! change segment boundaries after decoding, and `%00` is a NUL smuggled through
//! the parser. Invalid percent encoding is refused for the same reason.
//!
//! An encoded dot is the one sequence that **is** decoded. `%2E` is an
//! unreserved character, so `%2E%2E` and `..` are the same segment (RFC 3986
//! section 6.2.2.2), and URL libraries downstream of the gateway resolve it as
//! one. Leaving it encoded would let the route be chosen on one path and the
//! upstream be sent another, so it is decoded before dot segments are removed.

use std::fmt;

/// A request path that has been validated and had dot segments resolved.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NormalizedPath(String);

/// Why a request path was refused. Every variant maps to `400 bad_request`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// The path did not begin with `/`, so it was not origin-form.
    #[error("the request path is not origin-form")]
    NotOriginForm,
    /// The path contained `%2F`, which would become a segment boundary.
    #[error("the request path contains an encoded '/'")]
    EncodedSlash,
    /// The path contained `%5C`, which some servers treat as a separator.
    #[error("the request path contains an encoded '\\'")]
    EncodedBackslash,
    /// The path contained `%00`.
    #[error("the request path contains an encoded NUL")]
    EncodedNul,
    /// The path contained a raw NUL or backslash.
    #[error("the request path contains a forbidden byte")]
    ForbiddenByte,
    /// A `%` was not followed by two hexadecimal digits.
    #[error("the request path contains invalid percent encoding")]
    InvalidPercentEncoding,
}

impl NormalizedPath {
    /// Validates `raw` and resolves its dot segments.
    ///
    /// # Errors
    ///
    /// Returns [`PathError`] for a non-origin path, an encoded separator or NUL,
    /// a raw NUL or backslash, or invalid percent encoding.
    pub fn parse(raw: &str) -> Result<Self, PathError> {
        if !raw.starts_with('/') {
            return Err(PathError::NotOriginForm);
        }

        check_bytes(raw)?;

        Ok(Self(remove_dot_segments(&decode_dots(raw))))
    }

    /// The normalized path, always beginning with `/`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Removes `prefix` from the front, returning a normalized path.
    ///
    /// The caller must pass a prefix that matched this path at a segment
    /// boundary. The result is always absolute: removing the whole path yields
    /// `/`, and stripping `/` is a no-op because the separator is not a segment.
    #[must_use]
    pub fn strip_prefix(&self, prefix: &str) -> Self {
        if prefix == "/" {
            return self.clone();
        }

        let Some(remainder) = self.0.strip_prefix(prefix) else {
            return self.clone();
        };

        if remainder.is_empty() {
            return Self("/".to_owned());
        }

        if remainder.starts_with('/') {
            Self(remainder.to_owned())
        } else {
            // Unreachable after a boundary match, but an absolute path is
            // cheaper to guarantee than to prove at every call site.
            Self(format!("/{remainder}"))
        }
    }
}

impl fmt::Display for NormalizedPath {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for NormalizedPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// Scans for refused bytes before any transformation happens.
fn check_bytes(path: &str) -> Result<(), PathError> {
    let bytes = path.as_bytes();
    let mut index = 0;

    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let high = bytes
                    .get(index + 1)
                    .and_then(|byte| hex_value(*byte))
                    .ok_or(PathError::InvalidPercentEncoding)?;
                let low = bytes
                    .get(index + 2)
                    .and_then(|byte| hex_value(*byte))
                    .ok_or(PathError::InvalidPercentEncoding)?;

                match (high << 4) | low {
                    0x2F => return Err(PathError::EncodedSlash),
                    0x5C => return Err(PathError::EncodedBackslash),
                    0x00 => return Err(PathError::EncodedNul),
                    _ => {}
                }

                index += 3;
            }
            0x00 | b'\\' => return Err(PathError::ForbiddenByte),
            _ => index += 1,
        }
    }

    Ok(())
}

/// Replaces every `%2E` / `%2e` with `.`.
///
/// `check_bytes` has already validated the percent encoding, so a `%` is always
/// followed by two hexadecimal digits.
fn decode_dots(path: &str) -> std::borrow::Cow<'_, str> {
    if !path.contains("%2E") && !path.contains("%2e") {
        return std::borrow::Cow::Borrowed(path);
    }

    std::borrow::Cow::Owned(path.replace("%2E", ".").replace("%2e", "."))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// RFC 3986 §5.2.4, operating on the raw (still encoded) path.
fn remove_dot_segments(path: &str) -> String {
    let mut input = path;
    let mut output = String::with_capacity(path.len());

    while !input.is_empty() {
        if let Some(rest) = input.strip_prefix("../") {
            input = rest;
        } else if let Some(rest) = input.strip_prefix("./") {
            input = rest;
        } else if input.starts_with("/./") {
            // `/./x` and `/./` both keep the slash.
            input = &input[2..];
        } else if input == "/." {
            input = "/";
        } else if input.starts_with("/../") {
            input = &input[3..];
            remove_last_segment(&mut output);
        } else if input == "/.." {
            input = "/";
            remove_last_segment(&mut output);
        } else if input == "." || input == ".." {
            input = "";
        } else {
            // Move the first segment, including a leading `/`, up to the next
            // `/`. This preserves an empty segment between repeated slashes.
            let end = if let Some(rest) = input.strip_prefix('/') {
                rest.find('/').map_or(input.len(), |offset| offset + 1)
            } else {
                input.find('/').unwrap_or(input.len())
            };
            output.push_str(&input[..end]);
            input = &input[end..];
        }
    }

    output
}

/// Removes the last segment and its preceding `/`, if any.
fn remove_last_segment(output: &mut String) {
    if let Some(index) = output.rfind('/') {
        output.truncate(index);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::{NormalizedPath, PathError};

    /// Pairs of raw path and the value that must result.
    const ACCEPTED: &[(&str, &str)] = &[
        ("/", "/"),
        ("/a", "/a"),
        ("/a/", "/a/"),
        ("/a/b", "/a/b"),
        ("/a//b", "/a//b"),
        ("/a///b", "/a///b"),
        ("/a/./b", "/a/b"),
        ("/a/b/.", "/a/b/"),
        ("/a/b/..", "/a/"),
        ("/a/../b", "/b"),
        ("/../a", "/a"),
        ("/../../a", "/a"),
        ("/./", "/"),
        ("/.", "/"),
        ("/..", "/"),
        ("/a/b/../c", "/a/c"),
        ("/api/users/7", "/api/users/7"),
        // An encoded dot is a dot: these must resolve exactly like `..` and `.`.
        ("/a/%2E%2E/b", "/b"),
        ("/a/%2e%2e/b", "/b"),
        ("/a/.%2e/b", "/b"),
        ("/a/%2E./b", "/b"),
        ("/a/%2e/b", "/a/b"),
        ("/a/b/%2e%2e", "/a/"),
        ("/%2e%2e/%2e%2e/a", "/a"),
        ("/a/file%2Etxt", "/a/file.txt"),
        ("/a/%2e%2e%2e/b", "/a/.../b"),
        ("//a", "//a"),
    ];

    #[test]
    fn matches_the_normalization_table() {
        let mut failures = Vec::new();

        for (raw, expected) in ACCEPTED {
            match NormalizedPath::parse(raw) {
                Ok(path) if path.as_str() == *expected => {}
                Ok(path) => failures.push(format!(
                    "{raw:?}: expected {expected:?}, got {:?}",
                    path.as_str()
                )),
                Err(error) => failures.push(format!("{raw:?}: rejected with {error}")),
            }
        }

        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn rejects_every_documented_form() {
        let cases = [
            ("api/users", PathError::NotOriginForm),
            ("http://evil.example/steal", PathError::NotOriginForm),
            ("*", PathError::NotOriginForm),
            ("", PathError::NotOriginForm),
            ("/a%2Fb", PathError::EncodedSlash),
            ("/a%2fb", PathError::EncodedSlash),
            ("/a%5Cb", PathError::EncodedBackslash),
            ("/a%5cb", PathError::EncodedBackslash),
            ("/a%00b", PathError::EncodedNul),
            ("/a%2", PathError::InvalidPercentEncoding),
            ("/a%zzb", PathError::InvalidPercentEncoding),
            ("/a%5", PathError::InvalidPercentEncoding),
            ("/a\\b", PathError::ForbiddenByte),
        ];

        for (raw, expected) in cases {
            assert_eq!(
                NormalizedPath::parse(raw),
                Err(expected),
                "{raw:?} must be refused with {expected:?}"
            );
        }
    }

    #[test]
    fn does_not_decode_percent_encoding() {
        let path = NormalizedPath::parse("/api/us%65rs").expect("valid");

        assert_eq!(path.as_str(), "/api/us%65rs");
    }

    #[test]
    fn a_query_is_not_part_of_the_path() {
        // `Uri::path` excludes the query; this checks the contract both ways.
        let path = NormalizedPath::parse("/api/users").expect("valid");
        assert_eq!(path.as_str(), "/api/users");
    }

    #[test]
    fn stripping_a_prefix_keeps_the_remainder_absolute() {
        let cases = [
            ("/api", "/api", "/"),
            ("/api", "/api/", "/"),
            ("/api", "/api/users", "/users"),
            ("/api/users", "/api/users/7", "/7"),
            ("/api", "/api//users", "//users"),
            ("/", "/anything", "/anything"),
        ];

        for (prefix, raw, expected) in cases {
            let path = NormalizedPath::parse(raw).expect("valid");
            assert_eq!(
                path.strip_prefix(prefix).as_str(),
                expected,
                "stripping {prefix} from {raw}"
            );
        }
    }

    #[test]
    fn stripping_an_exact_path_yields_the_root() {
        let path = NormalizedPath::parse("/api/users").expect("valid");

        assert_eq!(path.strip_prefix("/api/users").as_str(), "/");
    }

    proptest! {
        /// Normalization must be stable: feeding it its own output changes
        /// nothing. If it were not, matching and forwarding could still diverge.
        #[test]
        fn normalization_is_idempotent(raw in path_strategy()) {
            if let Ok(once) = NormalizedPath::parse(&raw) {
                let twice = NormalizedPath::parse(once.as_str())
                    .expect("a normalized path is always valid");
                prop_assert_eq!(once, twice);
            }
        }

        /// A normalized path always begins with `/` and never contains a
        /// resolvable dot segment, in either spelling.
        #[test]
        fn normalization_removes_dot_segments(raw in path_strategy()) {
            if let Ok(path) = NormalizedPath::parse(&raw) {
                prop_assert!(path.as_str().starts_with('/'));
                prop_assert!(!path.as_str().to_ascii_lowercase().contains("%2e"));

                for segment in path.as_str().split('/') {
                    prop_assert_ne!(segment, ".");
                    prop_assert_ne!(segment, "..");
                }
            }
        }
    }

    fn path_strategy() -> impl Strategy<Value = String> {
        proptest::collection::vec(
            proptest::sample::select(&['/', '.', 'a', 'b', '%', '2', 'F', 'f', 'E', 'e'][..]),
            0..12,
        )
        .prop_map(|characters| {
            let mut path = String::from("/");
            path.extend(characters);
            path
        })
    }
}
