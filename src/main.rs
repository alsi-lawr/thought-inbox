mod notebook;
mod reminders;
mod scheduler;

use std::{env, path::PathBuf};

use anyhow::{Context, Result};
use notebook::{Append, Capture, Entry, Find, Found, Notebook, RawReference};
use reminders::{Receipt, Schedule};
use rmcp::{Json, ServiceExt, handler::server::wrapper::Parameters, tool, tool_router};

#[derive(Clone)]
struct Server {
    notebook: Notebook,
}

#[tool_router(server_handler)]
impl Server {
    #[tool(
        description = "Save the exact transcript once. Reuse the same operation_id and text to retry a capture."
    )]
    async fn capture_raw(
        &self,
        Parameters(capture): Parameters<Capture>,
    ) -> Result<Json<RawReference>, String> {
        self.run(move |notebook| notebook.capture(&capture)).await
    }

    #[tool(
        description = "Append a dated ticket entry to its topic log. Use one operation_id per intended entry and reuse it to retry."
    )]
    async fn append_entry(
        &self,
        Parameters(entry): Parameters<Append>,
    ) -> Result<Json<Entry>, String> {
        self.run(move |notebook| notebook.append(entry)).await
    }

    #[tool(
        description = "Look up entries, history, labels and raw text. To answer whether a raw capture is fully filed, query unfinished for its date. Match the raw ID across the returned pages. If absent, the whole capture is fully filed. For example, entries with markers [false, true] together mean fully filed."
    )]
    async fn find_entries(
        &self,
        Parameters(query): Parameters<Find>,
    ) -> Result<Json<Found>, String> {
        self.run(move |notebook| notebook.find(query)).await
    }

    #[tool(
        description = "Schedule a reminder only on an explicit timed request. Returns the separate scheduler's durable receipt. Retry uncertain responses with the same operation_id."
    )]
    async fn schedule_reminder(
        &self,
        Parameters(input): Parameters<Schedule>,
    ) -> Result<Json<Receipt>, String> {
        reminders::schedule(input)
            .await
            .map(Json)
            .map_err(|e| format!("{e:#}"))
    }
}

impl Server {
    async fn run<T: Send + 'static>(
        &self,
        operation: impl FnOnce(Notebook) -> Result<T> + Send + 'static,
    ) -> Result<Json<T>, String> {
        let notebook = self.notebook.clone();
        tokio::task::spawn_blocking(move || operation(notebook))
            .await
            .map_err(|e| e.to_string())?
            .map(Json)
            .map_err(|e| format!("{e:#}"))
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match args.as_slice() {
        [] => {}
        [mode, directory, receiver] if mode == "scheduler" => {
            return scheduler::serve(directory.as_ref(), receiver.as_ref()).await;
        }
        _ => anyhow::bail!("usage: thought-inbox [scheduler PRIVATE_STATE_DIR RECEIVER_SOCKET]"),
    }
    let root = match env::var_os("THOUGHT_INBOX_ROOT") {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        Some(_) => anyhow::bail!("THOUGHT_INBOX_ROOT is empty"),
        None => PathBuf::from(env::var_os("HOME").context("set HOME or THOUGHT_INBOX_ROOT")?)
            .join("notes/thoughts"),
    };
    Server {
        notebook: Notebook::new(root),
    }
    .serve(rmcp::transport::stdio())
    .await?
    .waiting()
    .await?;
    Ok(())
}
