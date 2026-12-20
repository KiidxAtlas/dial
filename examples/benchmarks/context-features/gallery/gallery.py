from geometry import square


def thumbnail(image):
    size = square(len(image[0]), len(image))
    return [row[:size] for row in image[:size]]
