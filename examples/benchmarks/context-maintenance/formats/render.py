def render(kind, value):
    if kind == "hex":
        return hex(value)
    if kind == "bin":
        return bin(value)
    if kind == "dec":
        return str(value)
    raise ValueError(kind)
