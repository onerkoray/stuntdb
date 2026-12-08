"""Builds web/example.db: a small synthetic shop for the browser demo."""
import os
import sqlite3

path = os.path.join(os.path.dirname(__file__), "example.db")
if os.path.exists(path):
    os.remove(path)
db = sqlite3.connect(path)
db.executescript("""
CREATE TABLE country (code TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE customer (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL UNIQUE,
  full_name TEXT NOT NULL,
  phone TEXT,
  country TEXT NOT NULL REFERENCES country(code),
  referred_by INTEGER REFERENCES customer(id)
);
CREATE TABLE product (id INTEGER PRIMARY KEY, name TEXT NOT NULL, price NUMERIC NOT NULL);
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customer(id), placed TEXT NOT NULL);
CREATE TABLE order_item (
  order_id INTEGER NOT NULL REFERENCES orders(id),
  product_id INTEGER NOT NULL REFERENCES product(id),
  qty INTEGER NOT NULL,
  PRIMARY KEY (order_id, product_id)
);
""")
countries = [("TR", "Türkiye"), ("DE", "Germany"), ("NL", "Netherlands")]
db.executemany("INSERT INTO country VALUES (?, ?)", countries)
for p in range(1, 21):
    db.execute("INSERT INTO product VALUES (?, ?, ?)", (p, f"Product {p}", p * 7.5))
for i in range(1, 201):
    db.execute(
        "INSERT INTO customer VALUES (?, ?, ?, ?, ?, ?)",
        (i, f"person{i}@example.test", f"Sample Person {i}", f"+90 000 000 {i:04d}",
         countries[i % 3][0], i - 3 if i > 3 else None),
    )
    for k in range(2):
        order = i * 10 + k
        db.execute("INSERT INTO orders VALUES (?, ?, ?)", (order, i, f"2026-{1 + (i + k) % 12:02d}-15"))
        for j in range(2):
            db.execute("INSERT OR IGNORE INTO order_item VALUES (?, ?, ?)", (order, 1 + (i + k + j) % 20, 1 + j))
db.commit()
db.execute("VACUUM")
db.close()
print(path)
