from settings import options


def deliver(send, sleep, depot, env, flags):
    config = options(depot, env, flags)
    for attempt in range(config['retries'] + 1):
        try:
            return send()
        except TimeoutError:
            if attempt == config['retries']:
                raise
            sleep(min(10, config['delay'] * 2**attempt))


def publish(kind, emit):
    from plugins import subscriptions
    seen = set()
    for topic, target in subscriptions:
        if topic in ('*', kind) and target not in seen:
            emit(target)
            seen.add(target)


def replay(records, emit):
    for kind in records:
        publish(kind, emit)
