//! "Whose loft cheats with time?" Clock integrity findings for loft timers.
//!
//! The task gives hard facts about a timer's clock: it runs at the right speed, it is right
//! until the first power cut, and only a power cut resets it. A timer whose own events break
//! those facts was tampered with or is faulty, and its arrivals deserve a judge's look.
//! These checks are advisory: they never change results (see `ASSUMPTIONS.md`).

use std::collections::BTreeMap;

use serde::Serialize;

use crate::results::{TimerEvent, TimerEventKind};

/// Clock readings a judge takes by hand can be a few seconds apart; more than this is a finding.
pub const TOLERANCE_SECONDS: i64 = 5;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TimerAudit {
    pub timer_id: String,
    pub power_cuts: usize,
    pub clock_checks: usize,
    pub suspicious: bool,
    pub findings: Vec<Finding>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Finding {
    pub kind: &'static str,
    pub seq: i64,
    pub detail: String,
}

/// Audits every timer that appears in `events` (each timer's full history), sorted by timer id.
pub fn audit(events: &[TimerEvent]) -> Vec<TimerAudit> {
    let mut by_timer: BTreeMap<&str, Vec<&TimerEvent>> = BTreeMap::new();
    for event in events {
        by_timer.entry(event.timer_id.as_str()).or_default().push(event);
    }

    by_timer
        .into_iter()
        .map(|(timer_id, mut timer)| {
            timer.sort_by_key(|event| event.seq);
            timer.dedup_by_key(|event| event.seq);
            audit_timer(timer_id, &timer)
        })
        .collect()
}

fn audit_timer(timer_id: &str, timer: &[&TimerEvent]) -> TimerAudit {
    let tolerance = TOLERANCE_SECONDS * 1_000_000;
    let mut findings = Vec::new();
    let mut power_cuts = 0;
    let mut clock_checks = 0;

    // State of the current segment (the stretch between two power_on events).
    let mut segment_offset: Option<i64> = None;
    let mut segment_checked = false;
    let mut previous_clock: Option<(i64, i64)> = None; // (seq, clock)
    let mut last_power_on: Option<i64> = None;

    let close_segment = |findings: &mut Vec<Finding>, power_on: Option<i64>, checked: bool| {
        if let Some(seq) = power_on
            && !checked
        {
            findings.push(Finding {
                kind: "power_cut_without_clock_check",
                seq,
                detail: "clock never verified after this power cut; its arrivals cannot be timed".into(),
            });
        }
    };

    for event in timer {
        let clock = event.clock.as_microsecond();
        match &event.kind {
            TimerEventKind::PowerOn => {
                close_segment(&mut findings, last_power_on, segment_checked);
                power_cuts += 1;
                last_power_on = Some(event.seq);
                segment_offset = None;
                segment_checked = false;
                previous_clock = Some((event.seq, clock));
                continue;
            }
            TimerEventKind::ClockCheck { true_time } => {
                clock_checks += 1;
                let offset = true_time.as_microsecond() - clock;
                if last_power_on.is_none() && offset.abs() > tolerance {
                    findings.push(Finding {
                        kind: "clock_off_without_power_cut",
                        seq: event.seq,
                        detail: format!(
                            "clock {} s off before any power cut; the clock should be exact",
                            seconds(offset)
                        ),
                    });
                }
                if let Some(first) = segment_offset
                    && (offset - first).abs() > tolerance
                {
                    findings.push(Finding {
                        kind: "clock_changed_without_power_cut",
                        seq: event.seq,
                        detail: format!("clock moved {} s since the previous check, with no power_on", seconds(offset - first)),
                    });
                }
                segment_offset.get_or_insert(offset);
                segment_checked = true;
            }
            TimerEventKind::Arrival { .. } => {}
        }

        if let Some((previous_seq, previous)) = previous_clock
            && clock < previous
        {
            findings.push(Finding {
                kind: "clock_went_backwards",
                seq: event.seq,
                detail: format!(
                    "clock is {} s earlier than at seq {previous_seq}, with no power_on in between",
                    seconds(previous - clock)
                ),
            });
        }
        previous_clock = Some((event.seq, clock));
    }
    close_segment(&mut findings, last_power_on, segment_checked);

    // Gaps are informational: the events may simply not have been delivered yet.
    for pair in timer.windows(2) {
        let (a, b) = (pair[0].seq, pair[1].seq);
        if b > a + 1 {
            findings.push(Finding {
                kind: "seq_gap",
                seq: a + 1,
                detail: format!("seq {}..{} not received", a + 1, b - 1),
            });
        }
    }

    findings.sort_by_key(|f| f.seq);
    let suspicious = findings.iter().any(|f| f.kind != "seq_gap");

    TimerAudit { timer_id: timer_id.to_string(), power_cuts, clock_checks, suspicious, findings }
}

fn seconds(micros: i64) -> String {
    let s = micros as f64 / 1_000_000.0;
    if s.fract() == 0.0 { format!("{s:+.0}") } else { format!("{s:+.1}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use laravel::time::Timestamp;

    fn ts(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn arrival(seq: i64, clock: &str) -> TimerEvent {
        TimerEvent {
            timer_id: "T1".into(),
            seq,
            clock: ts(clock),
            kind: TimerEventKind::Arrival { race_id: "R1".into(), ring: "A".into() },
        }
    }

    fn power_on(seq: i64, clock: &str) -> TimerEvent {
        TimerEvent { timer_id: "T1".into(), seq, clock: ts(clock), kind: TimerEventKind::PowerOn }
    }

    fn check(seq: i64, clock: &str, true_time: &str) -> TimerEvent {
        TimerEvent {
            timer_id: "T1".into(),
            seq,
            clock: ts(clock),
            kind: TimerEventKind::ClockCheck { true_time: ts(true_time) },
        }
    }

    fn kinds(audit: &[TimerAudit]) -> Vec<&'static str> {
        audit[0].findings.iter().map(|f| f.kind).collect()
    }

    #[test]
    fn honest_timer_with_a_checked_power_cut_is_clean() {
        let events = [
            arrival(1, "2026-06-01T07:50:00Z"),
            check(2, "2026-06-01T09:00:00Z", "2026-06-01T09:00:03Z"), // 3 s: judge's reading
            power_on(3, "2000-01-01T00:00:00Z"),
            arrival(4, "2000-01-01T00:10:00Z"),
            check(5, "2000-01-01T00:20:00Z", "2026-06-01T12:20:00Z"),
        ];

        let audit = audit(&events);
        assert!(!audit[0].suspicious, "{:?}", audit[0].findings);
        assert_eq!((audit[0].power_cuts, audit[0].clock_checks), (1, 2));
    }

    #[test]
    fn clock_off_before_any_power_cut_is_flagged() {
        let events = [
            arrival(1, "2026-06-01T07:40:00Z"),
            check(2, "2026-06-01T08:50:00Z", "2026-06-01T09:00:00Z"), // 10 min fast arrivals
        ];

        let audit = audit(&events);
        assert!(audit[0].suspicious);
        assert_eq!(kinds(&audit), ["clock_off_without_power_cut"]);
        assert!(audit[0].findings[0].detail.contains("+600 s"), "{}", audit[0].findings[0].detail);
    }

    #[test]
    fn clock_set_between_two_checks_without_power_cut_is_flagged() {
        let events = [
            power_on(1, "2000-01-01T00:00:00Z"),
            check(2, "2000-01-01T00:10:00Z", "2026-06-01T06:10:00Z"),
            check(3, "2000-01-01T05:00:00Z", "2026-06-01T11:30:00Z"), // 30 min moved
        ];

        assert_eq!(kinds(&audit(&events)), ["clock_changed_without_power_cut"]);
    }

    #[test]
    fn clock_going_backwards_without_power_cut_is_flagged() {
        let events = [
            arrival(1, "2026-06-01T07:50:00Z"),
            arrival(2, "2026-06-01T07:20:00Z"),
        ];

        assert_eq!(kinds(&audit(&events)), ["clock_went_backwards"]);
    }

    #[test]
    fn power_cut_that_was_never_checked_is_flagged() {
        let events = [power_on(1, "2000-01-01T00:00:00Z"), arrival(2, "2000-01-01T00:10:00Z")];

        assert_eq!(kinds(&audit(&events)), ["power_cut_without_clock_check"]);
    }

    #[test]
    fn seq_gaps_are_reported_but_not_suspicious() {
        let events = [arrival(1, "2026-06-01T07:50:00Z"), arrival(4, "2026-06-01T07:55:00Z")];

        let audit = audit(&events);
        assert_eq!(kinds(&audit), ["seq_gap"]);
        assert!(!audit[0].suspicious);
        assert_eq!(audit[0].findings[0].detail, "seq 2..3 not received");
    }
}
