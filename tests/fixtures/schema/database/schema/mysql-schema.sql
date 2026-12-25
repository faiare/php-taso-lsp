/*!40103 SET @OLD_TIME_ZONE=@@TIME_ZONE */;
/*!40103 SET TIME_ZONE='+00:00' */;
/*!40014 SET @OLD_UNIQUE_CHECKS=@@UNIQUE_CHECKS, UNIQUE_CHECKS=0 */;
/*!40014 SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0 */;
/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */;
/*!40111 SET @OLD_SQL_NOTES=@@SQL_NOTES, SQL_NOTES=0 */;
DROP TABLE IF EXISTS `migration_kinds`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `migration_kinds` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `integer` int NOT NULL,
  `tiny_integer` tinyint NOT NULL,
  `small_integer` smallint NOT NULL,
  `medium_integer` mediumint NOT NULL,
  `big_integer` bigint NOT NULL,
  `unsigned_integer` int unsigned NOT NULL,
  `unsigned_big_integer` bigint unsigned NOT NULL,
  `foreign_id` bigint unsigned NOT NULL,
  `boolean` tinyint(1) NOT NULL,
  `char` char(4) NOT NULL,
  `string` varchar(255) NOT NULL DEFAULT 'it''s; (a) "b", `c`' COMMENT 'a; b, (c) it''s',
  `tiny_text` tinytext NOT NULL,
  `text` text NOT NULL,
  `medium_text` mediumtext NOT NULL,
  `long_text` longtext NOT NULL,
  `enum` enum('a','b,c','d)') NOT NULL,
  `json` json NOT NULL,
  `jsonb` json NOT NULL,
  `date` date NOT NULL,
  `date_time` datetime NOT NULL,
  `date_time_tz` datetime NOT NULL,
  `time` time NOT NULL,
  `time_tz` time NOT NULL,
  `timestamp` timestamp NULL DEFAULT NULL,
  `timestamp_tz` timestamp NULL DEFAULT NULL,
  `uuid` char(36) NOT NULL,
  `ulid` char(26) NOT NULL,
  `foreign_uuid` char(36) NOT NULL,
  `ip_address` varchar(45) NOT NULL,
  `mac_address` varchar(17) NOT NULL,
  `remember_token` varchar(100) DEFAULT NULL,
  `deleted_at` timestamp NULL DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT NULL,
  `updated_at` timestamp NULL DEFAULT NULL,
  `owner_type` varchar(255) NOT NULL,
  `owner_id` char(36) NOT NULL,
  `target_type` varchar(255) NOT NULL,
  `target_id` bigint unsigned NOT NULL,
  `decimal` decimal(8,2) NOT NULL,
  `float` double NOT NULL,
  `double` double NOT NULL,
  `year` year NOT NULL,
  `binary` blob NOT NULL,
  `key` varchar(255) NOT NULL,
  `index` varchar(255) NOT NULL,
  `order` varchar(255) NOT NULL,
  `primary` varchar(255) NOT NULL,
  `check` varchar(255) NOT NULL,
  `userName` varchar(255) NOT NULL,
  PRIMARY KEY (`id`),
  UNIQUE KEY `migration_kinds_uuid_unique` (`uuid`),
  KEY `migration_kinds_owner_type_owner_id_index` (`owner_type`,`owner_id`),
  KEY `migration_kinds_target_type_target_id_index` (`target_type`,`target_id`),
  KEY `migration_kinds_string_integer_index` (`string`,`integer`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
/*!40101 SET character_set_client = @saved_cs_client */;
DROP TABLE IF EXISTS `migrations`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `migrations` (
  `id` int unsigned NOT NULL AUTO_INCREMENT,
  `migration` varchar(255) NOT NULL,
  `batch` int NOT NULL,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
/*!40101 SET character_set_client = @saved_cs_client */;
DROP TABLE IF EXISTS `products`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `products` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `shop_id` bigint unsigned NOT NULL,
  `count` int unsigned NOT NULL DEFAULT '0',
  `price` bigint unsigned NOT NULL DEFAULT '0',
  PRIMARY KEY (`id`),
  KEY `shop_items_shop_id_foreign` (`shop_id`),
  CONSTRAINT `shop_items_shop_id_foreign` FOREIGN KEY (`shop_id`) REFERENCES `shops` (`id`) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
/*!40101 SET character_set_client = @saved_cs_client */;
DROP TABLE IF EXISTS `shops`;
/*!40101 SET @saved_cs_client     = @@character_set_client */;
/*!50503 SET character_set_client = utf8mb4 */;
CREATE TABLE `shops` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `name` text NOT NULL,
  `nickname` varchar(255) NOT NULL,
  `open` tinyint(1) NOT NULL DEFAULT '1',
  `owner_id` bigint unsigned DEFAULT NULL,
  `created_at` timestamp NULL DEFAULT NULL,
  `updated_at` timestamp NULL DEFAULT NULL,
  `title_en` varchar(255) DEFAULT NULL COMMENT 'x',
  `title_ja` varchar(255) DEFAULT NULL COMMENT 'x',
  `body_en` text COMMENT 'y',
  `body_ja` text COMMENT 'y',
  `rank` int NOT NULL DEFAULT '1',
  PRIMARY KEY (`id`)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci;
/*!40101 SET character_set_client = @saved_cs_client */;
--
-- WARNING: can't read the INFORMATION_SCHEMA.libraries table. It's most probably an old server 8.4.13.
--
/*!40103 SET TIME_ZONE=@OLD_TIME_ZONE */;

/*!40101 SET SQL_MODE=@OLD_SQL_MODE */;
/*!40014 SET FOREIGN_KEY_CHECKS=@OLD_FOREIGN_KEY_CHECKS */;
/*!40014 SET UNIQUE_CHECKS=@OLD_UNIQUE_CHECKS */;
/*!40111 SET SQL_NOTES=@OLD_SQL_NOTES */;

INSERT INTO `migrations` (`id`, `migration`, `batch`) VALUES (1,'2026_01_01_000000_create_samples',1);
INSERT INTO `migrations` (`id`, `migration`, `batch`) VALUES (2,'2026_01_02_000000_create_shops',1);
INSERT INTO `migrations` (`id`, `migration`, `batch`) VALUES (3,'2026_01_03_000000_change_shops',1);
