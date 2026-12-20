import time


def valid(deadline):
    return time.time() < deadline


def active(sessions):
    return [name for name, deadline in sessions.items() if valid(deadline)]
