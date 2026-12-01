mod filing;
mod lookup;
pub use filing::{Append, Entry};
pub use lookup::{Find, Found};

use std::{
    fs::{self, File},
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use jiff::ZonedDateTime;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, JsonSchema)]
pub struct Capture {
    /// A caller-chosen key identifying this capture across retries.
    pub operation_id: String,
    /// Original wording, including all whitespace.
    pub text: String,
}

#[derive(Serialize, JsonSchema)]
pub struct RawReference {
    pub raw_id: i64,
    pub captured_at: String,
    pub path: String,
}

#[derive(Clone)]
pub struct Notebook {
    root: PathBuf,
}

impl Notebook {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn capture(&self, capture: &Capture) -> Result<RawReference> {
        ensure!(
            !capture.operation_id.trim().is_empty(),
            "operation_id is required"
        );
        let raw = self.root.join("raw");
        fs::create_dir_all(&raw)?;
        ensure!(
            raw.symlink_metadata()?.is_dir(),
            "raw must be a notebook directory"
        );

        let mut db = self.connection()?;
        let reference = Self::reserve(&mut db, capture, &raw)?;
        self.publish(&mut db, capture, &reference, &raw)?;
        Ok(reference)
    }

    fn connection(&self) -> Result<Connection> {
        fs::create_dir_all(&self.root)?;
        let db = Connection::open_with_flags(
            self.root.join("catalogue.sqlite3"),
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_secs(10))?;
        db.execute_batch(include_str!("notebook/schema.sql"))?;
        Ok(db)
    }

    fn regular_file(&self, relative: &str) -> Result<File> {
        let path = self.root.join(relative);
        let canonical_root = self.root.canonicalize()?;
        ensure!(
            path.canonicalize()? == canonical_root.join(relative),
            "unexpected symlink in notebook path"
        );
        ensure!(
            path.metadata()?.is_file(),
            "expected a regular notebook file"
        );
        Ok(File::open(path)?)
    }

    fn reserve(db: &mut Connection, capture: &Capture, raw: &Path) -> Result<RawReference> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let read = |row: &rusqlite::Row| {
            Ok(RawReference {
                raw_id: row.get(0)?,
                captured_at: row.get(1)?,
                path: row.get(2)?,
            })
        };
        if let Some(reference) = tx
            .query_row(
                "SELECT id, captured_at, path FROM raw_captures WHERE operation_id = ?1",
                [&capture.operation_id],
                read,
            )
            .optional()?
        {
            return Ok(reference);
        }

        let captured_at = ZonedDateTime::now()
            .strftime("%Y-%m-%dT%H:%M:%S%:z")
            .to_string();
        let reference = tx.query_row(
            "INSERT INTO raw_captures (operation_id, captured_at) VALUES (?1, ?2)
             RETURNING id, captured_at, path",
            params![capture.operation_id, captured_at],
            read,
        )?;
        let pending = pending_path(raw, reference.raw_id);
        // An interrupted reservation can leave its staging file at the next unused ID.
        match fs::remove_file(&pending) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
        let mut file = File::create_new(pending)?;
        file.write_all(capture.text.as_bytes())?;
        file.sync_all()?;
        File::open(raw)?.sync_all()?;
        tx.commit()?;
        Ok(reference)
    }

    fn publish(
        &self,
        db: &mut Connection,
        capture: &Capture,
        reference: &RawReference,
        raw: &Path,
    ) -> Result<()> {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ready: bool = tx.query_row(
            "SELECT ready FROM raw_captures WHERE id = ?1",
            [reference.raw_id],
            |row| row.get(0),
        )?;
        let path = self.root.join(&reference.path);
        let pending = pending_path(raw, reference.raw_id);
        // A process can stop after rename but before the catalogue commit.
        let source = match fs::symlink_metadata(&path) {
            Ok(_) => &path,
            Err(e) if e.kind() == ErrorKind::NotFound && !ready => &pending,
            Err(e) => return Err(e).context("opening original transcript"),
        };
        ensure!(
            source.symlink_metadata()?.is_file(),
            "transcript must be a regular file"
        );
        ensure!(
            fs::read(source)? == capture.text.as_bytes(),
            "operation_id already belongs to a different transcript"
        );
        if !ready {
            if source == &pending {
                fs::rename(&pending, &path)?;
            }
            File::open(raw)?.sync_all()?;
            tx.execute(
                "UPDATE raw_captures SET ready = 1 WHERE id = ?1",
                [reference.raw_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

fn pending_path(raw: &Path, id: i64) -> PathBuf {
    raw.join(format!(".{id}.pending"))
}
