-- Synthetic benchmark schema
CREATE TYPE status_kind AS ENUM ('closed', 'open');
CREATE TABLE "Item" (
  id varchar(20) PRIMARY KEY,
  status status_kind NOT NULL
);
