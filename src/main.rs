mod notebook;

use std::{env, path::PathBuf};

use anyhow::{Context, Result};
use notebook::{Capture, Notebook, RawReference};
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
        let notebook = self.notebook.clone();
        tokio::task::spawn_blocking(move || notebook.capture(&capture))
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
