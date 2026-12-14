use laravel::Application;
use laravel::foundation::ApplicationBuilder;

/// Application used by `#[laravel::test]`: same configuration as production, plus a fresh
/// migrated database per test (needs `DATABASE_URL` pointing at a PostgreSQL server).
pub fn create() -> Application {
    configure().create()
}

pub fn configure() -> ApplicationBuilder {
    crate::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("APP_DEBUG", "true"),
            ("CACHE_STORE", "memory"),
            ("QUEUE_CONNECTION", "sync"),
            ("SESSION_DRIVER", "memory"),
        ])
        .refresh_database()
}
