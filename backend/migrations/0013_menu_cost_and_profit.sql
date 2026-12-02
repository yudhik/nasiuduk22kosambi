PRAGMA foreign_keys = ON;

ALTER TABLE menu_items
    ADD COLUMN cost_price INTEGER CHECK (cost_price IS NULL OR cost_price >= 0);

ALTER TABLE order_items
    ADD COLUMN unit_cost_snapshot INTEGER CHECK (unit_cost_snapshot IS NULL OR unit_cost_snapshot >= 0);
