PRAGMA foreign_keys = ON;

ALTER TABLE orders ADD COLUMN payment_method TEXT
    CHECK (payment_method IS NULL OR payment_method IN ('CASH', 'QRIS'));
ALTER TABLE orders ADD COLUMN cash_received INTEGER
    CHECK (cash_received IS NULL OR cash_received >= 0);
ALTER TABLE orders ADD COLUMN change_amount INTEGER
    CHECK (change_amount IS NULL OR change_amount >= 0);
