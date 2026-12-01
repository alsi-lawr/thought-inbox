use anyhow::{Context, Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{env, path::Path, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    time::timeout,
};

#[derive(Deserialize, Serialize, JsonSchema)]
pub struct Schedule {
    /// An idempotency key for this explicit scheduling request.
    pub operation_id: String,
    /// Local date/time, offset and named zone, e.g. 2027-01-12T09:00:00+00:00[Europe/London].
    pub due_at: String,
    pub text: String,
    pub first_action: Option<String>,
    pub ticket_id: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema)]
pub struct Receipt {
    pub reminder_id: i64,
    pub generation: i64,
    /// Confirmed time including the offset and timezone.
    pub due_at: String,
    pub status: Status,
}

#[derive(Serialize, Deserialize, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Scheduled,
    Delivered,
    Done,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    Schedule(Schedule),
    Snooze {
        reminder_id: i64,
        generation: i64,
        due_at: String,
    },
    Done {
        reminder_id: i64,
        generation: i64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Accepted(Receipt),
    Rejected(String),
}

#[derive(Serialize)]
pub struct Delivery {
    pub reminder_id: i64,
    pub generation: i64,
    pub due_at: String,
    pub text: String,
    pub first_action: Option<String>,
    pub ticket_id: Option<String>,
}

#[derive(Deserialize)]
pub struct DeliveryAck {
    pub reminder_id: i64,
    pub generation: i64,
}

pub async fn schedule(input: Schedule) -> Result<Receipt> {
    let socket = env::var_os("THOUGHT_INBOX_SCHEDULER_SOCKET").context(
        "scheduler unavailable because THOUGHT_INBOX_SCHEDULER_SOCKET is not configured",
    )?;
    let response = exchange(Path::new(&socket), &Request::Schedule(input))
        .await
        .context("scheduler confirmation unavailable. Retry with the same operation_id")?;
    match response {
        Reply::Accepted(receipt) => Ok(receipt),
        Reply::Rejected(message) => anyhow::bail!("scheduler rejected the request: {message}"),
    }
}

pub async fn exchange<T: Serialize, R: DeserializeOwned>(socket: &Path, request: &T) -> Result<R> {
    timeout(Duration::from_secs(5), async {
        let mut stream = UnixStream::connect(socket).await?;
        send(&mut stream, request).await?;
        read(&mut stream).await
    })
    .await
    .context("socket request timed out")?
}

pub async fn send<T: Serialize>(stream: &mut UnixStream, value: &T) -> Result<()> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    Ok(())
}

pub async fn read<T: DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let mut bytes = Vec::new();
    BufReader::new(stream.take(1024 * 1024))
        .read_until(b'\n', &mut bytes)
        .await?;
    ensure!(
        bytes.last() == Some(&b'\n'),
        "incomplete or oversized scheduler message"
    );
    Ok(serde_json::from_slice(&bytes)?)
}
