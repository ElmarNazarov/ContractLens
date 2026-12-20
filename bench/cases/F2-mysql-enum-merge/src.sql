# Synthetic benchmark schema
CREATE TABLE `Item` (
  `id` VARCHAR(20) NOT NULL,
  `status` ENUM('new', 'paid', 'void') NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB;
