from worker import replay

subscriptions = [
    ('failed', 'pager'),
    ('*', 'audit'),
    ('received', 'index'),
    ('failed', 'audit'),
    ('failed', 'mail'),
    ('*', 'index'),
]


def bootstrap(emit):
    replay(['received'], emit)
