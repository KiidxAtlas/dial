class Bus:
    def __init__(self):
        self.listeners = []

    def add(self, callback):
        self.listeners.append(callback)

    def remove(self, callback):
        self.listeners.remove(callback)

    def emit(self, event):
        for callback in self.listeners:
            callback(event)
