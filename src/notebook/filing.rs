use super::Notebook;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Seek, SeekFrom, Write},
    path::Path,
};

#[derive(Deserialize, JsonSchema)]
pub struct Append {
    /// Reuse only for a retry of this exact entry.
    pub operation_id: String,
    pub raw_id: i64,
    /// Supply either an existing ticket_id or a new_ticket_title.
    pub ticket_id: Option<String>,
    pub new_ticket_title: Option<String>,
    pub topic: String,
    pub text: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub linked_tickets: Vec<String>,
    pub supersedes_entry_id: Option<i64>,
    /// Set on the final entry once all intended parts of this raw capture are filed.
    #[serde(default)]
    pub filing_complete: bool,
}

#[derive(Serialize, JsonSchema)]
pub struct Entry {
    pub entry_id: i64,
    pub ticket_id: String,
    pub title: String,
    pub captured_at: String,
    pub topic: String,
    pub path: String,
    pub raw_id: i64,
    pub text: String,
    pub tags: Vec<String>,
    pub linked_tickets: Vec<String>,
    pub supersedes_entry_id: Option<i64>,
    pub superseded_by_entry_id: Option<i64>,
    pub marks_filing_complete: bool,
}

impl Append {
    fn normalize(&mut self) -> Result<()> {
        ensure!(
            !self.operation_id.trim().is_empty(),
            "operation_id is required"
        );
        let label = |s: &str| !s.trim().is_empty() && !s.chars().any(char::is_control);
        ensure!(
            label(&self.topic)
                && !matches!(self.topic.as_str(), "." | "..")
                && !self.topic.contains('/'),
            "topic must be one directory name"
        );
        ensure!(
            matches!(
                (&self.ticket_id, &self.new_ticket_title),
                (Some(_), None) | (None, Some(_))
            ),
            "supply one of ticket_id and new_ticket_title"
        );
        ensure!(
            self.new_ticket_title.as_deref().is_none_or(label),
            "ticket title must be one nonempty line"
        );
        ensure!(
            self.tags.iter().all(|s| label(s)),
            "tags must be nonempty single lines"
        );
        for labels in [&mut self.tags, &mut self.linked_tickets] {
            labels.sort();
            labels.dedup();
        }
        Ok(())
    }

    fn markdown(&self, id: i64, stamp: &str, ticket: &str, title: &str) -> (String, usize) {
        let mut block = format!(
            "## {stamp} · {ticket} · {title}\n\nEntry {id} · [Raw {}](../../raw/{}.md)",
            self.raw_id, self.raw_id
        );
        if !self.tags.is_empty() {
            block.push_str(&format!(" · Tags: {}", self.tags.join(", ")));
        }
        if !self.linked_tickets.is_empty() {
            block.push_str(&format!(" · Linked: {}", self.linked_tickets.join(", ")));
        }
        if let Some(old) = self.supersedes_entry_id {
            block.push_str(&format!(" · Corrects entry {old}"));
        }
        block.push_str("\n\n");
        let text_offset = block.len();
        block.push_str(&self.text);
        block.push_str("\n\n");
        (block, text_offset)
    }

    fn matches(&self, entry: &Entry, opened: bool) -> bool {
        let same_target = if opened {
            self.new_ticket_title.as_ref() == Some(&entry.title)
        } else {
            self.ticket_id.as_ref() == Some(&entry.ticket_id)
        };
        same_target
            && self.raw_id == entry.raw_id
            && self.topic == entry.topic
            && self.text == entry.text
            && self.tags == entry.tags
            && self.linked_tickets == entry.linked_tickets
            && self.supersedes_entry_id == entry.supersedes_entry_id
            && self.filing_complete == entry.marks_filing_complete
    }
}

impl Notebook {
    pub fn append(&self, mut input: Append) -> Result<Entry> {
        input.normalize()?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let prior = tx
            .query_row(
                "SELECT id, opens_ticket FROM entries WHERE operation_id = ?1",
                [&input.operation_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?;
        if let Some((id, opened)) = prior {
            self.finish_pending(&tx, id)?;
            let entry = self.read_entry(&tx, id)?;
            ensure!(
                input.matches(&entry, opened),
                "operation_id already belongs to a different entry"
            );
            tx.commit()?;
            return Ok(entry);
        }

        let id = self.reserve_entry(&tx, &input)?;
        tx.commit()?;

        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        self.finish_pending(&tx, id)?;
        let entry = self.read_entry(&tx, id)?;
        tx.commit()?;
        Ok(entry)
    }

    fn reserve_entry(&self, tx: &Connection, input: &Append) -> Result<i64> {
        let stamp: String = tx
            .query_row(
                "SELECT captured_at FROM raw_captures WHERE id = ?1 AND ready = 1",
                [input.raw_id],
                |r| r.get(0),
            )
            .context("raw capture is unavailable")?;
        let relative = format!("threads/{}/{}.md", input.topic, &stamp[..7]);
        let start = self.monthly_tail(tx, &input.topic, &relative)?;
        let (ticket, title): (String, String) = match (&input.ticket_id, &input.new_ticket_title) {
            (Some(ticket), None) => tx
                .query_row(
                    "SELECT code, title FROM tickets WHERE code = ?1",
                    [ticket],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .context("unknown ticket_id")?,
            (None, Some(title)) => tx.query_row(
                "INSERT INTO tickets(title) VALUES (?1) RETURNING code, title",
                [title],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
            _ => bail!("invalid ticket target"),
        };
        if let Some(old) = input.supersedes_entry_id {
            ensure!(
                tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM entries WHERE id=?1 AND ready=1)",
                    [old],
                    |r| r.get::<_, bool>(0)
                )?,
                "superseded entry is unavailable"
            );
        }
        let id: i64 = tx.query_row(
            "INSERT INTO entries (
                operation_id, raw_id, stamp, topic, ticket_id, opens_ticket, supersedes,
                completes, start, block_size, text_offset, text_size
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, ?10) RETURNING id",
            params![
                input.operation_id,
                input.raw_id,
                stamp,
                input.topic,
                ticket,
                input.new_ticket_title.is_some(),
                input.supersedes_entry_id,
                input.filing_complete,
                start,
                input.text.len()
            ],
            |row| row.get(0),
        )?;
        for tag in &input.tags {
            tx.execute(
                "INSERT INTO entry_tags(entry_id,tag) VALUES (?1,?2)",
                params![id, tag],
            )?;
        }
        for linked in &input.linked_tickets {
            tx.execute(
                "INSERT INTO entry_links(entry_id,ticket_id) VALUES (?1,?2)",
                params![id, linked],
            )
            .context("unknown linked ticket")?;
        }

        let (block, text_offset) = input.markdown(id, &stamp, &ticket, &title);
        tx.execute(
            "UPDATE entries SET block_size=?1,text_offset=?2 WHERE id=?3",
            params![block.len(), text_offset, id],
        )?;
        let stage = self.root.join(format!(".entry-{id}.pending"));
        // An aborted SQL reservation may leave the next unused ID's staging file.
        match fs::remove_file(&stage) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
        let mut file = File::create_new(stage)?;
        file.write_all(block.as_bytes())?;
        file.sync_all()?;
        File::open(&self.root)?.sync_all()?;
        Ok(id)
    }

    fn monthly_tail(&self, tx: &Connection, topic: &str, relative: &str) -> Result<u64> {
        let thread_dir = self.root.join("threads");
        let topic_dir = thread_dir.join(topic);
        for dir in [&thread_dir, &topic_dir] {
            match fs::create_dir(dir) {
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                result => result?,
            }
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "thread directories must be inside the notebook"
            );
        }
        // Only an interrupted writer to this same monthly log can occupy its tail.
        if let Some(id) = tx
            .query_row(
                "SELECT id FROM entries WHERE path = ?1 AND ready = 0",
                [relative],
                |r| r.get(0),
            )
            .optional()?
        {
            self.finish_pending(tx, id)?;
        }
        let path = self.root.join(relative);
        Ok(match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.is_file(), "monthly log must be a regular file");
                meta.len()
            }
            Err(e) if e.kind() == ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        })
    }

    fn finish_pending(&self, db: &Connection, id: i64) -> Result<()> {
        let range = db
            .query_row(
                "SELECT path,start,block_size FROM entries WHERE id=?1 AND ready=0",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, u64>(1)?,
                        r.get::<_, u64>(2)?,
                    ))
                },
            )
            .optional()?;
        let Some((relative, start, block_size)) = range else {
            return Ok(());
        };
        let path = self.root.join(&relative);
        let parent = path.parent().unwrap();
        ensure!(
            parent.canonicalize()?
                == self
                    .root
                    .canonicalize()?
                    .join(Path::new(&relative).parent().unwrap()),
            "unexpected symlink in thread path"
        );
        let mut log = match File::create_new(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                ensure!(
                    path.symlink_metadata()?.is_file(),
                    "monthly log must be a regular file"
                );
                OpenOptions::new().read(true).append(true).open(&path)?
            }
            Err(e) => return Err(e.into()),
        };
        let written = log
            .metadata()?
            .len()
            .checked_sub(start)
            .context("monthly log is shorter than its reserved offset")?;
        ensure!(
            written <= block_size,
            "monthly log changed beyond reserved entry"
        );
        let stage = self.root.join(format!(".entry-{id}.pending"));
        if written < block_size {
            ensure!(
                stage.symlink_metadata()?.is_file(),
                "staging path must be a regular file"
            );
            let bytes = fs::read(&stage)?;
            ensure!(bytes.len() as u64 == block_size, "incomplete staged entry");
            log.seek(SeekFrom::Start(start))?;
            if written > 0 {
                let mut prefix = vec![0; written as usize];
                log.read_exact(&mut prefix)?;
                ensure!(
                    bytes.starts_with(&prefix),
                    "monthly log changed inside reserved entry"
                );
            }
            log.write_all(&bytes[written as usize..])?;
        }
        log.sync_all()?;
        File::open(parent)?.sync_all()?;
        // After the complete range is durable, a replay can finish without its staging file.
        match fs::remove_file(stage) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
        db.execute("UPDATE entries SET ready=1 WHERE id=?1", [id])?;
        Ok(())
    }

    pub(super) fn read_entry(&self, db: &Connection, id: i64) -> Result<Entry> {
        let (mut entry, offset, size) = db.query_row(
            "SELECT e.ticket_id,t.title,e.stamp,e.topic,e.path,e.raw_id,e.supersedes,
                    (SELECT id FROM entries WHERE supersedes=e.id AND ready=1),e.completes,
                    e.start+e.text_offset,e.text_size
             FROM entries e JOIN tickets t ON t.code=e.ticket_id WHERE e.id=?1 AND e.ready=1",
            [id],
            |r| {
                Ok((
                    Entry {
                        entry_id: id,
                        ticket_id: r.get(0)?,
                        title: r.get(1)?,
                        captured_at: r.get(2)?,
                        topic: r.get(3)?,
                        path: r.get(4)?,
                        raw_id: r.get(5)?,
                        text: String::new(),
                        tags: vec![],
                        linked_tickets: vec![],
                        supersedes_entry_id: r.get(6)?,
                        superseded_by_entry_id: r.get(7)?,
                        marks_filing_complete: r.get(8)?,
                    },
                    r.get::<_, u64>(9)?,
                    r.get::<_, usize>(10)?,
                ))
            },
        )?;
        let mut file = self.regular_file(&entry.path)?;
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; size];
        file.read_exact(&mut bytes)?;
        entry.text = String::from_utf8(bytes)?;
        entry.tags = strings(
            db,
            "SELECT tag FROM entry_tags WHERE entry_id=?1 ORDER BY tag",
            id,
        )?;
        entry.linked_tickets = strings(
            db,
            "SELECT ticket_id FROM entry_links WHERE entry_id=?1 ORDER BY ticket_id",
            id,
        )?;
        Ok(entry)
    }
}

fn strings(db: &Connection, sql: &str, id: i64) -> Result<Vec<String>> {
    Ok(db
        .prepare(sql)?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}
