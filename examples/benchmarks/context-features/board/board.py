from jobs import pending


def remaining(deps, done):
    return len(pending(deps, done))
