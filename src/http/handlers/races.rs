//! GET /races/{race_id}/results: load the stored facts for one race and compute on read.

use std::collections::{BTreeSet, HashMap};

use laravel::db;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::Deserialize;
use serde_json::json;

use crate::audit;
use crate::results::{self, Entry, Outcome, Race, RingReplacement, TimerEvent, TimerEventKind};

#[derive(db::FromRow)]
struct RaceRow {
    release_at: Timestamp,
    #[db(json)]
    entries: Vec<EntryRow>,
    #[db(json)]
    distances_m: HashMap<String, f64>,
}

#[derive(Deserialize)]
struct EntryRow {
    ring: String,
    loft_id: String,
}

#[derive(db::FromRow)]
struct TimerEventRow {
    timer_id: String,
    seq: i64,
    kind: String,
    race_id: Option<String>,
    ring: Option<String>,
    clock: Timestamp,
    true_time: Option<Timestamp>,
}

#[derive(db::FromRow)]
struct ReplacementRow {
    old_ring: String,
    new_ring: String,
}

/// The protocol answer: `[{"ring", "speed_m_per_min"}]`, fastest first.
pub async fn results(Params(race_id): Params<String>) -> laravel::Result<Response> {
    Ok(match outcome(&race_id).await? {
        Some(outcome) => Json(outcome.results).into_response(),
        None => not_found(),
    })
}

/// Everything behind the results, for the club's disputes: who is listed, who is withheld and
/// why (e.g. a power cut with no clock check yet), and who has not arrived.
pub async fn report(Params(race_id): Params<String>) -> laravel::Result<Response> {
    Ok(match outcome(&race_id).await? {
        Some(outcome) => Json(json!({ "race_id": race_id, "outcome": outcome })).into_response(),
        None => not_found(),
    })
}

fn not_found() -> Response {
    (StatusCode::NOT_FOUND, Json(json!({ "error": "race not found" }))).into_response()
}

/// Loads every fact that can affect `race_id` and computes the outcome; `None` if the race
/// event has not arrived (yet).
pub async fn outcome(race_id: &str) -> laravel::Result<Option<Outcome>> {
    Ok(load(race_id).await?.map(|facts| results::compute(&facts.race, &facts.events, &facts.replacements)))
}

/// "Whose loft cheats with time?": clock integrity of every timer that recorded this race,
/// with the lofts whose entered birds it recorded. Advisory; results are not changed.
pub async fn timers(Params(race_id): Params<String>) -> laravel::Result<Response> {
    let Some(facts) = load(&race_id).await? else {
        return Ok(not_found());
    };

    let owners = results::ring_owners(&facts.race.entries, &facts.replacements);
    let loft_of: HashMap<&str, &str> =
        facts.race.entries.iter().map(|e| (e.ring.as_str(), e.loft_id.as_str())).collect();

    let timers: Vec<_> = audit::audit(&facts.events)
        .into_iter()
        .map(|timer| {
            let lofts: BTreeSet<&str> = facts
                .events
                .iter()
                .filter(|e| e.timer_id == timer.timer_id)
                .filter_map(|e| match &e.kind {
                    TimerEventKind::Arrival { race_id: r, ring } if *r == race_id => owners.get(ring.as_str()),
                    _ => None,
                })
                .filter_map(|entered| loft_of.get(entered).copied())
                .collect();
            json!({ "lofts": lofts, "audit": timer })
        })
        .collect();

    Ok(Json(json!({ "race_id": race_id, "tolerance_seconds": audit::TOLERANCE_SECONDS, "timers": timers })).into_response())
}

struct Facts {
    race: Race,
    events: Vec<TimerEvent>,
    replacements: Vec<RingReplacement>,
}

async fn load(race_id: &str) -> laravel::Result<Option<Facts>> {
    let Some(row) = db::query!("SELECT release_at, entries, distances_m FROM races WHERE race_id = {race_id}")
        .select_one_as::<RaceRow>()
        .await?
    else {
        return Ok(None);
    };

    let race = Race {
        race_id: race_id.to_string(),
        release_at: row.release_at,
        entries: row.entries.into_iter().map(|e| Entry { ring: e.ring, loft_id: e.loft_id }).collect(),
        distances_m: row.distances_m,
    };

    // The whole history of every timer that saw this race: power_on and clock_check events
    // from before and after the race decide which clock offset each arrival needs.
    let events = db::query!(
        "SELECT timer_id, seq, kind, race_id, ring, clock, true_time
         FROM timer_events
         WHERE timer_id IN (
             SELECT DISTINCT timer_id FROM timer_events WHERE kind = 'arrival' AND race_id = {race_id}
         )
         ORDER BY timer_id, seq"
    )
    .select_as::<TimerEventRow>()
    .await?
    .into_iter()
    .filter_map(to_event)
    .collect::<Vec<_>>();

    let replacements = db::query!("SELECT old_ring, new_ring FROM ring_replacements ORDER BY id")
        .select_as::<ReplacementRow>()
        .await?
        .into_iter()
        .map(|r| RingReplacement { old_ring: r.old_ring, new_ring: r.new_ring })
        .collect::<Vec<_>>();

    Ok(Some(Facts { race, events, replacements }))
}

fn to_event(row: TimerEventRow) -> Option<TimerEvent> {
    let kind = match row.kind.as_str() {
        "arrival" => TimerEventKind::Arrival { race_id: row.race_id?, ring: row.ring? },
        "power_on" => TimerEventKind::PowerOn,
        "clock_check" => TimerEventKind::ClockCheck { true_time: row.true_time? },
        _ => return None,
    };
    Some(TimerEvent { timer_id: row.timer_id, seq: row.seq, clock: row.clock, kind })
}
