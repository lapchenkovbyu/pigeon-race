use laravel::prelude::*;

use crate::http::handlers::{events, health, races};

pub fn routes(route: &mut Router) {
    route.get("/health", health::show);
    route.post("/events", events::store);
    route.get("/races/{race_id}/results", races::results);
    route.get("/races/{race_id}/report", races::report);
    route.get("/races/{race_id}/timers", races::timers);
}
