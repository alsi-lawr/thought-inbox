PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS raw_captures (
    id INTEGER PRIMARY KEY,
    operation_id TEXT NOT NULL UNIQUE,
    captured_at TEXT NOT NULL,
    path TEXT GENERATED ALWAYS AS ('raw/' || id || '.md') VIRTUAL,
    ready INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS tickets (
    id INTEGER PRIMARY KEY,
    code TEXT GENERATED ALWAYS AS (printf('T-%03d', id)) VIRTUAL UNIQUE,
    title TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS entries (
    id INTEGER PRIMARY KEY,
    operation_id TEXT NOT NULL UNIQUE,
    raw_id INTEGER NOT NULL REFERENCES raw_captures(id),
    stamp TEXT NOT NULL,
    topic TEXT NOT NULL,
    path TEXT GENERATED ALWAYS AS ('threads/' || topic || '/' || substr(stamp, 1, 7) || '.md') VIRTUAL,
    ticket_id TEXT NOT NULL REFERENCES tickets(code),
    opens_ticket INTEGER NOT NULL,
    supersedes INTEGER REFERENCES entries(id) UNIQUE,
    completes INTEGER NOT NULL,
    start INTEGER NOT NULL,
    block_size INTEGER NOT NULL,
    text_offset INTEGER NOT NULL,
    text_size INTEGER NOT NULL,
    ready INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS pending_month ON entries(path) WHERE ready = 0;
CREATE INDEX IF NOT EXISTS entry_timeline ON entries(unixepoch(stamp), id) WHERE ready = 1;
CREATE INDEX IF NOT EXISTS entry_dates ON entries(substr(stamp,1,10));
CREATE INDEX IF NOT EXISTS entry_ticket ON entries(ticket_id);
CREATE INDEX IF NOT EXISTS entry_topic ON entries(topic);
CREATE INDEX IF NOT EXISTS entry_raw ON entries(raw_id, ready, completes);
CREATE INDEX IF NOT EXISTS raw_dates ON raw_captures(substr(captured_at,1,10));
CREATE TABLE IF NOT EXISTS entry_tags (
    entry_id INTEGER NOT NULL REFERENCES entries(id),
    tag TEXT NOT NULL,
    PRIMARY KEY (entry_id, tag)
);
CREATE INDEX IF NOT EXISTS tag_entries ON entry_tags(tag, entry_id);
CREATE TABLE IF NOT EXISTS entry_links (
    entry_id INTEGER NOT NULL REFERENCES entries(id),
    ticket_id TEXT NOT NULL REFERENCES tickets(code),
    PRIMARY KEY (entry_id, ticket_id)
);
CREATE INDEX IF NOT EXISTS linked_entries ON entry_links(ticket_id, entry_id);
