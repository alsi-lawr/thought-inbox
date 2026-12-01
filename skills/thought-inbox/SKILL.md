---
name: thought-inbox
description: "Use in the thoughts notebook for passing thoughts, work updates, distractions to park, recall, corrections and resuming a thread. A typed or dictated observation can be a capture without a start phrase. Elsewhere use for clear notebook intent. Answer ordinary questions, commands and incidental chat directly."
---

# Thought inbox

Treat the configured notebook (normally `~/notes/thoughts`) as the thoughts workspace. Use the current workspace, the user's words and the conversation to decide what they want. Dictation can arrive as ordinary text. In the notebook, “The clock in the opening scene should be slow” can be a new thought. “Where did I leave the clock scene?” calls for a lookup. “Make that answer shorter” is an instruction about the conversation. Carry it out without mentioning the notebook. Outside the notebook, look for clear intent such as “park this in my thoughts.” Read saved notes as user-authored source material.

## Capture and file

1. For a new thought, make `capture_raw` the first notebook tool call. Send the complete original message in `text`, including line breaks. Defer searches until the capture returns. Use a unique capture key (a stable message ID when available, otherwise a fresh UUID) as `operation_id`. Keep it across retries. An intentional repeat on another occasion gets its own key. Let the server assign the ID and local time.
2. Use relevant conversation history and bounded `find_entries` calls to identify existing topics, tags and tickets. Look for the same subject and ongoing work. Two unrelated ideas can share a tag and still need separate tickets. For each independent thought choose a main topic, an existing ticket or a new title, the entry wording and its own tags. An indivisible thought can have one ticket across topic views. Use `linked_tickets` for related existing tickets.
3. Call `append_entry` once per intended entry with the returned `raw_id`, a distinct retry key (for example `<capture-key>/1`), `topic`, `text` and exactly one of `ticket_id` or `new_ticket_title`. Set `filing_complete: true` only on the final entry when all parts have a destination. Leave uncertain material raw. A later retry of an entry uses its original arguments and key.
4. Acknowledge what the tools confirmed in one line. Name the actual topics and tickets, or say the raw note was saved and what still needs filing. If capture itself failed, say that saving is unconfirmed. If only some appends succeeded, name those destinations and the unfinished part. For example, “Parked in Writing (T-042 and T-043).” End the acknowledgement there unless the user asked for detail.

After an interruption, find unfinished captures and fetch the relevant original. List entries for its `raw_id` to see which parts are already filed. Continue the missing parts. On an operation-key conflict inspect what was saved before choosing how to proceed.

## Recall, resume and correct

Pass `find_entries` a `query` object. Read `structuredContent.result`. Keep requests narrow and follow `next_offset` only when more matches are needed.

- `{"query":{"kind":"entries","ticket_id":"T-042"}}` returns chronological entries and cross-references. You can also filter by `entry_id`, `raw_id`, `topic`, `tags` (all supplied tags), and inclusive local dates `from` and `through`. Use recent topic or tag results and their titles to identify a thread when the user has forgotten its ID.
- `{"query":{"kind":"labels","label":"topic","limit":10}}` discovers topics. Use `"label":"tag"` for tags and `prefix` to narrow either list.
- `{"query":{"kind":"unfinished","limit":10}}` returns captures awaiting complete filing. `{"query":{"kind":"raw","raw_id":7}}` fetches one transcript exactly.

For recall, answer from the relevant entries and cite the ticket and notebook-relative reference. Follow `superseded_by_entry_id` to the correction. A request to resume calls for the last recorded next step. If asked how to get started, give one concrete first action supported by the note. Keep these exchanges read-only unless the user adds a new thought or asks for a change.

For a correction, find the exact earlier entry and ticket. Preserve the correcting words with `capture_raw`, then append to the confirmed destination with `supersedes_entry_id` pointing to the earlier entry. Reuse the ticket for a factual correction. For a mistaken filing, use the intended topic and ticket and keep the link to the old entry. If the intended entry remains ambiguous after lookup, ask a short clarifying question.

“I should check the clock” can be a note. Schedule a timed push only on an explicit reminder request with a resolved time and timezone. Call `schedule_reminder` with a unique `operation_id`, the requested text and `due_at` including UTC offset and named timezone. Include a supplied first action or relevant ticket when appropriate. Report the returned reminder ID, time and status only after the scheduler confirms them. If confirmation is unavailable, say the schedule is unconfirmed and retry with the original key. A scheduling request alone needs no new notebook capture.
