from trails import route


def directions(graph, start, end):
    if route(graph, start, end):
        return f"{start} > {end}"
    return "No route"
