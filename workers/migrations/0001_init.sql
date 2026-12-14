-- What the Worker rations. No market data is stored here.

-- One row for each IndexSpec the relayer pays for. A row in state
-- `inflight` reserves its spec while the transaction is being sent; it
-- becomes `sent` once the transaction is accepted and is deleted if it is
-- refused. `identity` is `wallet:<creator>`.
CREATE TABLE relays (
  spec       TEXT PRIMARY KEY,
  identity   TEXT NOT NULL,
  signature  TEXT,
  created_at INTEGER NOT NULL,
  state      TEXT NOT NULL
);
CREATE INDEX relays_by_identity ON relays (identity);
CREATE INDEX relays_by_day ON relays (created_at);

-- Previews one client made in one UTC hour. `key` is a hash of the
-- client's network and the hour; rows of past hours are deleted.
CREATE TABLE preview_hits (
  key  TEXT PRIMARY KEY,
  n    INTEGER NOT NULL,
  hour INTEGER NOT NULL
);
