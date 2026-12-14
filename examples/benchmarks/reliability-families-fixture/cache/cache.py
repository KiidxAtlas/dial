class Cache:
    """Positive capacity, FIFO eviction. Missing keys return None."""

    def __init__(self, capacity):
        self.capacity = capacity
        self.values = {}
        self.order = []

    def put(self, key, value):
        self.order.append(key)
        self.values[key] = value
        if len(self.order) > self.capacity:
            del self.values[self.order.pop(0)]

    def get(self, key):
        return self.values.get(key)
