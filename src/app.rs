use laravel::Application;
use laravel::foundation::ApplicationBuilder;
use laravel::http::middleware::TrustHosts;

use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_middleware(|middleware, _| {
            // Timers, the simulator (`http://app:8080`) and the grader reach the API under
            // different host names. Nothing builds URLs from the Host header, so accept any.
            middleware.remove::<TrustHosts>();
        })
        .with_routing(|routing, _| {
            // The protocol fixes the paths (`/events`, `/races/{id}/results`), so no `/api` prefix.
            routing.api(routes::api::routes).api_prefix("");
        })
}
