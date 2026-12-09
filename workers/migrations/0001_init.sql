-- What the relay paid for, to hold each account to its limit. No market
-- data is stored here: notes live in KV for 24 hours.
CREATE TABLE relays (
  privy_user TEXT NOT NULL,
  creator    TEXT NOT NULL,
  spec       TEXT NOT NULL,
  signature  TEXT NOT NULL PRIMARY KEY,
  created_at INTEGER NOT NULL
);
CREATE INDEX relays_by_user ON relays (privy_user);
