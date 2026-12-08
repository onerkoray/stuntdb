"""Checks the Action test's target: five customers, all e-mails masked."""
import sqlite3

db = sqlite3.connect("target.db")
assert db.execute("SELECT count(*) FROM customer").fetchone()[0] == 5
assert db.execute("SELECT count(*) FROM customer WHERE email LIKE '%example.test'").fetchone()[0] == 0
assert db.execute("SELECT count(*) FROM orders").fetchone()[0] == 5
print("target ok")
