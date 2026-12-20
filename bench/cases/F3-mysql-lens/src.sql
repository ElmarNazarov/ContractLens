# Synthetic benchmark schema
CREATE TABLE `Item` (
  `id` VARCHAR(20) NOT NULL,
  `status` ENUM('new', 'paid', 'void') NOT NULL,
  `memo` VARCHAR(30),
  `n` SMALLINT UNSIGNED NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB;
