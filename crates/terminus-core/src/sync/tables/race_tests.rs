//! Rows written while a merge is between reading its target and writing it.

use super::*;

async fn database(rows: &[(&str, &str, &str)]) -> SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::query("CREATE TABLE t (id TEXT PRIMARY KEY, name TEXT, updated_at TEXT)")
        .execute(&pool)
        .await
        .unwrap();
    for row in rows {
        put(&pool, *row).await;
    }
    pool
}

async fn put(pool: &SqlitePool, (id, name, at): (&str, &str, &str)) {
    sqlx::query("INSERT OR REPLACE INTO t VALUES (?, ?, ?)")
        .bind(id)
        .bind(name)
        .bind(at)
        .execute(pool)
        .await
        .unwrap();
}

async fn name_of(pool: &SqlitePool, id: &str) -> String {
    sqlx::query_scalar("SELECT name FROM t WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_row_written_during_a_merge_survives_it() {
    let cols = ["id", "name", "updated_at"].map(String::from);
    let from = database(&[
        ("edited", "stale", "2026-02-01T00:00:00Z"),
        ("added", "stale", "2026-02-01T00:00:00Z"),
        ("quiet", "fresh", "2026-02-01T00:00:00Z"),
    ])
    .await;
    let to = database(&[
        ("edited", "old", "2026-01-01T00:00:00Z"),
        ("quiet", "old", "2026-01-01T00:00:00Z"),
    ])
    .await;
    let source = read_table(&from, "t", &cols).await.unwrap();
    let snapshot = read_table(&to, "t", &cols).await.unwrap();

    put(&to, ("edited", "newest", "2026-03-01T00:00:00Z")).await;
    put(&to, ("added", "newest", "2026-03-01T00:00:00Z")).await;
    let counts = write_newer(&to, "t", &cols, &source, &snapshot)
        .await
        .unwrap();

    assert_eq!(name_of(&to, "edited").await, "newest");
    assert_eq!(name_of(&to, "added").await, "newest");
    assert_eq!(name_of(&to, "quiet").await, "fresh");
    assert_eq!(counts, (1, 2));
}
