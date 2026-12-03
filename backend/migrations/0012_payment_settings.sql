PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS payment_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    min_cash_payment INTEGER NOT NULL DEFAULT 1 CHECK (min_cash_payment >= 1),
    min_qris_payment INTEGER NOT NULL DEFAULT 1 CHECK (min_qris_payment >= 1),
    updated_at TEXT NOT NULL,
    updated_by_username TEXT NOT NULL DEFAULT ''
);

INSERT OR IGNORE INTO payment_settings (id, min_cash_payment, min_qris_payment, updated_at, updated_by_username)
VALUES (1, 1, 1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'system');
