CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY,
    segment INTEGER REFERENCES segments(id),
    frame INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS midi (
    id INTEGER PRIMARY KEY,
    segment INTEGER NOT NULL REFERENCES segments(id),
    frame INTEGER NOT NULL,
    port TEXT NOT NULL,
    message BLOB NOT NULL
);
