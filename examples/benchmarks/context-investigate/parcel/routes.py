import re

import store
from policy import allows


def detail(db, key):
    return store.public(db, key)


def recent(db, key):
    return store.latest(db)


def remove(db, key):
    return store.purge(db, key)


# Method, full path pattern, action, handler. Order matters.
RULES = [
    ('GET', r'/boxes/(\d+)', 'read', detail),
    ('GET', r'/boxes/([a-z]+)', 'read', detail),
    ('GET', r'/boxes/(latest)', 'list', recent),
    ('DELETE', r'/boxes/(\w+)', 'purge', remove),
]


def request(db, actor, method, path):
    for verb, pattern, action, handler in RULES:
        match = re.fullmatch(pattern, path)
        if verb == method and match:
            if not allows(actor, action):
                raise PermissionError(action)
            return handler(db, match[1])
    raise LookupError(path)
