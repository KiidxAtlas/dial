from scores import best


def leaders(rows):
    high = best(rows)
    return [name for name, score in rows if score == high]
