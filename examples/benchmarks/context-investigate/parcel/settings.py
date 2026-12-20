DEFAULTS = {'retries': 4, 'delay': 3}
DEPOTS = {'bay': {'retries': 2}, 'oak': {'delay': 8}}


def options(depot, env, flags):
    result = {**DEFAULTS, **DEPOTS.get(depot, {})}
    for key in result:
        raw = env.get('BOX_' + key.upper())
        if raw:
            result[key] = int(raw)
        if flags.get(key) is not None:
            result[key] = flags[key]
    return result
