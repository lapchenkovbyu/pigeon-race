//! Race result calculation, as a pure function of the stored facts.
//!
//! Nothing here touches the database or the clock, so every rule in `ASSUMPTIONS.md` is
//! covered by plain unit tests at the bottom of this file. The HTTP handler loads the facts
//! for one race and calls [`compute`].

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use laravel::time::Timestamp;
use serde::Serialize;

/// A race as the club announced it.
#[derive(Debug, Clone)]
pub struct Race {
    pub race_id: String,
    pub release_at: Timestamp,
    pub entries: Vec<Entry>,
    pub distances_m: HashMap<String, f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub ring: String,
    pub loft_id: String,
}

/// One event from a loft timer. `clock` is the timer's own clock, which may be wrong.
#[derive(Debug, Clone)]
pub struct TimerEvent {
    pub timer_id: String,
    pub seq: i64,
    pub clock: Timestamp,
    pub kind: TimerEventKind,
}

#[derive(Debug, Clone)]
pub enum TimerEventKind {
    Arrival { race_id: String, ring: String },
    PowerOn,
    ClockCheck { true_time: Timestamp },
}

#[derive(Debug, Clone)]
pub struct RingReplacement {
    pub old_ring: String,
    pub new_ring: String,
}

/// The protocol's result row.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placing {
    pub ring: String,
    pub speed_m_per_min: f64,
}

/// An entered bird that has an arrival but no trustworthy result yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Withheld {
    pub ring: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Outcome {
    /// Entered birds that arrived, fastest first.
    pub results: Vec<Placing>,
    /// Entered birds whose first arrival after release cannot be timed yet.
    pub withheld: Vec<Withheld>,
    /// Entered birds with no arrival after release.
    pub not_arrived: Vec<String>,
}

/// Microseconds since the Unix epoch, on the true (judge's) clock.
type Micros = i64;

/// Computes the results of `race` from every stored fact that could affect it.
///
/// `timer_events` must hold the full history of each timer that recorded an arrival for
/// this race (power_on and clock_check events of other days included), because the clock
/// offset of an arrival depends on the timer's earlier and later events.
pub fn compute(race: &Race, timer_events: &[TimerEvent], replacements: &[RingReplacement]) -> Outcome {
    let release = race.release_at.as_microsecond();
    let timed = true_times(timer_events);
    let owner = ring_owners(&race.entries, replacements);

    // For each entered ring: earliest timed arrival after release, and untimed arrivals.
    let mut first: HashMap<&str, Micros> = HashMap::new();
    let mut untimed: HashMap<&str, Vec<&TimedEvent>> = HashMap::new();

    for event in &timed {
        let TimerEventKind::Arrival { race_id, ring } = &event.event.kind else {
            continue;
        };
        if race_id != &race.race_id {
            continue;
        }
        let Some(entered) = owner.get(ring.as_str()) else {
            continue; // Not an entered bird (or a ring we cannot map to one).
        };
        match event.time {
            Time::Known(t) if t > release => {
                let best = first.entry(entered).or_insert(t);
                *best = (*best).min(t);
            }
            Time::Known(_) => {} // At or before release: the bird was not flying yet.
            Time::Unknown { .. } => untimed.entry(entered).or_default().push(event),
        }
    }

    let mut outcome = Outcome::default();
    let mut seen = HashSet::new();

    for entry in &race.entries {
        if !seen.insert(entry.ring.as_str()) {
            continue; // Duplicate entry line: the first one counts.
        }
        let ring = entry.ring.as_str();
        let earliest = first.get(ring).copied();

        // An untimed arrival matters only if it could fall after release and before the
        // earliest timed one. Its true time lies between its timed neighbours on the same timer.
        let blocking = untimed.get(ring).into_iter().flatten().find(|event| {
            let Time::Unknown { after, before } = event.time else { return false };
            let could_be_after_release = before.is_none_or(|b| b > release);
            let could_be_earlier = match (after, earliest) {
                (Some(a), Some(e)) => a < e,
                _ => true,
            };
            could_be_after_release && could_be_earlier
        });

        if let Some(event) = blocking {
            outcome.withheld.push(Withheld {
                ring: entry.ring.clone(),
                reason: format!(
                    "arrival on timer {} seq {} follows a power_on with no clock_check yet",
                    event.event.timer_id, event.event.seq
                ),
            });
            continue;
        }

        let Some(arrived) = earliest else {
            outcome.not_arrived.push(entry.ring.clone());
            continue;
        };

        let Some(distance) = race.distances_m.get(&entry.loft_id).copied().filter(|d| *d > 0.0) else {
            outcome.withheld.push(Withheld {
                ring: entry.ring.clone(),
                reason: format!("no distance for loft {}", entry.loft_id),
            });
            continue;
        };

        outcome.results.push(Placing {
            ring: entry.ring.clone(),
            speed_m_per_min: speed_m_per_min(distance, arrived - release),
        });
    }

    outcome.results.sort_by(|a, b| {
        b.speed_m_per_min
            .total_cmp(&a.speed_m_per_min)
            .then_with(|| a.ring.cmp(&b.ring))
    });

    outcome
}

/// Metres per minute, rounded half up to two decimals, with integer arithmetic so that a
/// value like 1234.565 never turns into 1234.56 through binary floating point.
pub fn speed_m_per_min(distance_m: f64, flight_micros: Micros) -> f64 {
    debug_assert!(flight_micros > 0);
    let distance_mm = (distance_m * 1000.0).round() as i128; // `as` saturates, never wraps
    // speed * 100 = distance_mm / 1000 * 60_000_000 / flight_micros * 100
    let denominator = flight_micros as i128;
    let hundredths = distance_mm
        .checked_mul(12_000_000) // 2 * numerator, for half-up rounding
        .and_then(|twice| twice.checked_add(denominator))
        .map(|twice| twice / (2 * denominator));

    // Ingest caps distances far below this; overflow can only mean garbage input.
    hundredths.map_or(f64::MAX, |h| h as f64 / 100.0)
}

#[derive(Debug, Clone, Copy)]
enum Time {
    Known(Micros),
    /// True time unknown; it lies after `after` and before `before` (timed neighbours by seq).
    Unknown { after: Option<Micros>, before: Option<Micros> },
}

#[derive(Debug)]
struct TimedEvent<'a> {
    event: &'a TimerEvent,
    time: Time,
}

/// Turns timer clocks into true times.
///
/// Each timer's events, in seq order, split into segments at every power_on. Before the
/// first power_on the clock is right (offset 0). After
/// a power_on, the first clock_check of that segment gives `true_time - clock`, which holds
/// for the whole segment because the clock runs at the right speed. A segment with no
/// clock_check yet leaves its events untimed.
fn true_times(events: &[TimerEvent]) -> Vec<TimedEvent<'_>> {
    let mut by_timer: BTreeMap<&str, Vec<&TimerEvent>> = BTreeMap::new();
    for event in events {
        by_timer.entry(event.timer_id.as_str()).or_default().push(event);
    }

    let mut out = Vec::with_capacity(events.len());

    for mut timer in by_timer.into_values() {
        timer.sort_by_key(|event| event.seq);
        timer.dedup_by_key(|event| event.seq);

        // Segment number of each event, and the offset of each segment.
        let mut segment_of = Vec::with_capacity(timer.len());
        // Segment 0 is settled: the clock is right until the first power cut, so a clock_check
        // there (a judge's reading a second or two off) does not shift the timer.
        let mut offsets: Vec<Option<Micros>> = vec![Some(0)];
        let mut checked = vec![true];
        for event in &timer {
            if matches!(event.kind, TimerEventKind::PowerOn) {
                offsets.push(None);
                checked.push(false);
            }
            let segment = offsets.len() - 1;
            if let TimerEventKind::ClockCheck { true_time } = &event.kind
                && !checked[segment]
            {
                offsets[segment] = Some(true_time.as_microsecond() - event.clock.as_microsecond());
                checked[segment] = true;
            }
            segment_of.push(segment);
        }

        let known: Vec<Option<Micros>> = timer
            .iter()
            .zip(&segment_of)
            .map(|(event, &segment)| match &event.kind {
                TimerEventKind::ClockCheck { true_time } => Some(true_time.as_microsecond()),
                _ => offsets[segment].map(|offset| event.clock.as_microsecond() + offset),
            })
            .collect();

        for (i, event) in timer.iter().enumerate() {
            let time = match known[i] {
                Some(t) => Time::Known(t),
                None => Time::Unknown {
                    after: known[..i].iter().rev().flatten().next().copied(),
                    before: known[i + 1..].iter().flatten().next().copied(),
                },
            };
            out.push(TimedEvent { event, time });
        }
    }

    out
}

/// Maps every ring that can identify an entered bird to that bird's entered ring.
///
/// An entered ring maps to itself. A ring reachable from it through ring_replaced events
/// (old -> new, chains included) maps to it as well. A ring reachable from two entered
/// birds is ambiguous and maps to neither.
pub(crate) fn ring_owners<'a>(entries: &'a [Entry], replacements: &'a [RingReplacement]) -> HashMap<&'a str, &'a str> {
    let mut next: HashMap<&str, Vec<&str>> = HashMap::new();
    for r in replacements {
        next.entry(r.old_ring.as_str()).or_default().push(r.new_ring.as_str());
    }

    let entered: HashSet<&str> = entries.iter().map(|e| e.ring.as_str()).collect();
    let mut owner: HashMap<&str, &str> = entered.iter().map(|ring| (*ring, *ring)).collect();
    let mut ambiguous: HashSet<&str> = HashSet::new();

    for ring in &entered {
        let mut queue = VecDeque::from([*ring]);
        let mut visited = HashSet::from([*ring]);
        while let Some(current) = queue.pop_front() {
            for &successor in next.get(current).into_iter().flatten() {
                if !visited.insert(successor) || entered.contains(successor) {
                    continue;
                }
                match owner.get(successor) {
                    Some(existing) if existing != ring => {
                        ambiguous.insert(successor);
                    }
                    _ => {
                        owner.insert(successor, ring);
                    }
                }
                queue.push_back(successor);
            }
        }
    }

    for ring in ambiguous {
        owner.remove(ring);
    }

    owner
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn race(entries: &[(&str, &str)], distances: &[(&str, f64)]) -> Race {
        Race {
            race_id: "R1".into(),
            release_at: ts("2026-06-01T07:00:00Z"),
            entries: entries
                .iter()
                .map(|(ring, loft)| Entry { ring: ring.to_string(), loft_id: loft.to_string() })
                .collect(),
            distances_m: distances.iter().map(|(loft, d)| (loft.to_string(), *d)).collect(),
        }
    }

    fn arrival(timer: &str, seq: i64, ring: &str, clock: &str) -> TimerEvent {
        arrival_in(timer, seq, "R1", ring, clock)
    }

    fn arrival_in(timer: &str, seq: i64, race_id: &str, ring: &str, clock: &str) -> TimerEvent {
        TimerEvent {
            timer_id: timer.into(),
            seq,
            clock: ts(clock),
            kind: TimerEventKind::Arrival { race_id: race_id.into(), ring: ring.into() },
        }
    }

    fn power_on(timer: &str, seq: i64, clock: &str) -> TimerEvent {
        TimerEvent { timer_id: timer.into(), seq, clock: ts(clock), kind: TimerEventKind::PowerOn }
    }

    fn clock_check(timer: &str, seq: i64, clock: &str, true_time: &str) -> TimerEvent {
        TimerEvent {
            timer_id: timer.into(),
            seq,
            clock: ts(clock),
            kind: TimerEventKind::ClockCheck { true_time: ts(true_time) },
        }
    }

    fn replaced(old: &str, new: &str) -> RingReplacement {
        RingReplacement { old_ring: old.into(), new_ring: new.into() }
    }

    fn placings(outcome: &Outcome) -> Vec<(&str, f64)> {
        outcome.results.iter().map(|p| (p.ring.as_str(), p.speed_m_per_min)).collect()
    }

    #[test]
    fn speed_is_distance_over_minutes_from_release_to_first_arrival() {
        // 60 km in 50 minutes = 1200 m/min.
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "A", "2026-06-01T07:50:00Z")];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn results_are_sorted_fastest_first_with_ring_as_tie_breaker() {
        let race = race(&[("C", "L1"), ("A", "L1"), ("B", "L2")], &[("L1", 60_000.0), ("L2", 90_000.0)]);
        let events = [
            arrival("T1", 1, "C", "2026-06-01T07:50:00Z"),  // 1200
            arrival("T1", 2, "A", "2026-06-01T07:50:00Z"),  // 1200, ring A before C
            arrival("T2", 1, "B", "2026-06-01T08:00:00Z"),  // 1500
        ];

        assert_eq!(
            placings(&compute(&race, &events, &[])),
            [("B", 1500.0), ("A", 1200.0), ("C", 1200.0)]
        );
    }

    #[test]
    fn speed_rounds_half_up_to_two_decimals() {
        // 1000 m in 7 minutes = 142.857... -> 142.86
        assert_eq!(speed_m_per_min(1000.0, 7 * 60_000_000), 142.86);
        // 1234.565 m in 1 minute is exactly halfway -> 1234.57 (floats would give 1234.56)
        assert_eq!(speed_m_per_min(1234.565, 60_000_000), 1234.57);
        // The example in ASSUMPTIONS.md: 75 km in 6400 s = 703.125 -> 703.13.
        assert_eq!(speed_m_per_min(75_000.0, 6_400_000_000), 703.13);
        // Fractional seconds count.
        assert_eq!(speed_m_per_min(1000.0, 59_500_000), 1008.4);
    }

    #[test]
    fn arrivals_before_or_at_release_and_repeat_entries_are_ignored() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "A", "2026-06-01T06:30:00Z"), // before release (still at home)
            arrival("T1", 2, "A", "2026-06-01T07:00:00Z"), // exactly at release
            arrival("T1", 3, "A", "2026-06-01T07:50:00Z"), // first real arrival
            arrival("T1", 4, "A", "2026-06-01T07:55:00Z"), // went out and back in
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn first_arrival_is_the_earliest_true_time_not_the_lowest_seq_or_first_received() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        // Two timers saw the bird; input order is shuffled.
        let events = [
            arrival("T2", 9, "A", "2026-06-01T07:55:00Z"),
            arrival("T1", 3, "A", "2026-06-01T07:50:00Z"),
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn only_entered_birds_and_this_race_count() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "X", "2026-06-01T07:40:00Z"),              // not entered
            arrival_in("T1", 2, "R0", "A", "2026-06-01T07:45:00Z"),     // other race
            arrival("T1", 3, "A", "2026-06-01T07:50:00Z"),
        ];

        let outcome = compute(&race, &events, &[]);
        assert_eq!(placings(&outcome), [("A", 1200.0)]);
    }

    #[test]
    fn birds_that_did_not_arrive_are_left_out() {
        let race = race(&[("A", "L1"), ("B", "L1")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "A", "2026-06-01T07:50:00Z")];

        let outcome = compute(&race, &events, &[]);
        assert_eq!(placings(&outcome), [("A", 1200.0)]);
        assert_eq!(outcome.not_arrived, ["B"]);
    }

    #[test]
    fn duplicate_events_do_not_change_the_result() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let once = [arrival("T1", 1, "A", "2026-06-01T07:50:00Z")];
        let twice = [once[0].clone(), once[0].clone()];

        assert_eq!(compute(&race, &once, &[]), compute(&race, &twice, &[]));
    }

    #[test]
    fn clock_is_correct_before_the_first_power_on() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        // seq 1 is before the power_on even though the power_on is listed first.
        let events = [
            power_on("T1", 2, "2000-01-01T00:00:00Z"),
            arrival("T1", 1, "A", "2026-06-01T07:50:00Z"),
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn clock_check_before_any_power_on_does_not_move_a_correct_clock() {
        // The task says the clock is right until the first power cut; a judge reading two
        // seconds apart (reaction time) must not shift every arrival of the season.
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "A", "2026-06-01T07:50:00Z"),
            clock_check("T1", 2, "2026-06-01T09:00:00Z", "2026-06-01T09:00:02Z"),
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn absurd_distance_does_not_overflow() {
        assert_eq!(speed_m_per_min(1e30, 1), f64::MAX);
    }

    #[test]
    fn clock_check_fixes_arrivals_on_both_sides_of_it_after_a_power_on() {
        let race = race(&[("A", "L1"), ("B", "L1")], &[("L1", 60_000.0)]);
        // Power cut at 07:10; clock restarts at 2000-01-01T00:00:00Z, so offset = 07:10 that day.
        let events = [
            power_on("T1", 5, "2000-01-01T00:00:00Z"),
            arrival("T1", 6, "A", "2000-01-01T00:40:00Z"), // true 07:50
            clock_check("T1", 7, "2000-01-01T01:00:00Z", "2026-06-01T08:10:00Z"),
            arrival("T1", 8, "B", "2000-01-01T01:30:00Z"), // true 08:40
        ];

        assert_eq!(
            placings(&compute(&race, &events, &[])),
            [("A", 1200.0), ("B", 600.0)]
        );
    }

    #[test]
    fn each_power_on_starts_a_new_offset() {
        let race = race(&[("A", "L1"), ("B", "L1")], &[("L1", 60_000.0)]);
        let events = [
            power_on("T1", 1, "2000-01-01T00:00:00Z"),
            clock_check("T1", 2, "2000-01-01T00:10:00Z", "2026-06-01T06:10:00Z"), // +offset 06:00
            arrival("T1", 3, "A", "2000-01-01T01:50:00Z"),                       // true 07:50
            power_on("T1", 4, "2000-01-01T00:00:00Z"),
            clock_check("T1", 5, "2000-01-01T00:05:00Z", "2026-06-01T08:05:00Z"), // +offset 08:00
            arrival("T1", 6, "B", "2000-01-01T00:20:00Z"),                       // true 08:20
        ];

        assert_eq!(
            placings(&compute(&race, &events, &[])),
            [("A", 1200.0), ("B", 750.0)]
        );
    }

    #[test]
    fn untimed_arrival_withholds_the_bird_until_the_clock_check_arrives() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let mut events = vec![
            power_on("T1", 5, "2000-01-01T00:00:00Z"),
            arrival("T1", 6, "A", "2000-01-01T00:40:00Z"),
        ];

        let outcome = compute(&race, &events, &[]);
        assert!(outcome.results.is_empty());
        assert_eq!(outcome.withheld.len(), 1);
        assert_eq!(outcome.withheld[0].ring, "A");

        // The late clock_check corrects the answer.
        events.push(clock_check("T1", 7, "2000-01-01T01:00:00Z", "2026-06-01T08:10:00Z"));
        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn untimed_arrival_withholds_even_if_another_timer_has_a_later_timed_arrival() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "Z", "2026-06-01T07:20:00Z"), // timed neighbour before the cut
            power_on("T1", 2, "2000-01-01T00:00:00Z"),
            arrival("T1", 3, "A", "2000-01-01T00:40:00Z"), // untimed, after 07:20
            arrival("T2", 1, "A", "2026-06-01T08:00:00Z"), // timed, but possibly not the first
        ];

        let outcome = compute(&race, &events, &[]);
        assert!(outcome.results.is_empty());
        assert_eq!(outcome.withheld[0].ring, "A");
    }

    #[test]
    fn untimed_arrival_that_must_be_before_release_does_not_block() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            power_on("T1", 1, "2000-01-01T00:00:00Z"),
            arrival("T1", 2, "A", "2000-01-01T00:10:00Z"), // untimed: no clock_check in this segment
            power_on("T1", 3, "2000-01-01T00:00:00Z"),     // timed below: 06:00, so seq 2 was before release
            clock_check("T1", 4, "2000-01-01T00:01:00Z", "2026-06-01T06:01:00Z"),
            arrival("T1", 5, "A", "2000-01-01T01:50:00Z"), // true 07:50
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn untimed_arrival_after_a_timed_first_arrival_does_not_block() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "A", "2026-06-01T07:50:00Z"),
            power_on("T1", 2, "2000-01-01T00:00:00Z"),
            arrival("T1", 3, "A", "2000-01-01T00:40:00Z"), // repeat entry, clock unknown, but after seq 1
        ];

        assert_eq!(placings(&compute(&race, &events, &[])), [("A", 1200.0)]);
    }

    #[test]
    fn replaced_ring_maps_back_to_the_entered_ring() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "A2", "2026-06-01T07:50:00Z")];

        assert!(compute(&race, &events, &[]).results.is_empty(), "unknown ring before ring_replaced");
        assert_eq!(placings(&compute(&race, &events, &[replaced("A", "A2")])), [("A", 1200.0)]);
    }

    #[test]
    fn replacement_chains_are_followed() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "A3", "2026-06-01T07:50:00Z")];
        // Listed out of order on purpose.
        let replacements = [replaced("A2", "A3"), replaced("A", "A2")];

        assert_eq!(placings(&compute(&race, &events, &replacements)), [("A", 1200.0)]);
    }

    #[test]
    fn earlier_ring_of_a_bird_entered_with_its_new_ring_does_not_count() {
        // Entered as A2 after the swap, so a reading of the old ring A is not this bird.
        let race = race(&[("A2", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "A", "2026-06-01T07:40:00Z"),
            arrival("T1", 2, "A2", "2026-06-01T07:50:00Z"),
        ];

        assert_eq!(placings(&compute(&race, &events, &[replaced("A", "A2")])), [("A2", 1200.0)]);
    }

    #[test]
    fn ring_claimed_by_two_entered_birds_counts_for_neither() {
        let race = race(&[("A", "L1"), ("B", "L1")], &[("L1", 60_000.0)]);
        let events = [
            arrival("T1", 1, "X", "2026-06-01T07:50:00Z"),
            arrival("T1", 2, "B", "2026-06-01T08:00:00Z"),
        ];
        let replacements = [replaced("A", "X"), replaced("B", "X")];

        let outcome = compute(&race, &events, &replacements);
        assert_eq!(placings(&outcome), [("B", 1000.0)]);
        assert_eq!(outcome.not_arrived, ["A"]);
    }

    #[test]
    fn replacement_cycles_terminate() {
        let race = race(&[("A", "L1")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "B", "2026-06-01T07:50:00Z")];
        let replacements = [replaced("A", "B"), replaced("B", "A")];

        assert_eq!(placings(&compute(&race, &events, &replacements)), [("A", 1200.0)]);
    }

    #[test]
    fn bird_whose_loft_has_no_distance_is_withheld() {
        let race = race(&[("A", "L9")], &[("L1", 60_000.0)]);
        let events = [arrival("T1", 1, "A", "2026-06-01T07:50:00Z")];

        let outcome = compute(&race, &events, &[]);
        assert!(outcome.results.is_empty());
        assert_eq!(outcome.withheld[0].reason, "no distance for loft L9");
    }
}
