# Assumptions

The task says questions are not answered, so every judgment call is written here. Each rule
about results has a unit test in `src/results.rs` (test name in brackets).

## Events (POST /events)

1. **Identity and retries.** A timer event is identified by `(timer_id, seq)`, a race by
   `race_id`, a ring replacement by `(old_ring, new_ring)`. An identical resend answers
   `200 {"status":"duplicate"}` and changes nothing; a new event answers `201 {"status":"stored"}`.
   Identical means the same parsed values: key order, `Z` vs `+00:00`, `60000` vs `60000.0`
   and the order of `entries` do not matter.
2. **Same identity, different content** answers `409` and the first version stays. A retry
   is never different, so this is a sender bug that should be visible, not silently merged.
   Consequence: a race cannot be corrected after it was stored (see "Not decided" below).
3. **Validation.** Malformed events answer `422` with a reason and store nothing. Lenient
   where the meaning is clear: ids may be JSON numbers (stored as text), `seq` and distances
   may be numeric strings, ids and loft keys are trimmed, a time without an offset is read as
   UTC (the protocol says all times are UTC). Distances must be > 0 and at most 10 000 km.
4. **Stored as facts.** Nothing is derived at write time, so events may arrive in any order,
   hours late, and results always reflect everything received so far.

## Results (GET /races/{race_id}/results)

5. **Release and flight time.** Flight time runs from `release_at` to the bird's first arrival
   strictly after `release_at`, by corrected (true) time. An arrival exactly at `release_at`
   does not count (the bird has not flown). Earlier arrivals and repeat entries are ignored.
   [`arrivals_before_or_at_release_and_repeat_entries_are_ignored`]
6. **Which arrivals.** Only arrivals whose `race_id` is this race, only for birds in `entries`.
   [`only_entered_birds_and_this_race_count`]
7. **Which timer.** The protocol has no timer-to-loft link, so an arrival counts from any
   timer, and the distance is always the one of the loft in the bird's entry. The earliest
   arrival across timers wins. [`first_arrival_is_the_earliest_true_time_not_the_lowest_seq_or_first_received`]
8. **Clock before the first power cut.** The timer's clock is right (offset 0). A
   `clock_check` there does not move it: a judge's reading a second off would otherwise shift
   every arrival. [`clock_is_correct_before_the_first_power_on`, `clock_check_before_any_power_on_does_not_move_a_correct_clock`]
9. **Clock after a power cut.** Events of one timer are ordered by `seq` (seq order is time
   order) and split into segments at each `power_on`. The first `clock_check` of a segment
   gives `offset = true_time - clock`, valid for the whole segment, including arrivals that
   came before the check (the clock runs at the right speed). Later checks in the same
   segment are ignored. The judge only reads the clock; he does not reset it.
   [`clock_check_fixes_arrivals_on_both_sides_of_it_after_a_power_on`, `each_power_on_starts_a_new_offset`]
10. **Segment with no clock_check yet.** Its events have no true time. Their true time lies
    between their timed neighbours on the same timer (by seq). Such an arrival **withholds**
    the bird (it is not listed) only if it could be the bird's first arrival after release,
    i.e. it could be after release and before the bird's earliest timed arrival. Otherwise it
    is irrelevant and the bird is listed normally. When the clock_check arrives, the bird
    appears with the right speed. Rationale: a missing bird is a visible, temporary gap; a
    wrong speed is a silent wrong answer.
    [`untimed_arrival_withholds_the_bird_until_the_clock_check_arrives`, `untimed_arrival_that_must_be_before_release_does_not_block`,
    `untimed_arrival_after_a_timed_first_arrival_does_not_block`, `untimed_arrival_withholds_even_if_another_timer_has_a_later_timed_arrival`]
11. **Ring replacements.** An arrival ring counts for an entered ring if it is that ring or
    reachable from it through `ring_replaced` old -> new, chains included, in any arrival
    order. Only forward: if the bird was entered with its new ring, a reading of the old ring
    is not this bird. A ring reachable from two entered birds counts for neither. Cycles are
    safe. Without the `ring_replaced` event the new ring is unknown and the bird is not listed
    until the owner sends it. [`replaced_ring_maps_back_to_the_entered_ring`, `replacement_chains_are_followed`,
    `earlier_ring_of_a_bird_entered_with_its_new_ring_does_not_count`, `ring_claimed_by_two_entered_birds_counts_for_neither`]
12. **Speed.** `distance_m / (flight seconds / 60)`, rounded **half up** to 2 decimals with
    integer arithmetic on microseconds (75 000 m in 6 400 s = 703.125 -> 703.13; binary
    floats or Python's `round()` would give 703.12). [`speed_rounds_half_up_to_two_decimals`]
13. **Order.** Fastest first; equal speeds by ring ascending, so the answer is deterministic.
14. **Missing data.** Unknown race -> `404`. A race with no arrivals -> `[]`. A bird whose loft
    has no distance is withheld. A duplicate line in `entries` counts once (first wins).

## Extra dispute: whose loft cheats with time (GET /races/{race_id}/timers)

15. The task's clock facts are used as integrity rules for every timer that recorded the race.
    Breaking one makes the timer `suspicious`: clock off by more than 5 s before any power cut
    (`clock_off_without_power_cut`), two checks in one segment more than 5 s apart
    (`clock_changed_without_power_cut`), clock lower than at the previous seq with no power_on
    between (`clock_went_backwards`), a power cut never followed by a clock check
    (`power_cut_without_clock_check`). Missing seq numbers are reported (`seq_gap`) but are not
    suspicious: they may still be in transit. 5 s allows for a judge reading a clock by hand.
16. The audit is advisory. It never changes results: rule 8 already ignores a segment-0 check,
    and disqualifying a loft is the club's decision, not the software's.
17. A timer is linked to lofts only through the entered birds it recorded in this race.

## Not decided (would ask the club)

- **Race corrections.** First version wins; a changed race answers 409. Alternative: accept
  the latest version until `release_at`. Needs the club's process for fixing an entry list.
- **Timer belongs to a loft.** Not in the protocol. With such a link, an arrival at another
  loft's timer could be flagged instead of counted.
- **Missing power_on.** A gap in `seq` could hide a lost `power_on`; we trust what arrived.
