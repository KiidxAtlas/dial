from loans import overdue


def late(record, today):
    return overdue(record["due"], today)
