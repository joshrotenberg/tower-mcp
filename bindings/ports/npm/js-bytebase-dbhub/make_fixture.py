"""Writes fixture/shop.db, the SQLite database both servers are started with. Run once; the file is committed."""
import os
import sqlite3
import sys

path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "fixture", "shop.db")
if os.path.exists(path):
    os.remove(path)
db = sqlite3.connect(path)
db.executescript("""
create table customers (id integer primary key, name text not null, email text unique, joined text);
create table orders (id integer primary key, customer_id integer not null references customers(id), total real not null, status text default 'new');
create index orders_by_customer on orders(customer_id);
create view big_orders as select * from orders where total > 100;
insert into customers values (1, 'Ada', 'ada@example.com', '2024-01-05'), (2, 'Bob', 'bob@example.com', '2024-02-11'), (3, 'Cy', null, '2024-03-20');
insert into orders values (1, 1, 19.5, 'paid'), (2, 1, 250.0, 'paid'), (3, 2, 99.99, 'new'), (4, 3, 1200.0, 'shipped');
""")
db.commit()
db.close()
sys.stdout.write(path + "\n")
