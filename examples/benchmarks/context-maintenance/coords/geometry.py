def move(point, delta):
    return (point[0] + delta[0], point[1] + delta[1])


def trace(steps):
    position = (0, 0)
    path = [position]
    for step in steps:
        position = move(position, step)
        path.append(position)
    return path
