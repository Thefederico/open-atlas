use std::path::{Path, PathBuf};
use std::sync::mpsc as std_mpsc;
use std::thread;

use atlas_core::AtlasError;
use rusqlite::{Connection, OpenFlags};
use tokio::sync::{mpsc, oneshot};

use crate::db::AtlasDb;

type WriteJob = Box<dyn FnOnce(&mut AtlasDb) + Send + 'static>;

const WRITER_QUEUE_CAPACITY: usize = 256;

/// Async-friendly SQLite WAL handle:
/// - Writes execute sequentially on a dedicated OS thread via a bounded `mpsc` queue
///   (never blocking Tokio worker threads).
/// - Reads on file-backed WAL databases execute via `tokio::task::spawn_blocking`
///   using a read-only connection; in-memory DBs route reads through the actor thread.
#[derive(Clone)]
pub struct StorageHandle {
    writer_tx: mpsc::Sender<WriteJob>,
    db_path: Option<PathBuf>,
}

impl StorageHandle {
    pub fn open(path: &Path) -> Result<Self, AtlasError> {
        let db = AtlasDb::open(path).map_err(AtlasError::storage)?;
        let path_owned = path.to_path_buf();
        Self::spawn_actor(db, Some(path_owned))
    }

    pub fn open_in_memory() -> Result<Self, AtlasError> {
        let db = AtlasDb::open_in_memory().map_err(AtlasError::storage)?;
        Self::spawn_actor(db, None)
    }

    fn spawn_actor(mut db: AtlasDb, db_path: Option<PathBuf>) -> Result<Self, AtlasError> {
        let (writer_tx, mut writer_rx) = mpsc::channel::<WriteJob>(WRITER_QUEUE_CAPACITY);
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<Result<(), String>>(1);

        thread::Builder::new()
            .name("atlas-sqlite-writer".to_string())
            .spawn(move || {
                let _ = ready_tx.send(Ok(()));
                while let Some(job) = writer_rx.blocking_recv() {
                    job(&mut db);
                }
            })
            .map_err(|e| AtlasError::storage(format!("Failed to spawn SQLite writer actor: {e}")))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { writer_tx, db_path }),
            Ok(Err(e)) => Err(AtlasError::storage(e)),
            Err(e) => Err(AtlasError::storage(format!("SQLite actor startup failed: {e}"))),
        }
    }

    /// Executes a write closure on the dedicated SQLite writer actor thread.
    pub async fn write<F, R>(&self, f: F) -> Result<R, AtlasError>
    where
        F: FnOnce(&mut AtlasDb) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (tx, rx) = oneshot::channel();
        let job: WriteJob = Box::new(move |db| {
            let _ = tx.send(f(db));
        });
        self.writer_tx
            .send(job)
            .await
            .map_err(|_| AtlasError::storage("SQLite writer actor channel closed"))?;
        rx.await
            .map_err(|_| AtlasError::storage("SQLite writer actor dropped response"))
    }

    /// Executes a read closure via `spawn_blocking` on a read-only WAL connection
    /// (or on the actor thread for `:memory:` databases).
    pub async fn read<F, R>(&self, f: F) -> Result<R, AtlasError>
    where
        F: FnOnce(&AtlasDb) -> R + Send + 'static,
        R: Send + 'static,
    {
        match &self.db_path {
            Some(path) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || {
                    let conn = Connection::open_with_flags(
                        &path,
                        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                    )
                    .map_err(|e| AtlasError::storage(format!("sqlite ro open error: {e}")))?;
                    let _ = conn.execute_batch("PRAGMA busy_timeout = 1500; PRAGMA query_only = ON;");
                    let db = AtlasDb { conn };
                    Ok(f(&db))
                })
                .await
                .map_err(|e| AtlasError::storage(format!("sqlite read join error: {e}")))?
            }
            None => self.write(move |db| f(db)).await,
        }
    }

    /// Synchronous helper for non-async callers (Tauri sync commands / unit tests).
    pub fn write_blocking<F, R>(&self, f: F) -> Result<R, AtlasError>
    where
        F: FnOnce(&mut AtlasDb) -> R + Send + 'static,
        R: Send + 'static,
    {
        let (tx, rx) = std_mpsc::sync_channel(1);
        let job: WriteJob = Box::new(move |db| {
            let _ = tx.send(f(db));
        });
        self.writer_tx
            .blocking_send(job)
            .map_err(|_| AtlasError::storage("SQLite writer actor channel closed"))?;
        rx.recv()
            .map_err(|_| AtlasError::storage("SQLite writer actor dropped response"))
    }

    /// Synchronous read helper (opens read-only WAL connection for file-backed DBs).
    pub fn read_blocking<F, R>(&self, f: F) -> Result<R, AtlasError>
    where
        F: FnOnce(&AtlasDb) -> R + Send + 'static,
        R: Send + 'static,
    {
        match &self.db_path {
            Some(path) => {
                let conn = Connection::open_with_flags(
                    path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .map_err(|e| AtlasError::storage(format!("sqlite ro open error: {e}")))?;
                let _ = conn.execute_batch("PRAGMA busy_timeout = 1500; PRAGMA query_only = ON;");
                let db = AtlasDb { conn };
                Ok(f(&db))
            }
            None => self.write_blocking(move |db| f(db)),
        }
    }

    pub fn db_path(&self) -> Option<&Path> {
        self.db_path.as_deref()
    }
}
