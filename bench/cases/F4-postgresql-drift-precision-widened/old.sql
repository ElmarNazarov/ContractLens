-- Synthetic benchmark schema
CREATE TYPE status_kind AS ENUM ('new', 'paid', 'void');
CREATE TABLE "Item" (
  id varchar(20) PRIMARY KEY,
  status status_kind NOT NULL,
  memo varchar(30) NOT NULL,
  amount numeric(8,2) NOT NULL
);
