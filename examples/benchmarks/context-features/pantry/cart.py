from recipes import scale


def ingredients(recipe):
    return sorted(scale(recipe, 1).items())
