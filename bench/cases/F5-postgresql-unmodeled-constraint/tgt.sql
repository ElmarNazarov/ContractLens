-- Synthetic benchmark schema
CREATE TABLE "Item" (
  code varchar(6) CHECK (code ~ '^[A-Z]+$') NOT NULL
);
