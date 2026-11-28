PRAGMA foreign_keys = ON;

ALTER TABLE orders ADD COLUMN edit_version INTEGER NOT NULL DEFAULT 0;
ALTER TABLE orders ADD COLUMN updated_at TEXT;

CREATE TABLE IF NOT EXISTS order_edit_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    order_id INTEGER NOT NULL REFERENCES orders(id) ON DELETE CASCADE,
    edit_version INTEGER NOT NULL,
    edited_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    edited_by_username TEXT NOT NULL,
    reason TEXT NOT NULL DEFAULT '',
    before_subtotal INTEGER NOT NULL,
    after_subtotal INTEGER NOT NULL,
    before_total INTEGER NOT NULL,
    after_total INTEGER NOT NULL,
    diff_summary TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL,
    UNIQUE (order_id, edit_version)
);

CREATE INDEX IF NOT EXISTS idx_order_edit_logs_order_id
    ON order_edit_logs (order_id, id DESC);
