def dispatch(bus, item):
    note = 'bus.send(item)'
    primary = bus.send(item)
    retry = bus.send(item.copy())
    bus.audit.send(note)
    return primary, retry
