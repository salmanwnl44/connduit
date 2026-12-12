//! File-descriptor budget for the connection limit.
//!
//! `CONFIGURATION.md` requires rejecting a connection limit that exceeds the
//! validated file-descriptor budget. On Linux the soft `RLIMIT_NOFILE` is read
//! from `/proc/self/limits`. On Windows there is no such limit: sockets are
//! kernel handles, bounded only by memory, so a fixed ceiling applies instead.
//! Elsewhere the detected limit is unknown and only the floor applies.
//!
//! The floor exists because the limit that matters is the one the process runs
//! under, not the one the validating shell had. Rejecting a 1,000-connection
//! configuration because `validate` ran from a shell with `ulimit -n 256` would
//! be wrong when the service unit raises it. The gateway therefore assumes at
//! least [`BUDGET_FLOOR`] descriptors, which is documented in
//! `docs/operations/CONFIG_VALIDATION.md`.
//!
//! # Targets are not in this arithmetic, and must not be put in it
//!
//! An upstream may name several targets, each with its own client. #395
//! claimed that N targets cost N times the descriptors; the claim is false and
//! was retracted. Measurement (#412, recorded in
//! `docs/engineering/TARGET_RESOURCE_COST.md`) found **zero** descriptors per
//! idle per-target client at 1, 16, 64 and 256 clients, and sixteen upstream
//! connections for sixteen targets under traffic whether clients are keyed per
//! upstream or per target. A connection pool dials the target it is asked for
//! and nothing else, so the descriptors upstream traffic spends track the
//! targets **actually dialled** and the requests in flight to them — bounded by
//! `limits.max_in_flight`, a global semaphore — never the number of targets a
//! file configures.
//!
//! [`check`] therefore takes no target count, and adding one would refuse
//! configurations that run comfortably. `validation.rs` pins this: see
//! `the_connection_budget_ignores_how_many_targets_an_upstream_has` and its two
//! neighbours (#397).
//!
//! What this budget does *not* cover is the upstream side of a request: a
//! forwarded request holds a second descriptor, and nothing beyond
//! [`RESERVED_DESCRIPTORS`] is kept for it. That term is the same at one target
//! as at sixteen, so it is not a multi-target question; it is open as #418, and
//! the sizing figure operators need meanwhile is in
//! `docs/operations/CONFIG_VALIDATION.md`.

/// Descriptors reserved for stdio, listeners, and transient files.
pub const RESERVED_DESCRIPTORS: u64 = 32;

/// The minimum descriptor count the gateway assumes regardless of `ulimit`.
pub const BUDGET_FLOOR: u64 = 4096;

/// The number of connections the process can serve with descriptors to spare.
#[must_use]
pub fn fd_budget() -> u64 {
    detected_soft_limit().map_or(BUDGET_FLOOR, |soft| soft.max(BUDGET_FLOOR)) - RESERVED_DESCRIPTORS
}

/// Checks a connection limit against `budget`.
///
/// # Errors
///
/// Returns a message naming both numbers when the limit is too high.
pub fn check(max_connections: usize, budget: u64) -> Result<(), String> {
    let requested = u64::try_from(max_connections).unwrap_or(u64::MAX);

    if requested > budget {
        return Err(format!(
            "{max_connections} connections exceed the file-descriptor budget of {budget}; \
             raise the process descriptor limit or lower this value"
        ));
    }

    Ok(())
}

#[cfg(target_os = "linux")]
fn detected_soft_limit() -> Option<u64> {
    // The line looks like:
    //   Max open files            1048576              1048576              files
    let text = std::fs::read_to_string("/proc/self/limits").ok()?;

    for line in text.lines() {
        let Some(rest) = line.strip_prefix("Max open files") else {
            continue;
        };

        let soft = rest.split_whitespace().next()?;
        return soft.parse().ok();
    }

    None
}

/// The connection ceiling on Windows, where no descriptor limit exists.
///
/// It matches the in-flight ceiling: a configuration cannot usefully accept
/// more connections than it can have requests in flight.
#[cfg(windows)]
pub const WINDOWS_CONNECTION_CEILING: u64 = 1_000_000;

#[cfg(windows)]
fn detected_soft_limit() -> Option<u64> {
    // Reported so that `fd_budget` yields exactly the ceiling.
    Some(WINDOWS_CONNECTION_CEILING + RESERVED_DESCRIPTORS)
}

#[cfg(not(any(target_os = "linux", windows)))]
fn detected_soft_limit() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::{BUDGET_FLOOR, RESERVED_DESCRIPTORS, check, fd_budget};

    #[test]
    fn a_limit_within_the_budget_is_accepted() {
        assert!(check(64, 64).is_ok());
        assert!(check(1, 64).is_ok());
    }

    #[test]
    fn a_limit_above_the_budget_is_rejected_with_both_numbers() {
        let message = check(65, 64).expect_err("65 does not fit in 64");
        assert!(message.contains("65"), "got: {message}");
        assert!(message.contains("64"), "got: {message}");
    }

    /// Windows has no descriptor limit, so the Unix floor must not cap it.
    #[cfg(windows)]
    #[test]
    fn the_windows_budget_is_the_documented_ceiling() {
        assert_eq!(fd_budget(), super::WINDOWS_CONNECTION_CEILING);
        assert!(check(100_000, fd_budget()).is_ok());
        assert!(check(1_000_001, fd_budget()).is_err());
    }

    #[test]
    fn the_detected_budget_never_drops_below_the_floor() {
        assert!(fd_budget() >= BUDGET_FLOOR - RESERVED_DESCRIPTORS);
    }
}
