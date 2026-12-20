//! Versioned PostgreSQL schema migrations (§17.4, CL-FR-38).
//!
//! Every process applies pending migrations at startup, and `contractlens-server migrate`
//! does so explicitly (a Helm pre-install/pre-upgrade Job, a rehearsal against a restored
//! backup). Migrations run in one transaction under a transaction-scoped advisory lock, so
//! API and worker replicas starting together wait for one migrator instead of racing on
//! `CREATE TABLE` (which can fail with a `pg_type` unique violation). A database whose schema
//! is newer than this binary supports is refused: an older binary must not write a schema it
//! does not know (roll forward, or restore the pre-upgrade backup).
//!
//! Rules: an applied version is never edited; new DDL is a new version, additive and
//! readable by the previous release (forward-compatible metadata), and documents keep
//! reading rows written by older versions (for example `doc IS NULL` rows of version 1).

/// The schema version this binary writes and understands.
pub const SCHEMA_VERSION: i32 = 4;

/// Migrations by version. Statements are idempotent where PostgreSQL allows it, so a
/// database migrated by a release that recorded versions differently converges.
pub const MIGRATIONS: &[(i32, &[&str])] = &[
    (
        1,
        &[
            "CREATE TABLE IF NOT EXISTS cl_objects (kind TEXT NOT NULL, id TEXT NOT NULL, project TEXT NOT NULL, body JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(), PRIMARY KEY (kind, id))",
            "CREATE INDEX IF NOT EXISTS cl_objects_project ON cl_objects (kind, project, id)",
            "CREATE TABLE IF NOT EXISTS cl_events (job TEXT NOT NULL, seq BIGINT NOT NULL, body JSONB NOT NULL, PRIMARY KEY (job, seq))",
            "CREATE TABLE IF NOT EXISTS cl_idempotency (scope TEXT PRIMARY KEY, hash TEXT NOT NULL, ref TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now())",
            "CREATE TABLE IF NOT EXISTS cl_deliveries (id TEXT PRIMARY KEY, received_at BIGINT NOT NULL)",
        ],
    ),
    (
        2,
        // The exact JSON text of every document. JSONB rewrites number spelling (`5.0E-1`
        // becomes `0.50`) and rejects NUL, which would break digests computed over that
        // text; `body` stays as a query copy, `doc` is authoritative (NULL in rows written
        // by version 1, which are read from `body`).
        &["ALTER TABLE cl_objects ADD COLUMN IF NOT EXISTS doc TEXT"],
    ),
    (
        3,
        &[
            // Transactional outbox for job state events (at-least-once, deduplicated).
            "CREATE TABLE IF NOT EXISTS cl_outbox (id BIGSERIAL PRIMARY KEY, dedup_key TEXT NOT NULL UNIQUE, topic TEXT NOT NULL, body JSONB NOT NULL, created_at BIGINT NOT NULL, delivered_at BIGINT, claimed_by TEXT, claim_until BIGINT, attempts INT NOT NULL DEFAULT 0)",
            "CREATE INDEX IF NOT EXISTS cl_outbox_pending ON cl_outbox (id) WHERE delivered_at IS NULL",
            // CAS pins: the last time each digest was written (the collector's lock rows).
            "CREATE TABLE IF NOT EXISTS cl_cas (digest TEXT PRIMARY KEY, size BIGINT NOT NULL, touched_at BIGINT NOT NULL)",
            // Project deletion and housekeeping scans.
            "CREATE INDEX IF NOT EXISTS cl_objects_by_project ON cl_objects (project)",
            "CREATE INDEX IF NOT EXISTS cl_idempotency_ref ON cl_idempotency (ref)",
            "CREATE INDEX IF NOT EXISTS cl_idempotency_created ON cl_idempotency (created_at)",
            "CREATE INDEX IF NOT EXISTS cl_deliveries_received ON cl_deliveries (received_at)",
        ],
    ),
    (
        4,
        // Claiming and admission filter active jobs by state: a partial index keeps that set
        // small however many finished jobs accumulate. Earlier builds created it outside the
        // versioned schema, so it may exist already.
        &[
            "CREATE INDEX IF NOT EXISTS cl_objects_active_jobs ON cl_objects ((body->>'state'), project, id) WHERE kind = 'job' AND body->>'state' IN ('queued', 'running')",
        ],
    ),
];

/// What a migration run found and did.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    /// Schema version before the run (0: empty database).
    pub from: i32,
    /// Schema version after the run.
    pub to: i32,
    pub supported: i32,
    pub applied: Vec<i32>,
}

/// The advisory lock key of the migrator, per database schema (tests and side-by-side
/// installs may use several schemas of one database).
const LOCK: &str =
    "SELECT pg_advisory_xact_lock(hashtext(current_schema() || '.contractlens.migrate'))";

#[cfg(feature = "postgres")]
pub async fn migrate(pool: &sqlx::PgPool) -> Result<Report, String> {
    run(pool, true).await
}

/// The current and supported versions without changing anything.
#[cfg(feature = "postgres")]
pub async fn check(pool: &sqlx::PgPool) -> Result<Report, String> {
    run(pool, false).await
}

#[cfg(feature = "postgres")]
async fn run(pool: &sqlx::PgPool, apply: bool) -> Result<Report, String> {
    let err = |e: sqlx::Error| {
        format!(
            "migration failed: {}",
            crate::telemetry::redact(&e.to_string())
        )
    };
    let mut tx = pool.begin().await.map_err(err)?;
    sqlx::query(LOCK).execute(&mut *tx).await.map_err(err)?;
    let exists: (bool,) = sqlx::query_as("SELECT to_regclass('cl_schema_version') IS NOT NULL")
        .fetch_one(&mut *tx)
        .await
        .map_err(err)?;
    let from = if exists.0 {
        let (v,): (Option<i32>,) = sqlx::query_as("SELECT MAX(version) FROM cl_schema_version")
            .fetch_one(&mut *tx)
            .await
            .map_err(err)?;
        v.unwrap_or(0)
    } else {
        0
    };
    if from > SCHEMA_VERSION {
        return Err(format!(
            "the metadata database has schema version {from}, newer than this server supports ({SCHEMA_VERSION}): run a release that supports it (roll forward) or restore the backup taken before the upgrade"
        ));
    }
    let mut applied = vec![];
    if apply {
        sqlx::query("CREATE TABLE IF NOT EXISTS cl_schema_version (version INT PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())")
            .execute(&mut *tx)
            .await
            .map_err(err)?;
        for (v, stmts) in MIGRATIONS.iter().filter(|(v, _)| *v > from) {
            for s in *stmts {
                sqlx::query(*s).execute(&mut *tx).await.map_err(err)?;
            }
            sqlx::query(
                "INSERT INTO cl_schema_version (version) VALUES ($1) ON CONFLICT DO NOTHING",
            )
            .bind(v)
            .execute(&mut *tx)
            .await
            .map_err(err)?;
            applied.push(*v);
        }
        tx.commit().await.map_err(err)?;
    }
    Ok(Report {
        from,
        to: if apply {
            SCHEMA_VERSION.max(from)
        } else {
            from
        },
        supported: SCHEMA_VERSION,
        applied,
    })
}

/// `contractlens-server migrate [--check]`: prints a JSON report; exit 0 when the schema is
/// current (after migrating, or already), 1 when `--check` finds pending migrations, 5 on
/// errors (including a schema newer than this binary).
pub async fn cli(cfg: &crate::state::Config, check_only: bool) -> i32 {
    let Some(url) = &cfg.database_url else {
        tracing::error!(
            "migrate needs a PostgreSQL databaseUrl (the file store has no migrations)"
        );
        return 5;
    };
    #[cfg(feature = "postgres")]
    {
        let pw = match cfg.database_password() {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(error = %crate::telemetry::redact(&e), "migration failed");
                return 5;
            }
        };
        let pool = match crate::db::PgDb::pool_only(url, pw.as_deref()).await {
            Ok(p) => p,
            Err(e) => {
                tracing::error!(error = %crate::telemetry::redact(&e), "migration failed");
                return 5;
            }
        };
        let r = if check_only {
            check(&pool).await
        } else {
            migrate(&pool).await
        };
        match r {
            Ok(r) => {
                println!("{}", serde_json::to_string(&r).unwrap_or_default());
                if check_only && r.from < r.supported {
                    1
                } else {
                    0
                }
            }
            Err(e) => {
                tracing::error!(error = %crate::telemetry::redact(&e), "migration failed");
                5
            }
        }
    }
    #[cfg(not(feature = "postgres"))]
    {
        let _ = (url, check_only);
        tracing::error!("migrate: built without PostgreSQL support");
        5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_contiguous_and_end_at_the_supported_version() {
        let vs: Vec<i32> = MIGRATIONS.iter().map(|(v, _)| *v).collect();
        assert_eq!(vs, (1..=SCHEMA_VERSION).collect::<Vec<_>>());
    }
}
