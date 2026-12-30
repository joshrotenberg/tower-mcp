#!/bin/sh
# The database the recording is made against: `replay_pg`, built in the run's own cluster by pg_run.py
# (usage: pg_setup.sh <port on 127.0.0.1>). It drops and rebuilds the database, and nothing the server
# prints depends on which rebuild it is (see shop.orders below).
set -eu
PSQL="psql -q -v ON_ERROR_STOP=1 -h 127.0.0.1 -p ${1:?usage: pg_setup.sh PORT} -U postgres"
$PSQL -d postgres -c "drop database if exists replay_pg" -c "create database replay_pg"
$PSQL -d replay_pg <<'SQL'
create schema shop;
create type shop.order_status as enum ('new', 'paid', 'shipped');
create table shop.customers (id int primary key, name text not null, email text unique, created date not null default '2024-01-01');
-- shop.orders, the table `get_object_details` describes, has no PRIMARY KEY and no NOT NULL column:
-- PostgreSQL 16's information_schema.table_constraints prints one row per such column under a generated
-- name made of the schema's and the table's OID (`16397_16415_1_not_null`), and those OIDs change every
-- time this script rebuilds the database. The same rules are stated as named constraints instead, so
-- every name in the answer is one written here.
create table shop.orders (
  id int, customer_id int, status shop.order_status default 'new', total numeric(10,2), note text,
  constraint orders_id_key unique (id),
  constraint orders_customer_fk foreign key (customer_id) references shop.customers(id),
  constraint orders_id_present check (id is not null),
  constraint orders_customer_present check (customer_id is not null),
  constraint orders_status_present check (status is not null),
  constraint orders_total_valid check (total is not null and total >= 0));
create index orders_customer_idx on shop.orders (customer_id);
create sequence shop.invoice_no start 1000;
create view shop.paid_orders as select o.id, c.name, o.total from shop.orders o join shop.customers c on c.id = o.customer_id where o.status = 'paid';
insert into shop.customers (id, name, email) select g, 'customer ' || g, 'c' || g || '@example.com' from generate_series(1, 200) g;
insert into shop.orders (id, customer_id, status, total, note) select g, 1 + g % 200, (array['new','paid','shipped'])[1 + g % 3]::shop.order_status, (g % 97) * 1.5, case when g % 10 = 0 then 'gift' end from generate_series(1, 2000) g;
create table public.t (id int primary key, name text);
insert into public.t values (1, 'a');
analyze;
SQL
