//! SQLite, the same way `up` and `tutor` do it: WAL, one writer connection
//! and a pool of read-only readers, versioned migrations run at start-up.

use anyhow::{Context, Result};
use r2d2_sqlite::SqliteConnectionManager;
use rusqlite::Connection;
use std::path::PathBuf;
use std::sync::Arc;

pub type Conn = r2d2::PooledConnection<SqliteConnectionManager>;

/// Schema changes, in order. Never edit a shipped one; add the next file.
const MIGRATIONS: &[(&str, &str)] = &[
    ("0001_init", include_str!("migrations/0001_init.sql")),
    ("0002_chat", include_str!("migrations/0002_chat.sql")),
    ("0003_bots", include_str!("migrations/0003_bots.sql")),
    ("0004_coach", include_str!("migrations/0004_coach.sql")),
    ("0005_calls", include_str!("migrations/0005_calls.sql")),
    ("0006_friends", include_str!("migrations/0006_friends.sql")),
];

fn configure(conn: &Connection) -> rusqlite::Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")
}

#[derive(Clone)]
pub struct Db(Arc<Inner>);

struct Inner {
    writer: r2d2::Pool<SqliteConnectionManager>,
    readers: r2d2::Pool<SqliteConnectionManager>,
    temp: Option<PathBuf>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Some(p) = &self.temp {
            for suffix in ["", "-wal", "-shm"] {
                let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
            }
        }
    }
}

fn pool(path: &str, size: u32, read_only: bool) -> Result<r2d2::Pool<SqliteConnectionManager>> {
    let manager = SqliteConnectionManager::file(path).with_init(move |c| {
        configure(c)?;
        if read_only {
            c.execute_batch("PRAGMA query_only = ON;")?;
        }
        Ok(())
    });
    r2d2::Pool::builder()
        .max_size(size)
        .min_idle(Some(size))
        .connection_timeout(std::time::Duration::from_secs(30))
        .test_on_check_out(false)
        .build(manager)
        .with_context(|| format!("opening {path}"))
}

impl Db {
    pub fn open(path: &str) -> Result<Db> {
        Self::open_inner(path, None)
    }

    fn open_inner(path: &str, temp: Option<PathBuf>) -> Result<Db> {
        if let Some(dir) = std::path::Path::new(path).parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).ok();
            }
        }
        let mut conn = Connection::open(path).with_context(|| format!("opening {path}"))?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        configure(&conn)?;
        migrate(&mut conn)?;
        drop(conn);
        Ok(Db(Arc::new(Inner { writer: pool(path, 1, false)?, readers: pool(path, 4, true)?, temp })))
    }

    #[cfg(test)]
    pub fn temp() -> Db {
        let p = std::env::temp_dir().join(format!("cheese-test-{}.db", crate::util::token(8)));
        Self::open_inner(p.to_str().unwrap(), Some(p.clone())).unwrap()
    }

    /// The one write connection. Never hold it across an `.await`.
    pub fn write(&self) -> Conn {
        self.0.writer.get().expect("database writer")
    }

    /// A read-only connection.
    pub fn read(&self) -> Conn {
        self.0.readers.get().expect("database reader")
    }
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL)")?;
    for (name, sql) in MIGRATIONS {
        let done: bool = conn.query_row("SELECT count(*) FROM schema_migrations WHERE name = ?1", [name], |r| r.get::<_, i64>(0))? > 0;
        if done {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migration {name}"))?;
        tx.execute("INSERT INTO schema_migrations (name, applied_at) VALUES (?1, ?2)", rusqlite::params![name, now()])?;
        tx.commit()?;
        tracing::info!(%name, "migrated");
    }
    Ok(())
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}
