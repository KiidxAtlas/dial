def preorder(node):
    name, children = node
    yield name
    for child in children:
        yield from preorder(child)
