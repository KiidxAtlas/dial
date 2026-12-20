class History:
    def __init__(self):
        self.states = [""]

    def set(self, text):
        self.states.append(text)
        return text

    def undo(self):
        if len(self.states) > 1:
            self.states.pop()
        return self.states[-1]
