--
-- PostgreSQL database dump
--

\restrict rm1aneLym8Uum9Y0S9dSyECWPkBP7VkYWnaITbecGdaPf50zqJLlWmy1G2t408e

-- Dumped from database version 17.12
-- Dumped by pg_dump version 19.0

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

SET default_tablespace = '';

SET default_table_access_method = heap;

--
-- Name: migration_kinds; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.migration_kinds (
    id bigint NOT NULL,
    "integer" integer NOT NULL,
    tiny_integer smallint NOT NULL,
    small_integer smallint NOT NULL,
    medium_integer integer NOT NULL,
    big_integer bigint NOT NULL,
    unsigned_integer integer NOT NULL,
    unsigned_big_integer bigint NOT NULL,
    foreign_id bigint NOT NULL,
    "boolean" boolean NOT NULL,
    "char" character(4) NOT NULL,
    string character varying(255) DEFAULT 'it''s; (a) "b", `c`'::character varying NOT NULL,
    tiny_text character varying(255) NOT NULL,
    text text NOT NULL,
    medium_text text NOT NULL,
    long_text text NOT NULL,
    enum character varying(255) NOT NULL,
    "json" json NOT NULL,
    jsonb jsonb NOT NULL,
    date date NOT NULL,
    date_time timestamp(0) without time zone NOT NULL,
    date_time_tz timestamp(0) with time zone NOT NULL,
    "time" time(0) without time zone NOT NULL,
    time_tz time(0) with time zone NOT NULL,
    "timestamp" timestamp(0) without time zone,
    timestamp_tz timestamp(0) with time zone,
    uuid uuid NOT NULL,
    ulid character(26) NOT NULL,
    foreign_uuid uuid NOT NULL,
    ip_address inet NOT NULL,
    mac_address macaddr NOT NULL,
    remember_token character varying(100),
    deleted_at timestamp(0) without time zone,
    created_at timestamp(0) without time zone,
    updated_at timestamp(0) without time zone,
    owner_type character varying(255) NOT NULL,
    owner_id uuid NOT NULL,
    target_type character varying(255) NOT NULL,
    target_id bigint NOT NULL,
    "decimal" numeric(8,2) NOT NULL,
    "float" double precision NOT NULL,
    double double precision NOT NULL,
    year integer NOT NULL,
    "binary" bytea NOT NULL,
    key character varying(255) NOT NULL,
    index character varying(255) NOT NULL,
    "order" character varying(255) NOT NULL,
    "primary" character varying(255) NOT NULL,
    "check" character varying(255) NOT NULL,
    "userName" character varying(255) NOT NULL,
    CONSTRAINT migration_kinds_enum_check CHECK (((enum)::text = ANY ((ARRAY['a'::character varying, 'b,c'::character varying, 'd)'::character varying])::text[])))
);


--
-- Name: COLUMN migration_kinds.string; Type: COMMENT; Schema: public; Owner: -
--

COMMENT ON COLUMN public.migration_kinds.string IS 'a; b, (c) it''s';


--
-- Name: migration_kinds_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.migration_kinds_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: migration_kinds_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.migration_kinds_id_seq OWNED BY public.migration_kinds.id;


--
-- Name: migrations; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.migrations (
    id integer NOT NULL,
    migration character varying(255) NOT NULL,
    batch integer NOT NULL
);


--
-- Name: migrations_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.migrations_id_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: migrations_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.migrations_id_seq OWNED BY public.migrations.id;


--
-- Name: products; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.products (
    id bigint NOT NULL,
    shop_id bigint NOT NULL,
    count integer DEFAULT 0 NOT NULL,
    price bigint DEFAULT '0'::bigint NOT NULL
);


--
-- Name: shop_items_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.shop_items_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: shop_items_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.shop_items_id_seq OWNED BY public.products.id;


--
-- Name: shops; Type: TABLE; Schema: public; Owner: -
--

CREATE TABLE public.shops (
    id bigint NOT NULL,
    name text NOT NULL,
    nickname character varying(255) NOT NULL,
    open boolean DEFAULT true NOT NULL,
    owner_id bigint,
    created_at timestamp(0) without time zone,
    updated_at timestamp(0) without time zone,
    title_en character varying(255),
    title_ja character varying(255),
    body_en text,
    body_ja text,
    rank integer DEFAULT 1 NOT NULL
);


--
-- Name: COLUMN shops.title_en; Type: COMMENT; Schema: public; Owner: -
--

COMMENT ON COLUMN public.shops.title_en IS 'x';


--
-- Name: COLUMN shops.title_ja; Type: COMMENT; Schema: public; Owner: -
--

COMMENT ON COLUMN public.shops.title_ja IS 'x';


--
-- Name: COLUMN shops.body_en; Type: COMMENT; Schema: public; Owner: -
--

COMMENT ON COLUMN public.shops.body_en IS 'y';


--
-- Name: COLUMN shops.body_ja; Type: COMMENT; Schema: public; Owner: -
--

COMMENT ON COLUMN public.shops.body_ja IS 'y';


--
-- Name: shops_id_seq; Type: SEQUENCE; Schema: public; Owner: -
--

CREATE SEQUENCE public.shops_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: shops_id_seq; Type: SEQUENCE OWNED BY; Schema: public; Owner: -
--

ALTER SEQUENCE public.shops_id_seq OWNED BY public.shops.id;


--
-- Name: migration_kinds id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.migration_kinds ALTER COLUMN id SET DEFAULT nextval('public.migration_kinds_id_seq'::regclass);


--
-- Name: migrations id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.migrations ALTER COLUMN id SET DEFAULT nextval('public.migrations_id_seq'::regclass);


--
-- Name: products id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.products ALTER COLUMN id SET DEFAULT nextval('public.shop_items_id_seq'::regclass);


--
-- Name: shops id; Type: DEFAULT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.shops ALTER COLUMN id SET DEFAULT nextval('public.shops_id_seq'::regclass);


--
-- Name: migration_kinds migration_kinds_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.migration_kinds
    ADD CONSTRAINT migration_kinds_pkey PRIMARY KEY (id);


--
-- Name: migration_kinds migration_kinds_uuid_unique; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.migration_kinds
    ADD CONSTRAINT migration_kinds_uuid_unique UNIQUE (uuid);


--
-- Name: migrations migrations_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.migrations
    ADD CONSTRAINT migrations_pkey PRIMARY KEY (id);


--
-- Name: products shop_items_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.products
    ADD CONSTRAINT shop_items_pkey PRIMARY KEY (id);


--
-- Name: shops shops_pkey; Type: CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.shops
    ADD CONSTRAINT shops_pkey PRIMARY KEY (id);


--
-- Name: migration_kinds_owner_type_owner_id_index; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX migration_kinds_owner_type_owner_id_index ON public.migration_kinds USING btree (owner_type, owner_id);


--
-- Name: migration_kinds_string_integer_index; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX migration_kinds_string_integer_index ON public.migration_kinds USING btree (string, "integer");


--
-- Name: migration_kinds_target_type_target_id_index; Type: INDEX; Schema: public; Owner: -
--

CREATE INDEX migration_kinds_target_type_target_id_index ON public.migration_kinds USING btree (target_type, target_id);


--
-- Name: products shop_items_shop_id_foreign; Type: FK CONSTRAINT; Schema: public; Owner: -
--

ALTER TABLE ONLY public.products
    ADD CONSTRAINT shop_items_shop_id_foreign FOREIGN KEY (shop_id) REFERENCES public.shops(id) ON DELETE CASCADE;


--
-- PostgreSQL database dump complete
--

\unrestrict rm1aneLym8Uum9Y0S9dSyECWPkBP7VkYWnaITbecGdaPf50zqJLlWmy1G2t408e

--
-- PostgreSQL database dump
--

\restrict fSqIVTnWLSu8Ld3hHMJiFhNmDC3qfkuIuxQlzYIaGiV5kZs1FifU7Z1EGorbWOl

-- Dumped from database version 17.12
-- Dumped by pg_dump version 19.0

SET statement_timeout = 0;
SET lock_timeout = 0;
SET idle_in_transaction_session_timeout = 0;
SET transaction_timeout = 0;
SET client_encoding = 'UTF8';
SET standard_conforming_strings = on;
SELECT pg_catalog.set_config('search_path', '', false);
SET check_function_bodies = false;
SET xmloption = content;
SET client_min_messages = warning;
SET row_security = off;

--
-- Data for Name: migrations; Type: TABLE DATA; Schema: public; Owner: -
--

COPY public.migrations (id, migration, batch) FROM stdin;
1	2026_01_01_000000_create_samples	1
2	2026_01_02_000000_create_shops	1
3	2026_01_03_000000_change_shops	1
\.


--
-- Name: migrations_id_seq; Type: SEQUENCE SET; Schema: public; Owner: -
--

SELECT pg_catalog.setval('public.migrations_id_seq', 3, true);


--
-- PostgreSQL database dump complete
--

\unrestrict fSqIVTnWLSu8Ld3hHMJiFhNmDC3qfkuIuxQlzYIaGiV5kZs1FifU7Z1EGorbWOl

