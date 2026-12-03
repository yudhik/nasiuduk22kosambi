PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS email_report_settings (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    enabled INTEGER NOT NULL DEFAULT 0 CHECK (enabled IN (0, 1)),
    send_time_wib TEXT NOT NULL DEFAULT '23:30'
        CHECK (length(send_time_wib) = 5 AND substr(send_time_wib, 3, 1) = ':'),
    recipients_json TEXT NOT NULL DEFAULT '[]',
    min_schedule_date TEXT,
    updated_at TEXT NOT NULL,
    updated_by_username TEXT NOT NULL DEFAULT ''
);

INSERT OR IGNORE INTO email_report_settings (
    id, enabled, send_time_wib, recipients_json, min_schedule_date, updated_at, updated_by_username
)
VALUES (
    1, 0, '23:30', '[]', NULL, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'), 'system'
);

CREATE TABLE IF NOT EXISTS email_report_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    business_date TEXT NOT NULL,
    trigger_type TEXT NOT NULL CHECK (trigger_type IN ('SCHEDULED', 'MANUAL', 'TEST')),
    status TEXT NOT NULL CHECK (status IN ('PENDING', 'SENT', 'FAILED')),
    is_zero_activity INTEGER NOT NULL DEFAULT 0 CHECK (is_zero_activity IN (0, 1)),
    recipients_json TEXT NOT NULL DEFAULT '[]',
    recipient_count INTEGER NOT NULL DEFAULT 0 CHECK (recipient_count >= 0),
    subject TEXT NOT NULL DEFAULT '',
    pdf_bytes INTEGER NOT NULL DEFAULT 0 CHECK (pdf_bytes >= 0),
    attempt_count INTEGER NOT NULL DEFAULT 1 CHECK (attempt_count >= 1),
    next_retry_at TEXT,
    error_message TEXT NOT NULL DEFAULT '',
    triggered_by_user_id INTEGER REFERENCES users(id) ON DELETE SET NULL,
    triggered_by_username TEXT NOT NULL DEFAULT '',
    started_at TEXT NOT NULL,
    completed_at TEXT
);

CREATE UNIQUE INDEX IF NOT EXISTS uq_email_report_logs_scheduled_day
    ON email_report_logs (business_date)
    WHERE trigger_type = 'SCHEDULED';

CREATE INDEX IF NOT EXISTS idx_email_report_logs_recent
    ON email_report_logs (started_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS idx_email_report_logs_date_trigger
    ON email_report_logs (business_date, trigger_type, id DESC);
