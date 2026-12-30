#!/bin/sh
# The database the recording was made against: `replay_pg` in the shared fixture cluster
# (bindings/ports/manifest/tools/pg_fixture.sh start; port 8301). Safe to run again: it rebuilds the database.
set -eu
PSQL="psql -q -v ON_ERROR_STOP=1 -h 127.0.0.1 -p ${1:-8301} -U postgres"
$PSQL -d postgres -c "drop database if exists replay_pg" -c "create database replay_pg"
$PSQL -d replay_pg <<'SQL'
create schema shop;
create type shop.order_status as enum ('new', 'paid', 'shipped');
create table shop.customers (id int primary key, name text not null, email text unique, created date not null default '2024-01-01');
create table shop.orders (id int primary key, customer_id int not null references shop.customers(id), status shop.order_status not null default 'new', total numeric(10,2) not null check (total >= 0), note text);
create index orders_customer_idx on shop.orders (customer_id);
create sequence shop.invoice_no start 1000;
create view shop.paid_orders as select o.id, c.name, o.total from shop.orders o join shop.customers c on c.id = o.customer_id where o.status = 'paid';
insert into shop.customers (id, name, email) select g, 'customer ' || g, 'c' || g || '@example.com' from generate_series(1, 200) g;
insert into shop.orders (id, customer_id, status, total, note) select g, 1 + g % 200, (array['new','paid','shipped'])[1 + g % 3]::shop.order_status, (g % 97) * 1.5, case when g % 10 = 0 then 'gift' end from generate_series(1, 2000) g;
create table public.t (id int primary key, name text);
insert into public.t values (1, 'a');
analyze;
SQL
