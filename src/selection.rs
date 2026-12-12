//! Round-robin target selection.
//!
//! One rotation cursor per upstream, shared by every request that upstream
//! serves. Two upstreams rotate independently; two concurrent requests to the
//! same upstream take consecutive positions.
//!
//! # What this does not do
//!
//! Selection has no notion of health. A target that is down keeps its share of
//! the rotation until 0.4.0 adds health checking, so with `N` targets and one
//! down roughly `1/N` of requests fail. That is a documented limitation of
//! 0.3.0 rather than an oversight here, and it is why the release is called
//! static redundancy rather than failover.
//!
//! The one mitigation that exists is for a *connect* failure: it fails over to
//! another target once, under the limits in ADR-0022. [`Chosen::failover`]
//! names that target; the handler decides when to ask for one. A target that
//! accepts a connection and then stalls is not failed over.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::config::{ValidatedTarget, ValidatedUpstream};

/// The position in a rotation of `len` targets for a given counter value.
///
/// Split out from [`Cursor::next`] so the wrap can be tested. A `usize`
/// counter wraps after 2^64 increments on a 64-bit target, and
/// `AtomicUsize::fetch_add` wraps rather than panicking, so the sequence
/// continues correctly across the boundary except for one step: the position
/// after `usize::MAX` is `0`, which repeats an index whenever `len` does not
/// divide 2^64. One repeated target once per 2^64 requests is not worth
/// guarding against, but it is worth knowing that is what happens.
fn index_for(counter: usize, len: usize) -> Option<usize> {
    if len == 0 {
        return None;
    }

    Some(counter % len)
}

/// A rotation cursor for one upstream.
#[derive(Debug, Default)]
pub struct Cursor(AtomicUsize);

impl Cursor {
    /// The next position in a rotation of `len` targets.
    ///
    /// `None` when `len` is zero. Every other value is a valid index.
    ///
    /// The increment is [`Ordering::Relaxed`] because the counter is a
    /// fairness heuristic and nothing else reads it. No state is published
    /// through it and no decision depends on seeing another thread's increment,
    /// so a stronger ordering would buy nothing but contention. What `Relaxed`
    /// costs is that two simultaneous requests may not take positions in the
    /// order they arrived -- which is not a property round-robin promises.
    pub fn next(&self, len: usize) -> Option<usize> {
        index_for(self.0.fetch_add(1, Ordering::Relaxed), len)
    }
}

/// Rotation cursors for every upstream, by identifier.
///
/// Built once from the validated configuration, so every upstream a request
/// can reach has a cursor.
#[derive(Debug)]
pub struct Rotation {
    cursors: HashMap<String, Cursor>,
}

impl Rotation {
    /// Builds a cursor for each upstream.
    #[must_use]
    pub fn for_upstreams(upstreams: &[ValidatedUpstream]) -> Self {
        Self {
            cursors: upstreams
                .iter()
                .map(|upstream| (upstream.id.clone(), Cursor::default()))
                .collect(),
        }
    }

    /// The next target for `upstream`, in rotation.
    ///
    /// `None` when the upstream has no targets, which validation prevents, or
    /// when it has no cursor. The second case is unreachable through the
    /// gateway: cursors are built from the same configuration the request
    /// resolves its upstream from. A caller that assembles state by hand can
    /// reach it, and gets `None` rather than a panic or a silent fallback to
    /// the first target -- a fallback would turn a build mistake into traffic
    /// quietly pinned to one target.
    #[must_use]
    pub fn choose<'a>(&self, upstream: &'a ValidatedUpstream) -> Option<Chosen<'a>> {
        let cursor = self.cursors.get(&upstream.id)?;
        let position = cursor.next(upstream.targets.len())?;
        let target = upstream.targets.get(position)?;

        Some(Chosen {
            upstream,
            target,
            position,
        })
    }
}

/// One target picked for one attempt, with the upstream it was picked from.
///
/// Carrying the upstream and the position is what lets [`Chosen::failover`]
/// name a *different* target without being handed one. No caller can pair a
/// position with the wrong target list, because no caller writes either.
#[derive(Debug, Clone, Copy)]
pub struct Chosen<'a> {
    upstream: &'a ValidatedUpstream,
    target: &'a ValidatedTarget,
    position: usize,
}

impl<'a> Chosen<'a> {
    /// The target to dial.
    #[must_use]
    pub fn target(&self) -> &'a ValidatedTarget {
        self.target
    }

    /// The target to try when this one refused the connection, or `None` when
    /// the upstream has no other target.
    ///
    /// ADR-0022 allows one such attempt, for a connect failure only, and
    /// inside the single-attempt budget ADR-0012 fixed. Deciding *whether* to
    /// fail over is the handler's; this answers only *where to*.
    ///
    /// It returns the positional successor rather than the next value of the
    /// rotation cursor, for two reasons. The successor is always a different
    /// target, whereas the shared cursor can hand back the one that just
    /// failed if another request incremented it in between -- and trying
    /// somewhere else is the entire point. And it leaves the cursor untouched,
    /// so one fail-over does not shift the rotation for every request behind
    /// it.
    ///
    /// Nothing about the request reaches this decision (DESIGN section 12.1:
    /// never select an upstream from request-controlled host or URL data). The
    /// successor of a position in a configured list is all it reads.
    #[must_use]
    pub fn failover(&self) -> Option<Chosen<'a>> {
        let len = self.upstream.targets.len();
        if len < 2 {
            return None;
        }

        // `position` indexes `targets`, so it is below `len` and the increment
        // cannot overflow.
        let position = (self.position + 1) % len;
        let target = self.upstream.targets.get(position)?;

        Some(Chosen {
            upstream: self.upstream,
            target,
            position,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, Rotation, index_for};
    use crate::config::{ValidatedTarget, ValidatedUpstream};
    use std::sync::atomic::AtomicUsize;
    use std::time::Duration;

    fn upstream(id: &str, urls: &[&str]) -> ValidatedUpstream {
        ValidatedUpstream {
            id: id.to_owned(),
            targets: urls
                .iter()
                .map(|url| ValidatedTarget {
                    url: url::Url::parse(url).expect("the test target parses"),
                    ca: None,
                })
                .collect(),
            preserve_host: false,
            max_in_flight: None,
            queue_wait: Duration::ZERO,
        }
    }

    fn chosen(rotation: &Rotation, upstream: &ValidatedUpstream, count: usize) -> Vec<String> {
        (0..count)
            .map(|_| {
                rotation
                    .choose(upstream)
                    .expect("a target is chosen")
                    .target()
                    .url
                    .to_string()
            })
            .collect()
    }

    #[test]
    fn every_target_is_visited_in_document_order() {
        let upstream = upstream(
            "api",
            &["http://a.test/", "http://b.test/", "http://c.test/"],
        );
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        // Two full laps: the order repeats rather than drifting.
        assert_eq!(
            chosen(&rotation, &upstream, 6),
            vec![
                "http://a.test/",
                "http://b.test/",
                "http://c.test/",
                "http://a.test/",
                "http://b.test/",
                "http://c.test/",
            ]
        );
    }

    #[test]
    fn two_upstreams_rotate_independently() {
        let upstreams = vec![
            upstream("first", &["http://a.test/", "http://b.test/"]),
            upstream("second", &["http://c.test/", "http://d.test/"]),
        ];
        let rotation = Rotation::for_upstreams(&upstreams);
        let (first, second) = (&upstreams[0], &upstreams[1]);

        // Interleaved, so a single shared cursor would show up as the second
        // upstream starting at its second target.
        assert_eq!(chosen(&rotation, first, 1), vec!["http://a.test/"]);
        assert_eq!(chosen(&rotation, second, 1), vec!["http://c.test/"]);
        assert_eq!(chosen(&rotation, first, 1), vec!["http://b.test/"]);
        assert_eq!(chosen(&rotation, second, 1), vec!["http://d.test/"]);
    }

    #[test]
    fn a_single_target_is_always_chosen() {
        let upstream = upstream("api", &["http://only.test/"]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        assert_eq!(
            chosen(&rotation, &upstream, 3),
            vec![
                "http://only.test/",
                "http://only.test/",
                "http://only.test/"
            ]
        );
    }

    #[test]
    fn an_upstream_with_no_targets_chooses_nothing() {
        // Validation never produces this, but the field is public.
        let upstream = upstream("empty", &[]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        assert!(rotation.choose(&upstream).is_none());
    }

    #[test]
    fn an_upstream_without_a_cursor_chooses_nothing() {
        // Hand-assembled state: the rotation knows nothing about this
        // upstream. `None` beats falling back to the first target, which would
        // pin traffic to one target without saying so.
        let known = upstream("known", &["http://a.test/"]);
        let unknown = upstream("unknown", &["http://b.test/"]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&known));

        assert!(rotation.choose(&unknown).is_none());
    }

    #[test]
    fn the_counter_wraps_without_leaving_the_rotation() {
        // The step across the boundary: `usize::MAX % 3` is 0 on a 64-bit
        // target and the next counter value is 0, which repeats index 0. The
        // rotation stays valid either side of it.
        assert_eq!(index_for(usize::MAX - 1, 3), Some((usize::MAX - 1) % 3));
        assert_eq!(index_for(usize::MAX, 3), Some(usize::MAX % 3));
        assert_eq!(index_for(0, 3), Some(0));
    }

    #[test]
    fn a_rotation_of_nothing_has_no_position() {
        assert_eq!(index_for(0, 0), None);
        assert_eq!(index_for(usize::MAX, 0), None);
    }

    /// The URL of the target a fail-over would move to, or `None`.
    fn failover_from(rotation: &Rotation, upstream: &ValidatedUpstream) -> Option<String> {
        rotation
            .choose(upstream)
            .expect("a target is chosen")
            .failover()
            .map(|next| next.target().url.to_string())
    }

    #[test]
    fn a_failover_moves_to_the_next_target() {
        let upstream = upstream(
            "api",
            &["http://a.test/", "http://b.test/", "http://c.test/"],
        );
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        // One call per `choose`, so the position advances with the rotation:
        // a fails over to b, b to c, and c wraps to a.
        assert_eq!(
            failover_from(&rotation, &upstream).as_deref(),
            Some("http://b.test/")
        );
        assert_eq!(
            failover_from(&rotation, &upstream).as_deref(),
            Some("http://c.test/")
        );
        assert_eq!(
            failover_from(&rotation, &upstream).as_deref(),
            Some("http://a.test/")
        );
    }

    #[test]
    fn a_failover_never_names_the_target_it_came_from() {
        // The property the handler depends on: ADR-0022 permits one attempt
        // elsewhere, and an attempt against the target that just refused the
        // connection would spend the budget on a certain second failure.
        let upstream = upstream("api", &["http://a.test/", "http://b.test/"]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        for _ in 0..4 {
            let chosen = rotation.choose(&upstream).expect("a target is chosen");
            let next = chosen.failover().expect("a second target exists");

            assert_ne!(chosen.target().url, next.target().url);
        }
    }

    #[test]
    fn a_failover_does_not_disturb_the_rotation() {
        // The successor is computed, not drawn from the cursor, so asking for
        // one leaves the sequence the next request sees unchanged.
        let upstream = upstream("api", &["http://a.test/", "http://b.test/"]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        let first = rotation.choose(&upstream).expect("a target is chosen");
        assert_eq!(first.target().url.as_str(), "http://a.test/");
        let _ = first.failover().expect("a second target exists");

        assert_eq!(
            chosen(&rotation, &upstream, 2),
            vec!["http://b.test/", "http://a.test/"]
        );
    }

    #[test]
    fn a_single_target_has_nowhere_to_fail_over_to() {
        // This is what keeps the one-target gateway behaving as it did before
        // ADR-0022: a refused connection is answered, not retried.
        let upstream = upstream("api", &["http://only.test/"]);
        let rotation = Rotation::for_upstreams(std::slice::from_ref(&upstream));

        assert_eq!(failover_from(&rotation, &upstream), None);
    }

    #[test]
    fn a_cursor_hands_out_consecutive_positions() {
        let cursor = Cursor::default();

        assert_eq!(
            (0..5)
                .map(|_| cursor.next(3).expect("a position"))
                .collect::<Vec<_>>(),
            vec![0, 1, 2, 0, 1]
        );
    }

    /// The wrap through a real cursor, not through [`index_for`] alone:
    /// `fetch_add` wraps rather than failing, so the rotation continues across
    /// the boundary. The counter is seeded next to it because no test can
    /// drive a cursor 2^64 steps, which is also why this one reaches for the
    /// private field: there is no public path to the state under test.
    #[test]
    fn a_cursor_at_the_wrap_keeps_rotating() {
        let cursor = Cursor(AtomicUsize::new(usize::MAX - 1));

        assert_eq!(
            (0..4)
                .map(|_| cursor.next(3).expect("a position"))
                .collect::<Vec<_>>(),
            // The expected values are written as the arithmetic rather than
            // as digits so a 32-bit target asserts its own boundary.
            vec![(usize::MAX - 1) % 3, usize::MAX % 3, 0, 1]
        );
    }
}
