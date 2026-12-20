def pending(deps, done):
    return set(deps) - done
