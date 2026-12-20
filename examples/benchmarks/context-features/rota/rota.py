from shifts import duration


def total(pairs):
    return sum(duration(start, end) for start, end in pairs)
