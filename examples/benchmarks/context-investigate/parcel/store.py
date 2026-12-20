import sqlite3
from pathlib import Path


def connect():
    db = sqlite3.connect(':memory:')
    db.row_factory = sqlite3.Row
    db.executescript(Path(__file__).with_name('schema.sql').read_text())
    return db


def receive(db, key, depot, ref, recipient):
    with db:
        db.execute('INSERT INTO receipts VALUES (?)', (key,))
        cur = db.execute('INSERT OR IGNORE INTO boxes VALUES (?, ?, ?, ?)',
                         (key, depot, ref, recipient))
        if cur.rowcount:
            db.execute('INSERT INTO events VALUES (?, ?)', (key, 'received'))


def purge(db, key):
    with db:
        db.execute('DELETE FROM boxes WHERE id = ?', (key,))


def latest(db):
    return db.execute('SELECT id FROM boxes ORDER BY rowid DESC LIMIT 1').fetchone()[0]


def public(db, key):
    row = db.execute('SELECT * FROM boxes WHERE id = ?', (key,)).fetchone()
    if not row:
        return None
    return {'tracking': row['id'], 'hub': row['depot'], 'initial': row['recipient'][:1]}
