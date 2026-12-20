# Synthetic benchmark schema
CREATE TABLE `Item` (
  `id` VARCHAR(20) NOT NULL,
  `status` ENUM('new', 'paid', 'void') NOT NULL,
  `memo` VARCHAR(30) NOT NULL,
  `amount` DECIMAL(8,2) NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB;
