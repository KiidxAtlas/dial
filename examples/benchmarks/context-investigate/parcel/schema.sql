PRAGMA foreign_keys = ON;
CREATE TABLE receipts (box TEXT NOT NULL);
CREATE TABLE boxes (
    id TEXT PRIMARY KEY,
    depot TEXT NOT NULL,
    ref TEXT NOT NULL COLLATE NOCASE,
    recipient TEXT NOT NULL,
    UNIQUE (depot, ref)
);
CREATE TABLE events (
    box TEXT NOT NULL REFERENCES boxes(id) ON DELETE CASCADE,
    kind TEXT NOT NULL
);
CREATE TRIGGER check_event BEFORE INSERT ON events
WHEN NEW.box LIKE 'demo%'
BEGIN
    SELECT RAISE(ABORT, 'demo event');
END;
