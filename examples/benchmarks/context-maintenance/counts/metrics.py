counts = {}


def hit(name):
    counts[name] = counts.get(name, 0) + 1
    return counts[name]


def snapshot():
    return counts.copy()
