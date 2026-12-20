def batches(rows, size):
    rows = list(rows)
    return [rows[i:i + size] for i in range(0, len(rows), size)]


def send(rows, size, write):
    for group in batches(rows, size):
        write(group)
