mod notebook;

use std::{env, path::PathBuf};

use anyhow::{Context, Result};
use notebook::{Append, Capture, Entry, Find, Found, Notebook, RawReference};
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
        description = "Find entries, including cross-references and correction history; discover topic/tag labels, list unfinished captures, or fetch one exact raw transcript."
    )]
    async fn find_entries(
        &self,
        Parameters(query): Parameters<Find>,
    ) -> Result<Json<Found>, String> {
        self.run(move |notebook| notebook.find(query)).await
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
