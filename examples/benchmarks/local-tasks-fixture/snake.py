def advance(body, direction):
    y, x = body[-1]
    dy, dx = direction
    return [(y + dy, x + dx), *body[:-1]]
