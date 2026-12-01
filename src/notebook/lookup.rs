use super::{Entry, Notebook, RawReference};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params_from_iter, types::Value};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::io::Read;

#[derive(Deserialize, JsonSchema)]
pub struct Find {
    pub query: Query,
}

#[derive(Serialize, JsonSchema)]
pub struct Found {
    pub result: Matches,
}

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Query {
    /// Chronological entries. Tags must all match. A ticket lookup includes links.
    Entries {
        entry_id: Option<i64>,
        raw_id: Option<i64>,
        ticket_id: Option<String>,
        topic: Option<String>,
        #[serde(default)]
        tags: Vec<String>,
        /// First inclusive local capture date (YYYY-MM-DD).
        from: Option<String>,
        /// Last inclusive local capture date (YYYY-MM-DD).
        through: Option<String>,
        #[serde(flatten)]
        page: Page,
    },
    /// Original captures with no final filing marker. Look up entries by raw_id to resume.
    Unfinished {
        from: Option<String>,
        through: Option<String>,
        #[serde(flatten)]
        page: Page,
    },
    /// Fetch one exact original transcript.
    Raw { raw_id: i64 },
    /// Discover existing topics or tags in alphabetical order.
    Labels {
        label: Label,
        prefix: Option<String>,
        #[serde(flatten)]
        page: Page,
    },
}

#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Label {
    Topic,
    Tag,
}

#[derive(Deserialize, JsonSchema)]
pub struct Page {
    /// Number of matches to skip. Use next_offset to continue a page.
    #[serde(default)]
    offset: u32,
    /// Between 1 and 100, defaults to 20.
    limit: Option<u32>,
}

#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Matches {
    Entries {
        entries: Vec<Entry>,
        next_offset: Option<u64>,
    },
    Unfinished {
        captures: Vec<RawReference>,
        next_offset: Option<u64>,
    },
    Raw {
        capture: RawReference,
        text: String,
    },
    Labels {
        labels: Vec<String>,
        next_offset: Option<u64>,
    },
}

impl Page {
    fn read<T>(
        &self,
        db: &Connection,
        mut sql: String,
        mut args: Vec<Value>,
        read: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>,
    ) -> Result<(Vec<T>, Option<u64>)> {
        let limit = self.limit.unwrap_or(20);
        ensure!(
            (1..=100).contains(&limit),
            "limit must be between 1 and 100"
        );
        sql.push_str(" LIMIT ? OFFSET ?");
        args.extend([Value::from(limit + 1), Value::from(self.offset)]);
        let mut items = db
            .prepare(&sql)?
            .query_map(params_from_iter(args), read)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = items.len() > limit as usize;
        items.truncate(limit as usize);
        Ok((
            items,
            more.then_some(u64::from(self.offset) + u64::from(limit)),
        ))
    }
}

impl Notebook {
    pub fn find(&self, input: Find) -> Result<Found> {
        let mut db = self.connection()?;
        let tx = db.transaction()?;
        let result = match input.query {
            Query::Raw { raw_id } => {
                let capture = tx
                    .query_row(
                        "SELECT id,captured_at,path FROM raw_captures WHERE id=? AND ready=1",
                        [raw_id],
                        raw_ref,
                    )
                    .context("raw capture is unavailable")?;
                let mut text = String::new();
                self.regular_file(&capture.path)?
                    .read_to_string(&mut text)?;
                Matches::Raw { capture, text }
            }
            Query::Labels {
                label,
                prefix,
                page,
            } => {
                let (select, column) = match label {
                    Label::Topic => ("SELECT DISTINCT topic FROM entries WHERE ready=1", "topic"),
                    Label::Tag => (
                        "SELECT DISTINCT t.tag FROM entry_tags t JOIN entries e ON e.id=t.entry_id WHERE e.ready=1",
                        "t.tag",
                    ),
                };
                let mut sql = select.to_owned();
                let mut args = Vec::new();
                if let Some(prefix) = prefix {
                    sql.push_str(&format!(" AND substr({column},1,length(?))=?"));
                    args.extend([Value::from(prefix.clone()), Value::from(prefix)]);
                }
                sql.push_str(&format!(" ORDER BY {column}"));
                let (labels, next_offset) = page.read(&tx, sql, args, |r| r.get(0))?;
                Matches::Labels {
                    labels,
                    next_offset,
                }
            }
            Query::Unfinished {
                from,
                through,
                page,
            } => {
                let mut sql = "SELECT r.id,r.captured_at,r.path FROM raw_captures r WHERE r.ready=1
                    AND NOT EXISTS (SELECT 1 FROM entries WHERE raw_id=r.id AND ready=1 AND completes=1)".to_owned();
                let mut args = Vec::new();
                date_filters(&mut sql, &mut args, "r.captured_at", from, through)?;
                sql.push_str(" ORDER BY unixepoch(r.captured_at), r.id");
                let (captures, next_offset) = page.read(&tx, sql, args, raw_ref)?;
                Matches::Unfinished {
                    captures,
                    next_offset,
                }
            }
            Query::Entries {
                entry_id,
                raw_id,
                ticket_id,
                topic,
                tags,
                from,
                through,
                page,
            } => {
                let mut sql = "SELECT e.id FROM entries e WHERE e.ready=1".to_owned();
                let mut args = Vec::new();
                for (column, value) in [
                    ("e.id", entry_id.map(Value::from)),
                    ("e.raw_id", raw_id.map(Value::from)),
                    ("e.topic", topic.map(Value::from)),
                ] {
                    if let Some(value) = value {
                        sql.push_str(&format!(" AND {column}=?"));
                        args.push(value);
                    }
                }
                if let Some(ticket) = ticket_id {
                    sql.push_str(
                        " AND e.id IN (SELECT id FROM entries WHERE ticket_id=?
                         UNION SELECT entry_id FROM entry_links WHERE ticket_id=?)",
                    );
                    args.extend([Value::from(ticket.clone()), Value::from(ticket)]);
                }
                for tag in tags {
                    sql.push_str(" AND e.id IN (SELECT entry_id FROM entry_tags WHERE tag=?)");
                    args.push(Value::from(tag));
                }
                date_filters(&mut sql, &mut args, "e.stamp", from, through)?;
                sql.push_str(" ORDER BY unixepoch(e.stamp),e.id");
                let (ids, next_offset) = page.read(&tx, sql, args, |r| r.get::<_, i64>(0))?;
                let entries = ids
                    .into_iter()
                    .map(|id| self.read_entry(&tx, id))
                    .collect::<Result<_>>()?;
                Matches::Entries {
                    entries,
                    next_offset,
                }
            }
        };
        Ok(Found { result })
    }
}

fn raw_ref(row: &rusqlite::Row) -> rusqlite::Result<RawReference> {
    Ok(RawReference {
        raw_id: row.get(0)?,
        captured_at: row.get(1)?,
        path: row.get(2)?,
    })
}

fn date_filters(
    sql: &mut String,
    args: &mut Vec<Value>,
    column: &str,
    from: Option<String>,
    through: Option<String>,
) -> Result<()> {
    for (op, bound) in [(">=", from), ("<=", through)] {
        if let Some(bound) = bound {
            let date: jiff::civil::Date = bound.parse().context("expected YYYY-MM-DD")?;
            ensure!(date.to_string() == bound, "expected YYYY-MM-DD");
            sql.push_str(&format!(" AND substr({column},1,10){op}?"));
            args.push(Value::from(bound));
        }
    }
    Ok(())
}
