//! Best-effort source locations for semantic validation errors.
//!
//! Parse errors already carry a line and column from the TOML parser. Semantic
//! errors are raised after deserialization, when the document's positions are
//! gone. This module attaches a line only when the field's key appears exactly
//! once in the file.
//!
//! The restriction is deliberate. `address` appears in both `[[listeners]]` and
//! `[admin]`, so guessing would point an operator at the wrong table. A missing
//! line is a smaller problem than a misleading one, and the field path is
//! always exact.

/// Returns the 1-based line where `field`'s key is assigned, if unambiguous.
///
/// `field` is a dotted path such as `routes[0].match.path`; only the final key
/// is used, because the TOML document does not expose the rest.
#[must_use]
pub fn line_of(source: &str, field: &str) -> Option<usize> {
    let key = field.rsplit('.').next()?.split('[').next()?;

    if key.is_empty() {
        return None;
    }

    let mut found = None;

    for (index, line) in source.lines().enumerate() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed.strip_prefix(key) else {
            continue;
        };

        if !rest.trim_start().starts_with('=') {
            continue;
        }

        if found.is_some() {
            // The key is used more than once; refuse to guess which one.
            return None;
        }

        found = Some(index + 1);
    }

    found
}

#[cfg(test)]
mod tests {
    use super::line_of;

    const SOURCE: &str = "version = 2\n\n[limits]\nmax_connections = 10\n\n[admin]\naddress = \"127.0.0.1:1\"\n\n[[listeners]]\naddress = \"127.0.0.1:2\"\n";

    #[test]
    fn a_unique_key_reports_its_line() {
        assert_eq!(line_of(SOURCE, "limits.max_connections"), Some(4));
        assert_eq!(line_of(SOURCE, "version"), Some(1));
    }

    #[test]
    fn a_repeated_key_reports_nothing() {
        // `address` appears under both `[admin]` and `[[listeners]]`.
        assert_eq!(line_of(SOURCE, "admin.address"), None);
    }

    #[test]
    fn a_key_that_is_not_assigned_reports_nothing() {
        assert_eq!(line_of(SOURCE, "upstreams[0].targets"), None);
        assert_eq!(line_of(SOURCE, ""), None);
    }

    #[test]
    fn a_comment_is_not_mistaken_for_a_field() {
        let source = "# version = 2\nversion = 3\n";
        assert_eq!(line_of(source, "version"), Some(2));
    }
}
