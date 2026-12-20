from history import History


def apply(actions):
    h = History()
    result = ""
    for op, text in actions:
        if op == "set":
            result = h.set(text)
        elif op == "undo":
            result = h.undo()
    return result
