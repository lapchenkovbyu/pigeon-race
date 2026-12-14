use laravel::Application;
use laravel::foundation::ApplicationBuilder;

use crate::routes;

laravel::db::migrations!(fn migrations = "database/migrations");

pub fn configure() -> ApplicationBuilder {
    Application::configure()
        .with_migrations(migrations())
        .with_routing(|routing, _| {
            // The protocol fixes the paths (`/events`, `/races/{id}/results`), so no `/api` prefix.
            routing.api(routes::api::routes).api_prefix("");
        })
}
