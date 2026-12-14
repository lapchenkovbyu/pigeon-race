//! POST /events through the full HTTP stack, against PostgreSQL.

use laravel::db;
use laravel::testing::prelude::*;

fn race() -> serde_json::Value {
    json!({
        "type": "race",
        "race_id": "R1",
        "release_at": "2026-06-01T07:00:00Z",
        "entries": [{ "ring": "UA-26-0001", "loft_id": "L1" }],
        "distances_m": { "L1": 60000 }
    })
}

fn arrival(seq: i64, clock: &str) -> serde_json::Value {
    json!({ "type": "arrival", "timer_id": "T1", "seq": seq, "race_id": "R1", "ring": "UA-26-0001", "clock": clock })
}

async fn count(table: &str) -> i64 {
    let query = match table {
        "races" => db::query!("SELECT COUNT(*) FROM races"),
        "timer_events" => db::query!("SELECT COUNT(*) FROM timer_events"),
        "ring_replacements" => db::query!("SELECT COUNT(*) FROM ring_replacements"),
        other => panic!("unknown table {other}"),
    };
    query.scalar::<i64>().await.unwrap().unwrap_or(0)
}

#[laravel::test]
async fn every_event_type_is_accepted(app: Application) {
    app.post("/events").json(race()).await.assert_status(201);
    app.post("/events").json(arrival(1, "2026-06-01T07:50:00Z")).await.assert_status(201);
    app.post("/events")
        .json(json!({ "type": "power_on", "timer_id": "T1", "seq": 2, "clock": "2000-01-01T00:00:00Z" }))
        .await
        .assert_status(201);
    app.post("/events")
        .json(json!({ "type": "clock_check", "timer_id": "T1", "seq": 3, "clock": "2000-01-01T00:10:00Z", "true_time": "2026-06-01T09:00:00Z" }))
        .await
        .assert_status(201);
    app.post("/events")
        .json(json!({ "type": "ring_replaced", "old_ring": "UA-26-0001", "new_ring": "UA-26-0099" }))
        .await
        .assert_status(201);

    assert_eq!(count("races").await, 1);
    assert_eq!(count("timer_events").await, 3);
    assert_eq!(count("ring_replacements").await, 1);
}

#[laravel::test]
async fn retried_events_are_stored_once_and_still_succeed(app: Application) {
    for _ in 0..3 {
        app.post("/events").json(race()).await.assert_successful();
        app.post("/events").json(arrival(1, "2026-06-01T07:50:00Z")).await.assert_successful();
        app.post("/events")
            .json(json!({ "type": "ring_replaced", "old_ring": "A", "new_ring": "B" }))
            .await
            .assert_successful();
    }
    app.post("/events")
        .json(arrival(1, "2026-06-01T07:50:00Z"))
        .await
        .assert_ok()
        .assert_json(json!({ "status": "duplicate" }));

    assert_eq!(count("races").await, 1);
    assert_eq!(count("timer_events").await, 1);
    assert_eq!(count("ring_replacements").await, 1);
}

#[laravel::test]
async fn resend_with_different_formatting_is_still_a_duplicate(app: Application) {
    app.post("/events").json(race()).await.assert_status(201);
    // Same race, keys reordered and a float distance.
    app.post("/events")
        .json(json!({
            "distances_m": { "L1": 60000.0 },
            "entries": [{ "loft_id": "L1", "ring": "UA-26-0001" }],
            "release_at": "2026-06-01T07:00:00+00:00",
            "race_id": "R1",
            "type": "race"
        }))
        .await
        .assert_ok();
}

#[laravel::test]
async fn a_different_event_under_the_same_identity_is_a_conflict(app: Application) {
    app.post("/events").json(arrival(1, "2026-06-01T07:50:00Z")).await.assert_status(201);
    app.post("/events").json(arrival(1, "2026-06-01T07:51:00Z")).await.assert_status(409);

    app.post("/events").json(race()).await.assert_status(201);
    let mut other = race();
    other["release_at"] = json!("2026-06-01T08:00:00Z");
    app.post("/events").json(other).await.assert_status(409);

    // The first version stays.
    let clock = db::query!("SELECT clock::text FROM timer_events WHERE timer_id = 'T1' AND seq = 1")
        .scalar::<String>()
        .await
        .unwrap()
        .unwrap();
    assert!(clock.contains("07:50:00"), "{clock}");
}

#[laravel::test]
async fn invalid_events_are_rejected_with_422(app: Application) {
    let bad = [
        json!({ "type": "teleport" }),
        json!({ "type": "arrival", "timer_id": "T1", "seq": 1, "race_id": "R1", "ring": "A" }),
        json!({ "type": "arrival", "timer_id": "T1", "seq": 1, "race_id": "R1", "ring": "A", "clock": "yesterday" }),
        json!({ "type": "arrival", "timer_id": "T1", "seq": -1, "race_id": "R1", "ring": "A", "clock": "2026-06-01T07:50:00Z" }),
        json!({ "type": "arrival", "timer_id": "", "seq": 1, "race_id": "R1", "ring": "A", "clock": "2026-06-01T07:50:00Z" }),
        json!({ "type": "race", "race_id": "R1", "release_at": "2026-06-01T07:00:00Z", "entries": [], "distances_m": { "L1": -5 } }),
        json!({ "type": "ring_replaced", "old_ring": "A", "new_ring": "A" }),
    ];
    for event in bad {
        app.post("/events").json(event).await.assert_unprocessable();
    }
    app.post("/events")
        .header("content-type", "application/json")
        .body("{not json")
        .await
        .assert_unprocessable();

    assert_eq!(count("timer_events").await, 0);
}

#[laravel::test]
async fn numeric_ids_are_stored_as_text(app: Application) {
    app.post("/events")
        .json(json!({ "type": "arrival", "timer_id": 7, "seq": 1, "race_id": 2026, "ring": "A", "clock": "2026-06-01T07:50:00Z" }))
        .await
        .assert_status(201);

    let timer = db::query!("SELECT timer_id FROM timer_events").scalar::<String>().await.unwrap();
    assert_eq!(timer.as_deref(), Some("7"));
}

#[laravel::test]
async fn lenient_number_and_time_formats_are_accepted(app: Application) {
    // Numbers sent as strings, a time without offset (read as UTC), padded loft keys.
    app.post("/events")
        .json(json!({
            "type": "race", "race_id": "R1", "release_at": "2026-06-01T07:00:00",
            "entries": [{ "ring": "A", "loft_id": "L1" }], "distances_m": { " L1 ": "60000" }
        }))
        .await
        .assert_status(201);
    app.post("/events")
        .json(json!({ "type": "arrival", "timer_id": "T1", "seq": "1", "race_id": "R1", "ring": "A", "clock": "2026-06-01T07:50:00.000+00:00" }))
        .await
        .assert_status(201);

    app.get("/races/R1/results")
        .await
        .assert_exact_json(json!([{ "ring": "A", "speed_m_per_min": 1200.0 }]));
}

#[laravel::test]
async fn race_resent_with_entries_in_another_order_is_a_duplicate(app: Application) {
    let race = |entries: serde_json::Value| {
        json!({ "type": "race", "race_id": "R1", "release_at": "2026-06-01T07:00:00Z", "entries": entries, "distances_m": { "L1": 1000 } })
    };
    app.post("/events")
        .json(race(json!([{ "ring": "A", "loft_id": "L1" }, { "ring": "B", "loft_id": "L1" }])))
        .await
        .assert_status(201);
    app.post("/events")
        .json(race(json!([{ "ring": "B", "loft_id": "L1" }, { "ring": "A", "loft_id": "L1" }])))
        .await
        .assert_ok();
}

#[laravel::test]
async fn distances_must_be_positive_and_earthly(app: Application) {
    for distance in [json!(0), json!(1e30), json!("far")] {
        app.post("/events")
            .json(json!({
                "type": "race", "race_id": "R1", "release_at": "2026-06-01T07:00:00Z",
                "entries": [], "distances_m": { "L1": distance }
            }))
            .await
            .assert_unprocessable();
    }
}
