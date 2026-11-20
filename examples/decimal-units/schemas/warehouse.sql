-- Parsed only; never executed.
CREATE TABLE shipments (
  shipment_id varchar(16) PRIMARY KEY,
  price numeric(15,3) NOT NULL CHECK (price >= 0),
  weight_kg numeric(10,3) NOT NULL CHECK (weight_kg BETWEEN 0 AND 1000)
);
