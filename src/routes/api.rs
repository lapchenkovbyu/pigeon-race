use laravel::prelude::*;

use crate::http::handlers::health;

pub fn routes(route: &mut Router) {
    route.get("/health", health::show);
}
