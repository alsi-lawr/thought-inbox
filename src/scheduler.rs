use crate::reminders::{self, Delivery, DeliveryAck, Receipt, Reply, Request, Schedule, Status};
use anyhow::{Context, Result, bail, ensure};
use jiff::{Timestamp, ZonedDateTime};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    fs::{self, File},
    io::ErrorKind,
    os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt},
    path::Path,
    time::Duration,
};
use tokio::{
    net::UnixListener,
    time::{interval, timeout},
};

pub async fn serve(directory: &Path, receiver: &Path) -> Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(directory) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        result => result?,
    }
    let meta = directory.symlink_metadata()?;
    ensure!(
        meta.is_dir() && meta.mode() & 0o077 == 0,
        "scheduler state requires a private directory (mode 0700)"
    );
    let lock = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("scheduler.lock"))?;
    lock.try_lock()
        .context("another scheduler owns this state directory")?;

    let mut db = Connection::open(directory.join("reminders.sqlite3"))?;
    db.execute_batch(
        "PRAGMA foreign_keys=ON;
         PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS reminders (
            id INTEGER PRIMARY KEY, operation_id TEXT NOT NULL UNIQUE, request_json TEXT NOT NULL,
            due_at TEXT NOT NULL, run_at INTEGER NOT NULL, generation INTEGER NOT NULL DEFAULT 1,
            status TEXT NOT NULL DEFAULT 'scheduled' CHECK(status IN ('scheduled','delivered','done'))
         );
         CREATE INDEX IF NOT EXISTS due_reminders ON reminders(run_at, id) WHERE status='scheduled';
         CREATE TABLE IF NOT EXISTS actions (
            reminder_id INTEGER NOT NULL REFERENCES reminders(id), generation INTEGER NOT NULL,
            command_json TEXT NOT NULL, PRIMARY KEY(reminder_id, generation)
         );"
    )?;
    let socket = directory.join("scheduler.sock");
    match socket.symlink_metadata() {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&socket)?,
        Ok(_) => bail!("scheduler.sock already exists and is not a socket"),
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let listener = UnixListener::bind(socket)?;
    let mut ticks = interval(Duration::from_millis(250));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            connection = listener.accept() => {
                let (mut stream, _) = connection?;
                let result = timeout(Duration::from_secs(2), reminders::read(&mut stream)).await;
                let reply = match result {
                    Ok(Ok(request)) => match handle(&mut db, request, Timestamp::now()) {
                        Ok(receipt) => Reply::Accepted(receipt),
                        Err(e) => Reply::Rejected(format!("{e:#}")),
                    },
                    Ok(Err(e)) => Reply::Rejected(e.to_string()),
                    Err(_) => Reply::Rejected("scheduler request timed out".into()),
                };
                // A client can disconnect after commit. Its operation stays replayable.
                let _ = timeout(Duration::from_secs(2), reminders::send(&mut stream, &reply)).await;
            }
            _ = ticks.tick() => {
                deliver_due(&db, receiver, Timestamp::now().as_millisecond()).await?;
            }
        }
    }
}

fn due_millis(value: &str, now: Timestamp) -> Result<i64> {
    let (with_offset, _) = value
        .split_once('[')
        .context("due_at requires an offset and a named timezone")?;
    let instant: Timestamp = with_offset
        .parse()
        .context("due_at requires a UTC offset")?;
    let local: ZonedDateTime = value.parse().context("invalid time, offset, or timezone")?;
    ensure!(
        local.time_zone().iana_name().is_some()
            && instant == local.timestamp()
            && (!with_offset.ends_with(['Z', 'z']) || local.offset() == jiff::tz::Offset::UTC),
        "due_at requires a matching named timezone and offset"
    );
    ensure!(instant > now, "due_at must be in the future");
    ensure!(
        instant.subsec_nanosecond() % 1_000_000 == 0,
        "use millisecond precision or coarser"
    );
    Ok(instant.as_millisecond())
}

fn receipt(db: &Connection, id: i64) -> Result<Receipt> {
    let (generation, due_at, status): (i64, String, String) = db
        .query_row(
            "SELECT generation, due_at, status FROM reminders WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .context("unknown reminder")?;
    let status = match status.as_str() {
        "scheduled" => Status::Scheduled,
        "delivered" => Status::Delivered,
        "done" => Status::Done,
        _ => bail!("invalid reminder status"),
    };
    Ok(Receipt {
        reminder_id: id,
        generation,
        due_at,
        status,
    })
}

fn handle(db: &mut Connection, request: Request, now: Timestamp) -> Result<Receipt> {
    let tx = db.transaction()?;
    let id = match &request {
        Request::Schedule(input) => reserve(&tx, input, now)?,
        Request::Snooze {
            reminder_id,
            generation,
            due_at,
        } => {
            act(&tx, &request, *reminder_id, *generation, Some(due_at), now)?;
            *reminder_id
        }
        Request::Done {
            reminder_id,
            generation,
        } => {
            act(&tx, &request, *reminder_id, *generation, None, now)?;
            *reminder_id
        }
    };
    let outcome = receipt(&tx, id)?;
    tx.commit()?;
    Ok(outcome)
}

fn reserve(db: &Connection, input: &Schedule, now: Timestamp) -> Result<i64> {
    ensure!(
        !input.operation_id.trim().is_empty() && !input.text.trim().is_empty(),
        "operation_id and text are required"
    );
    let serialized = serde_json::to_string(input)?;
    let prior = db
        .query_row(
            "SELECT id, request_json FROM reminders WHERE operation_id=?1",
            [&input.operation_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    if let Some((id, original)) = prior {
        ensure!(
            serialized == original,
            "operation_id already belongs to a different reminder"
        );
        return Ok(id);
    }
    let due = due_millis(&input.due_at, now)?;
    Ok(db.query_row(
        "INSERT INTO reminders(operation_id, request_json, due_at, run_at) VALUES (?1,?2,?3,?4) RETURNING id",
        params![input.operation_id,serialized,input.due_at,due], |row|row.get(0),
    )?)
}

fn act(
    db: &Connection,
    request: &Request,
    id: i64,
    generation: i64,
    snooze_until: Option<&str>,
    now: Timestamp,
) -> Result<()> {
    let command = serde_json::to_string(request)?;
    let prior: Option<String> = db
        .query_row(
            "SELECT command_json FROM actions WHERE reminder_id=?1 AND generation=?2",
            params![id, generation],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(prior) = prior {
        ensure!(
            prior == command,
            "this delivery already received a different action"
        );
        return Ok(());
    }
    let current = receipt(db, id)?;
    ensure!(
        current.generation == generation && current.status != Status::Done,
        "stale or completed reminder"
    );
    if let Some(due_at) = snooze_until {
        let due = due_millis(due_at, now)?;
        db.execute("UPDATE reminders SET due_at=?1, run_at=?2, generation=generation+1, status='scheduled' WHERE id=?3",
            params![due_at,due,id])?;
    } else {
        db.execute("UPDATE reminders SET status='done' WHERE id=?1", [id])?;
    }
    db.execute(
        "INSERT INTO actions(reminder_id,generation,command_json) VALUES (?1,?2,?3)",
        params![id, generation, command],
    )?;
    Ok(())
}

async fn deliver_due(db: &Connection, receiver: &Path, now: i64) -> Result<()> {
    let next = db
        .query_row(
            "SELECT id, generation, due_at, request_json FROM reminders
        WHERE status='scheduled' AND run_at <= ?1 ORDER BY run_at, id LIMIT 1",
            [now],
            |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((id, generation, due_at, original)) = next else {
        return Ok(());
    };
    let input: Schedule = serde_json::from_str(&original)?;
    let notice = Delivery {
        reminder_id: id,
        generation,
        due_at,
        text: input.text,
        first_action: input.first_action,
        ticket_id: input.ticket_id,
    };
    let ack: Result<DeliveryAck> = reminders::exchange(receiver, &notice).await;
    if matches!(ack, Ok(a) if a.reminder_id == id && a.generation == generation) {
        db.execute("UPDATE reminders SET status='delivered' WHERE id=?1", [id])?;
    } else {
        // Reuse the delivery identity after a lost receiver acknowledgement.
        db.execute(
            "UPDATE reminders SET run_at=?1 WHERE id=?2",
            params![Timestamp::now().as_millisecond() + 5_000, id],
        )?;
    }
    Ok(())
}
