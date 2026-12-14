use laravel::db::Transaction;

/// Raw facts only. Results are computed from these rows on every read, so a late event
/// (race definition, ring replacement, clock check) corrects earlier answers by itself.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.query(
        "CREATE TABLE races (
            race_id     TEXT PRIMARY KEY,
            release_at  TIMESTAMPTZ NOT NULL,
            entries     JSONB NOT NULL,
            distances_m JSONB NOT NULL,
            received_at TIMESTAMPTZ NOT NULL DEFAULT now()
        )",
    )
    .statement()
    .await?;

    // One row per timer event; (timer_id, seq) is the protocol's identity, so a retry is a no-op.
    tx.query(
        "CREATE TABLE timer_events (
            id          BIGSERIAL PRIMARY KEY,
            timer_id    TEXT NOT NULL,
            seq         BIGINT NOT NULL,
            kind        TEXT NOT NULL CHECK (kind IN ('arrival', 'power_on', 'clock_check')),
            race_id     TEXT,
            ring        TEXT,
            clock       TIMESTAMPTZ NOT NULL,
            true_time   TIMESTAMPTZ,
            received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            CONSTRAINT timer_events_timer_seq_unique UNIQUE (timer_id, seq)
        )",
    )
    .statement()
    .await?;

    tx.query("CREATE INDEX timer_events_race_index ON timer_events (race_id) WHERE kind = 'arrival'")
        .statement()
        .await?;

    tx.query(
        "CREATE TABLE ring_replacements (
            id          BIGSERIAL PRIMARY KEY,
            old_ring    TEXT NOT NULL,
            new_ring    TEXT NOT NULL,
            received_at TIMESTAMPTZ NOT NULL DEFAULT now(),
            CONSTRAINT ring_replacements_pair_unique UNIQUE (old_ring, new_ring)
        )",
    )
    .statement()
    .await?;

    Ok(())
}
