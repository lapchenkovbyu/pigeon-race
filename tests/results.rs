//! GET /races/{race_id}/results through the HTTP stack, against PostgreSQL.

use laravel::testing::prelude::*;
use serde_json::Value;

const SCENARIO: &str = include_str!("fixtures/scenario.json");

fn scenario() -> Value {
    serde_json::from_str(SCENARIO).unwrap()
}

#[laravel::test]
async fn failure_scenario_gives_the_hand_computed_answer(app: Application) {
    let scenario = scenario();
    for event in scenario["events"].as_array().unwrap() {
        app.post("/events").json(event.clone()).await.assert_successful();
    }

    app.get("/races/R-2026-06-01/results")
        .await
        .assert_ok()
        .assert_exact_json(scenario["expected"].clone());
}

#[laravel::test]
async fn late_events_correct_earlier_answers(app: Application) {
    let scenario = scenario();
    let events = scenario["events"].as_array().unwrap();
    let late = |e: &Value| e["type"] == "clock_check" || e["type"] == "ring_replaced";

    for event in events.iter().filter(|e| !late(e)) {
        app.post("/events").json(event.clone()).await.assert_successful();
    }

    // Without the clock check, T-L2's birds cannot be timed; without the ring chain,
    // UA-26-1005 is nobody. Neither may show up with a made-up speed.
    let early = app.get("/races/R-2026-06-01/results").await;
    early.assert_ok().assert_exact_json(json!([
        { "ring": "UA-26-0006", "speed_m_per_min": 1500.0 },
        { "ring": "UA-26-0001", "speed_m_per_min": 1250.0 },
        { "ring": "UA-26-0002", "speed_m_per_min": 1142.86 },
    ]));

    for event in events.iter().filter(|e| late(e)) {
        app.post("/events").json(event.clone()).await.assert_successful();
    }

    app.get("/races/R-2026-06-01/results")
        .await
        .assert_exact_json(scenario["expected"].clone());
}

#[laravel::test]
async fn race_without_arrivals_has_empty_results(app: Application) {
    app.post("/events")
        .json(json!({
            "type": "race", "race_id": "R9", "release_at": "2026-06-01T07:00:00Z",
            "entries": [{ "ring": "A", "loft_id": "L1" }], "distances_m": { "L1": 1000 }
        }))
        .await
        .assert_status(201);

    app.get("/races/R9/results").await.assert_ok().assert_exact_json(json!([]));
}

#[laravel::test]
async fn unknown_race_is_404(app: Application) {
    app.get("/races/nope/results").await.assert_not_found();
}

#[laravel::test]
async fn report_explains_withheld_and_missing_birds(app: Application) {
    let scenario = scenario();
    let events = scenario["events"].as_array().unwrap();
    for event in events.iter().filter(|e| e["type"] != "clock_check") {
        app.post("/events").json(event.clone()).await.assert_successful();
    }

    let response = app.get("/races/R-2026-06-01/report").await;
    response
        .assert_ok()
        .assert_json_path("race_id", "R-2026-06-01")
        .assert_json_count_at("outcome.results", 4)
        .assert_json_count_at("outcome.withheld", 2)
        .assert_json_path("outcome.withheld.0.ring", "UA-26-0003")
        .assert_json_path("outcome.not_arrived", json!(["UA-26-0007"]));
    let reason = response.json()["outcome"]["withheld"][0]["reason"].as_str().unwrap().to_string();
    assert!(reason.contains("T-L2") && reason.contains("clock_check"), "{reason}");

    app.get("/races/nope/report").await.assert_not_found();
}

#[laravel::test]
async fn timer_audit_points_at_the_loft_whose_clock_breaks_the_rules(app: Application) {
    let scenario = scenario();
    for event in scenario["events"].as_array().unwrap() {
        app.post("/events").json(event.clone()).await.assert_successful();
    }
    // T-L1's clock was 10 minutes off before any power cut: its birds look 10 minutes faster.
    app.post("/events")
        .json(json!({ "type": "clock_check", "timer_id": "T-L1", "seq": 6, "clock": "2026-06-01T09:50:00Z", "true_time": "2026-06-01T10:00:00Z" }))
        .await
        .assert_status(201);

    let response = app.get("/races/R-2026-06-01/timers").await;
    response.assert_ok();
    let body = response.json();
    let timers = body["timers"].as_array().unwrap();
    let by_id = |id: &str| timers.iter().find(|t| t["audit"]["timer_id"] == id).unwrap().clone();

    let l1 = by_id("T-L1");
    assert_eq!(l1["lofts"], json!(["L1"]));
    assert_eq!(l1["audit"]["suspicious"], json!(true));
    assert_eq!(l1["audit"]["findings"][0]["kind"], json!("clock_off_without_power_cut"));

    // T-L2 lost power but the judge checked it: honest. T-L3's power cut was never checked.
    assert_eq!(by_id("T-L2")["audit"]["suspicious"], json!(false));
    assert_eq!(by_id("T-L2")["lofts"], json!(["L2"]));
    assert_eq!(by_id("T-L3")["audit"]["findings"][0]["kind"], json!("power_cut_without_clock_check"));

    // Advisory only: the protocol results are unchanged.
    app.get("/races/R-2026-06-01/results").await.assert_exact_json(scenario["expected"].clone());
}
