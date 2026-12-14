//! POST /events: validate one protocol event and store it as a raw fact.
//!
//! Senders retry after errors and timeouts, so every event type is idempotent:
//! an identical resend answers `200 {"status":"duplicate"}` and changes nothing.
//! A different event under the same identity (same `timer_id`+`seq`, or same `race_id`)
//! answers `409` and the first version stays. New events answer `201 {"status":"stored"}`.

use std::collections::BTreeMap;

use laravel::axum::body::Bytes;
use laravel::db;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Event {
    Race {
        #[serde(deserialize_with = "id")]
        race_id: String,
        release_at: String,
        entries: Vec<EntryIn>,
        distances_m: BTreeMap<String, f64>,
    },
    Arrival {
        #[serde(deserialize_with = "id")]
        timer_id: String,
        seq: i64,
        #[serde(deserialize_with = "id")]
        race_id: String,
        #[serde(deserialize_with = "id")]
        ring: String,
        clock: String,
    },
    PowerOn {
        #[serde(deserialize_with = "id")]
        timer_id: String,
        seq: i64,
        clock: String,
    },
    ClockCheck {
        #[serde(deserialize_with = "id")]
        timer_id: String,
        seq: i64,
        clock: String,
        true_time: String,
    },
    RingReplaced {
        #[serde(deserialize_with = "id")]
        old_ring: String,
        #[serde(deserialize_with = "id")]
        new_ring: String,
    },
}

#[derive(Debug, Deserialize, serde::Serialize)]
struct EntryIn {
    #[serde(deserialize_with = "id")]
    ring: String,
    #[serde(deserialize_with = "id")]
    loft_id: String,
}

/// Identifiers are strings in the protocol; accept a JSON number too (`"loft_id": 3`) and
/// store it as text, so `entries` and `distances_m` keys still match.
fn id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = match Value::deserialize(deserializer)? {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        other => return Err(serde::de::Error::custom(format!("expected a string id, got {other}"))),
    };
    if value.is_empty() {
        return Err(serde::de::Error::custom("id must not be empty"));
    }
    Ok(value)
}

pub async fn store(body: Bytes) -> laravel::Result<Response> {
    let event: Event = match serde_json::from_slice(&body) {
        Ok(event) => event,
        Err(error) => return Ok(invalid(error.to_string())),
    };

    match validate_and_store(event).await? {
        Ok(outcome) => Ok(outcome),
        Err(message) => Ok(invalid(message)),
    }
}

fn invalid(message: String) -> Response {
    (StatusCode::UNPROCESSABLE_ENTITY, Json(json!({ "error": message }))).into_response()
}

fn stored() -> Response {
    (StatusCode::CREATED, Json(json!({ "status": "stored" }))).into_response()
}

fn duplicate() -> Response {
    (StatusCode::OK, Json(json!({ "status": "duplicate" }))).into_response()
}

fn conflict(message: &str) -> Response {
    tracing::warn!(message, "conflicting event ignored");
    (StatusCode::CONFLICT, Json(json!({ "error": message }))).into_response()
}

fn time(field: &str, value: &str) -> Result<Timestamp, String> {
    value
        .parse::<Timestamp>()
        .map_err(|_| format!("{field} must be an ISO 8601 time with a UTC offset, like 2026-06-01T07:12:30Z"))
}

fn seq_ok(seq: i64) -> Result<(), String> {
    if seq < 0 { Err("seq must not be negative".into()) } else { Ok(()) }
}

/// Outer `Result` is a server failure; inner `Err` is a validation message for a 422.
async fn validate_and_store(event: Event) -> laravel::Result<Result<Response, String>> {
    Ok(Ok(match event {
        Event::Race { race_id, release_at, entries, distances_m } => {
            let release_at = match time("release_at", &release_at) {
                Ok(t) => t,
                Err(e) => return Ok(Err(e)),
            };
            if let Some((loft, _)) = distances_m.iter().find(|(_, d)| !d.is_finite() || **d <= 0.0) {
                return Ok(Err(format!("distances_m.{loft} must be a positive number of metres")));
            }
            store_race(race_id, release_at, entries, distances_m).await?
        }
        Event::Arrival { timer_id, seq, race_id, ring, clock } => {
            let clock = match seq_ok(seq).and_then(|_| time("clock", &clock)) {
                Ok(t) => t,
                Err(e) => return Ok(Err(e)),
            };
            store_timer_event(TimerRow { timer_id, seq, kind: "arrival", race_id: Some(race_id), ring: Some(ring), clock, true_time: None }).await?
        }
        Event::PowerOn { timer_id, seq, clock } => {
            let clock = match seq_ok(seq).and_then(|_| time("clock", &clock)) {
                Ok(t) => t,
                Err(e) => return Ok(Err(e)),
            };
            store_timer_event(TimerRow { timer_id, seq, kind: "power_on", race_id: None, ring: None, clock, true_time: None }).await?
        }
        Event::ClockCheck { timer_id, seq, clock, true_time } => {
            let times = seq_ok(seq)
                .and_then(|_| time("clock", &clock))
                .and_then(|clock| Ok((clock, time("true_time", &true_time)?)));
            let (clock, true_time) = match times {
                Ok(t) => t,
                Err(e) => return Ok(Err(e)),
            };
            store_timer_event(TimerRow { timer_id, seq, kind: "clock_check", race_id: None, ring: None, clock, true_time: Some(true_time) }).await?
        }
        Event::RingReplaced { old_ring, new_ring } => {
            if old_ring == new_ring {
                return Ok(Err("old_ring and new_ring must differ".into()));
            }
            let inserted = db::query!(
                "INSERT INTO ring_replacements (old_ring, new_ring) VALUES ({old_ring}, {new_ring})
                 ON CONFLICT (old_ring, new_ring) DO NOTHING"
            )
            .insert()
            .await?;
            if inserted.rows_affected() == 1 { stored() } else { duplicate() }
        }
    }))
}

async fn store_race(
    race_id: String,
    release_at: Timestamp,
    entries: Vec<EntryIn>,
    distances_m: BTreeMap<String, f64>,
) -> laravel::Result<Response> {
    let entries = serde_json::to_value(&entries)?;
    let distances = serde_json::to_value(&distances_m)?;

    let inserted = db::query!(
        "INSERT INTO races (race_id, release_at, entries, distances_m)
         VALUES ({race_id}, {release_at}, {entries}, {distances})
         ON CONFLICT (race_id) DO NOTHING"
    )
    .insert()
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(stored());
    }

    // JSONB equality ignores key order and whitespace, so a resend in another format still matches.
    let same = db::query!(
        "SELECT release_at = {release_at} AND entries = {entries}::jsonb AND distances_m = {distances}::jsonb
         FROM races WHERE race_id = {race_id}"
    )
    .scalar::<bool>()
    .await?
    .unwrap_or(false);

    Ok(if same { duplicate() } else { conflict("race_id already defined with different content") })
}

struct TimerRow {
    timer_id: String,
    seq: i64,
    kind: &'static str,
    race_id: Option<String>,
    ring: Option<String>,
    clock: Timestamp,
    true_time: Option<Timestamp>,
}

async fn store_timer_event(row: TimerRow) -> laravel::Result<Response> {
    let TimerRow { timer_id, seq, kind, race_id, ring, clock, true_time } = row;

    let inserted = db::query!(
        "INSERT INTO timer_events (timer_id, seq, kind, race_id, ring, clock, true_time)
         VALUES ({timer_id}, {seq}, {kind}, {race_id}, {ring}, {clock}, {true_time})
         ON CONFLICT (timer_id, seq) DO NOTHING"
    )
    .insert()
    .await?;
    if inserted.rows_affected() == 1 {
        return Ok(stored());
    }

    let same = db::query!(
        "SELECT kind = {kind}
            AND race_id IS NOT DISTINCT FROM {race_id}::text
            AND ring IS NOT DISTINCT FROM {ring}::text
            AND clock = {clock}
            AND true_time IS NOT DISTINCT FROM {true_time}::timestamptz
         FROM timer_events WHERE timer_id = {timer_id} AND seq = {seq}"
    )
    .scalar::<bool>()
    .await?
    .unwrap_or(false);

    Ok(if same { duplicate() } else { conflict("timer_id + seq already used by a different event") })
}
