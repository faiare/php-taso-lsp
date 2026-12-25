CREATE TABLE "migrations"(
  "id" integer primary key autoincrement not null,
  "migration" varchar not null,
  "batch" integer not null
);
CREATE TABLE "migration_kinds"(
  "id" integer primary key autoincrement not null,
  "integer" integer not null,
  "tiny_integer" integer not null,
  "small_integer" integer not null,
  "medium_integer" integer not null,
  "big_integer" integer not null,
  "unsigned_integer" integer not null,
  "unsigned_big_integer" integer not null,
  "foreign_id" integer not null,
  "boolean" tinyint(1) not null,
  "char" varchar not null,
  "string" varchar not null default 'it''s;(a) "b", `c`',
  "tiny_text" text not null,
  "text" text not null,
  "medium_text" text not null,
  "long_text" text not null,
  "enum" varchar check("enum" in('a', 'b,c', 'd)')) not null,
  "json" text not null,
  "jsonb" text not null,
  "date" date not null,
  "date_time" datetime not null,
  "date_time_tz" datetime not null,
  "time" time not null,
  "time_tz" time not null,
  "timestamp" datetime,
  "timestamp_tz" datetime,
  "uuid" varchar not null,
  "ulid" varchar not null,
  "foreign_uuid" varchar not null,
  "ip_address" varchar not null,
  "mac_address" varchar not null,
  "remember_token" varchar,
  "deleted_at" datetime,
  "created_at" datetime,
  "updated_at" datetime,
  "owner_type" varchar not null,
  "owner_id" varchar not null,
  "target_type" varchar not null,
  "target_id" integer not null,
  "decimal" numeric not null,
  "float" float not null,
  "double" double not null,
  "year" integer not null,
  "binary" blob not null,
  "key" varchar not null,
  "index" varchar not null,
  "order" varchar not null,
  "primary" varchar not null,
  "check" varchar not null,
  "userName" varchar not null
);
CREATE INDEX "migration_kinds_owner_type_owner_id_index" on "migration_kinds"(
  "owner_type",
  "owner_id"
);
CREATE INDEX "migration_kinds_target_type_target_id_index" on "migration_kinds"(
  "target_type",
  "target_id"
);
CREATE INDEX "migration_kinds_string_integer_index" on "migration_kinds"(
  "string",
  "integer"
);
CREATE UNIQUE INDEX "migration_kinds_uuid_unique" on "migration_kinds"("uuid");
CREATE TABLE "products"(
  "id" integer primary key autoincrement not null,
  "shop_id" integer not null,
  "count" integer not null default '0',
  "price" integer not null default '0',
  foreign key("shop_id") references "shops"("id") on delete cascade
);
CREATE TABLE "shops"(
  "id" integer primary key autoincrement not null,
  "name" text not null,
  "nickname" varchar not null,
  "open" tinyint(1) not null default('1'),
  "owner_id" integer,
  "created_at" datetime,
  "updated_at" datetime,
  "title_en" varchar,
  "title_ja" varchar,
  "body_en" text,
  "body_ja" text,
  "rank" integer not null default '1'
);

INSERT INTO migrations VALUES(1,'2026_01_01_000000_create_samples',1);
INSERT INTO migrations VALUES(2,'2026_01_02_000000_create_shops',1);
INSERT INTO migrations VALUES(3,'2026_01_03_000000_change_shops',1);
