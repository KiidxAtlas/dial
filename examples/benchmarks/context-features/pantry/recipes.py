def scale(recipe, batches):
    return {name: qty * batches for name, qty in recipe.items()}
