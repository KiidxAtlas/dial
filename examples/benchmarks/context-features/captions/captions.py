from clock import seconds


def transcript(cues):
    return [f"{seconds(start)} {text}" for start, end, text in cues]
