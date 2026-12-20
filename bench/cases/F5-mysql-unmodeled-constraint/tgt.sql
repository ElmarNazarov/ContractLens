# Synthetic benchmark schema
CREATE TABLE `Item` (
  `code` VARCHAR(6) CHECK (CHAR_LENGTH(code) >= 1) NOT NULL
) ENGINE=InnoDB;
