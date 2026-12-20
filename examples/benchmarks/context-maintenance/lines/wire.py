def records(chunks):
    for chunk in chunks:
        yield from chunk.decode("utf-8").splitlines()
