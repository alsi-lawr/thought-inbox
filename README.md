# Thought inbox

A local Markdown notebook for passing thoughts and ongoing threads. The Codex skill interprets a note and chooses where to file it. The Rust MCP server keeps the original wording, assigns notebook IDs and records entries in monthly topic logs.

## Set up Codex

Run these commands on the machine hosting your Codex session, including the host for Codex Remote. You need Codex CLI and Nix with flakes enabled. Run the following commands from this checkout.

```sh
source_dir=$(pwd -P)
notebook_dir="${THOUGHT_INBOX_ROOT:-$HOME/notes/thoughts}"
skills_dir="${CODEX_HOME:-$HOME/.codex}/skills"
mkdir -p "$notebook_dir" "$skills_dir"
ln -sT "$source_dir/skills/thought-inbox" "$skills_dir/thought-inbox"
codex mcp add thought-inbox --env "THOUGHT_INBOX_ROOT=$notebook_dir" -- nix run "$source_dir"
```

The skill link and MCP registration apply to this Codex home, so a fresh chat can find the same notebook. Keep the checkout at the registered path. For an isolated trial, point Codex at a temporary home and set `THOUGHT_INBOX_ROOT` to a temporary notebook directory before registration. `codex mcp get thought-inbox` shows the registered command. The server defaults to `~/notes/thoughts` if `THOUGHT_INBOX_ROOT` is unset.

Open a new chat with `codex -C "$notebook_dir"`. In Codex Remote, select that same host workspace. The skill picker should list `thought-inbox`, and `/mcp` should show the server and its tools. You can also call the skill explicitly with `$thought-inbox`.

## Use the notebook

In the thoughts workspace, type or dictate a thought. “The ferry scene needs a broken clock. Separately, check the tide table for chapter three.” can become two tickets under writing. In another workspace, “Park this in my thoughts” supplies the capture intent.

Ask “Where was I with the ferry scene?” in a later chat to pick up the thread. “I meant the station scene, not the ferry scene” can correct a filing. The source stays in `raw/<id>.md`. Entries live in `threads/<topic>/YYYY-MM.md`. Stable ticket IDs such as `T-042` connect entries across months. SQLite holds the references, labels and filing state. Use the filing tools for corrections so later lookups can follow the history.

For local development use `nix develop -c cargo build --locked`. `nix run` launches the stdio MCP server.

## Try a private reminder

An explicit timed request uses `schedule_reminder`. The MCP sends the request to a separate scheduler and returns its committed receipt. The scheduler keeps reminders in its own SQLite database. It runs independently of Codex and the notebook. The example receiver records synthetic notifications locally.

From this checkout, start the receiver in one terminal. Keep the printed directory path for the remaining commands.

```sh
trial=$(mktemp -d)
printf '%s\n' "$trial"
python3 examples/reminder_receiver.py listen "$trial/receiver"
```

In a second terminal, set `trial` to that path and start the scheduler.

```sh
nix run . -- scheduler "$trial/scheduler" "$trial/receiver/receiver.sock"
```

When registering the MCP in a test Codex home, include the scheduler socket along with the notebook directory. Start a fresh chat after registration.

```sh
codex mcp add thought-inbox \
  --env "THOUGHT_INBOX_ROOT=$notebook_dir" \
  --env "THOUGHT_INBOX_SCHEDULER_SOCKET=$trial/scheduler/scheduler.sock" \
  -- nix run "$source_dir"
```

Ask for a reminder a few minutes in the future and include your timezone and one first action. The MCP accepts `due_at` such as `2027-01-12T09:00:00+00:00[Europe/London]`, a request key, text, and optional `first_action` and `ticket_id`. If the connection fails before confirmation, retry the original request with the same key. A replay returns the current status and time. A missing scheduler leaves scheduling unconfirmed.

After the scheduled time, the receiver prints the notice. Supply its reminder ID and delivery generation to snooze or complete it. For example, if the first notice has ID 1 and generation 1, substitute a future time below. A successful snooze advances the generation. Use that generation for Done.

```sh
python3 examples/reminder_receiver.py snooze "$trial/scheduler/scheduler.sock" 1 1 '2027-01-12T09:10:00+00:00[Europe/London]'
python3 examples/reminder_receiver.py done "$trial/scheduler/scheduler.sock" 1 2
```

Restart the scheduler or receiver with the same directories to retain its state. The scheduler retries an unacknowledged delivery with the same ID and generation. The receiver records each pair once. Done suppresses further delivery.

For operation during desktop sleep, the scheduler and receiver must both run on the always-on host. The desktop needs the scheduler socket only to submit requests, for example through an authenticated SSH Unix-socket forward. A private Android destination, the authentication and transport, notification contents, and how the phone returns actions still need to be selected and tested on the device.
