CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY,
    segment INTEGER REFERENCES segments(id),
    frame INTEGER NOT NULL,
    kind TEXT NOT NULL,
    data TEXT NOT NULL
);
