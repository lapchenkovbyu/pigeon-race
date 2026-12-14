use laravel::config::database::{ConnectionConfig, Database};
use laravel::config::{self, Env};

#[config::section]
fn database(env: &Env) -> Database {
    let mut database = Database::from_env(env);

    // `DATABASE_URL` overrides this default (compose sets it to the `db` service).
    database
        .add_connection("postgres", ConnectionConfig::new("postgres://pigeon:pigeon@127.0.0.1/pigeon"))
        .apply_env(env);

    database
}
