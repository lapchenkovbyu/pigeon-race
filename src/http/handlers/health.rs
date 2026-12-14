use laravel::db;
use laravel::prelude::*;
use serde_json::{Value, json};

/// Liveness plus a database round trip, used by the compose healthcheck and the verify script.
pub async fn show() -> laravel::Result<Json<Value>> {
    let one = db::query!("SELECT 1::bigint").scalar::<i64>().await?;

    Ok(Json(json!({ "status": "ok", "database": one == Some(1) })))
}
