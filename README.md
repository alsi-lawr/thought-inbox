# Thought inbox

A local Markdown notebook for passing thoughts and ongoing threads. The Codex skill interprets a note and chooses where to file it. The Rust MCP server keeps the original wording, assigns notebook IDs and records entries in monthly topic logs.

## Set up Codex

Run these commands on the machine hosting your Codex session, including the host for Codex Remote. You need Codex CLI and Nix with flakes enabled. Run the following commands from this checkout.

```sh
source_dir=$(pwd -P)
notebook_dir="${THOUGHT_INBOX_ROOT:-$HOME/notes/thoughts}"
skills_dir="${CODEX_HOME:-$HOME/.codex}/skills"
mkdir -p "$notebook_dir" "$skills_dir"
ln -s "$source_dir/skills/thought-inbox" "$skills_dir/thought-inbox"
codex mcp add thought-inbox --env "THOUGHT_INBOX_ROOT=$notebook_dir" -- nix run "$source_dir"
```

The skill link and MCP registration apply to this Codex home, so a fresh chat can find the same notebook. Keep the checkout at the registered path. For an isolated trial, point Codex at a temporary home and set `THOUGHT_INBOX_ROOT` to a temporary notebook directory before registration. `codex mcp get thought-inbox` shows the registered command. The server defaults to `~/notes/thoughts` if `THOUGHT_INBOX_ROOT` is unset.

Open a new chat with `codex -C "$notebook_dir"`. In Codex Remote, select that same host workspace. The skill picker should list `thought-inbox`, and `/mcp` should show the server and its tools. You can also call the skill explicitly with `$thought-inbox`.

## Use the notebook

In the thoughts workspace, type or dictate a thought. “The ferry scene needs a broken clock. Separately, check the tide table for chapter three.” can become two tickets under writing. In another workspace, “Park this in my thoughts” supplies the capture intent.

Ask “Where was I with the ferry scene?” in a later chat to pick up the thread. “I meant the station scene, not the ferry scene” can correct a filing. The source stays in `raw/<id>.md`. Entries live in `threads/<topic>/YYYY-MM.md`. Stable ticket IDs such as `T-042` connect entries across months. SQLite holds the references, labels and filing state. Use the filing tools for corrections so later lookups can follow the history.

For local development use `nix develop -c cargo build --locked`. `nix run` launches the stdio MCP server.
