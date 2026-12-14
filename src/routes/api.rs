use laravel::prelude::*;

use crate::http::handlers::{events, health};

pub fn routes(route: &mut Router) {
    route.get("/health", health::show);
    route.post("/events", events::store);
}
