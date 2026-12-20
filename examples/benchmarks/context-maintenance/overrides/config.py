def resolve(key, layers, fallback=None):
    for layer in layers:
        if layer.get(key):
            return layer[key]
    return fallback
