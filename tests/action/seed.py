"""Creates a small synthetic source and an empty target for the Action test."""
import sqlite3
import sys

SCHEMA = """
CREATE TABLE customer (id INTEGER PRIMARY KEY, email TEXT NOT NULL, country TEXT NOT NULL);
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customer(id), total NUMERIC);
"""

source, target = sys.argv[1], sys.argv[2]
with sqlite3.connect(source) as db:
    db.executescript(SCHEMA)
    for i in range(1, 41):
        db.execute("INSERT INTO customer VALUES (?, ?, ?)", (i, f"user{i}@example.test", "TR" if i % 2 else "DE"))
        db.execute("INSERT INTO orders VALUES (?, ?, ?)", (i, i, i * 10))
with sqlite3.connect(target) as db:
    db.executescript(SCHEMA)
