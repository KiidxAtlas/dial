def key(title):
    return "post:" + "-".join(title.casefold().split())
