-- Synthetic benchmark database for Stunt: 16 million rows, no real data.
-- Every value is a function of the row number, so two runs give the
-- same database. Takes a few minutes and about 1.7 GB.
--
--   createdb bench && psql -d bench -f bench/generate.sql

\set ON_ERROR_STOP on

CREATE TABLE country (
    code text PRIMARY KEY,
    name text NOT NULL
);
CREATE TABLE customer (
    id          bigint PRIMARY KEY,
    email       text NOT NULL UNIQUE,
    full_name   text NOT NULL,
    phone       text,
    country     text NOT NULL REFERENCES country,
    referred_by bigint REFERENCES customer,
    created     date NOT NULL
);
CREATE TABLE product (
    id    integer PRIMARY KEY,
    name  text NOT NULL,
    price numeric(10, 2) NOT NULL
);
CREATE TABLE orders (
    id          bigint PRIMARY KEY,
    customer_id bigint NOT NULL REFERENCES customer,
    placed      timestamptz NOT NULL,
    status      text NOT NULL
);
CREATE TABLE order_item (
    order_id   bigint NOT NULL REFERENCES orders,
    product_id integer NOT NULL REFERENCES product,
    qty        integer NOT NULL,
    PRIMARY KEY (order_id, product_id)
);

INSERT INTO country
SELECT 'C' || i, 'Country ' || i FROM generate_series(1, 50) i;

-- 1M customers; every hundredth was referred by the customer at half its id.
-- Phone numbers are in the unused +90 000 range.
INSERT INTO customer
SELECT i,
       'user' || i || '@example.test',
       'Synthetic Person ' || i,
       '+90 000 ' || lpad(i::text, 7, '0'),
       'C' || (i % 50 + 1),
       CASE WHEN i % 100 = 0 THEN i / 2 END,
       date '2020-01-01' + (i % 2000)::int
FROM generate_series(1::bigint, 1000000) i;

INSERT INTO product
SELECT i, 'Product ' || i, (i % 500) + 0.99
FROM generate_series(1, 10000) i;

-- 5M orders spread over customers by a stride coprime to their count.
INSERT INTO orders
SELECT j,
       (j * 7919) % 1000000 + 1,
       timestamptz '2024-01-01 00:00:00+00' + make_interval(days => (j % 600)::int),
       (ARRAY['new', 'paid', 'shipped', 'returned'])[j % 4 + 1]
FROM generate_series(1::bigint, 5000000) j;

-- 10M order items: two consecutive products per order.
INSERT INTO order_item
SELECT o, ((o * 31 + k - 1) % 10000)::int + 1, k
FROM generate_series(1::bigint, 5000000) o, generate_series(1, 2) k;

-- The foreign keys a slice follows; Stunt reads children through them.
CREATE INDEX customer_country_idx ON customer (country);
CREATE INDEX customer_referred_by_idx ON customer (referred_by);
CREATE INDEX orders_customer_id_idx ON orders (customer_id);

ANALYZE;
