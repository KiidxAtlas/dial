def plan(graph, target):
    seen = set()
    order = []

    def visit(name):
        if name in seen:
            raise ValueError("dependency cycle")
        seen.add(name)
        for dep in graph[name]:
            visit(dep)
        order.append(name)

    visit(target)
    return order
