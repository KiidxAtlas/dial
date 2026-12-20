GRANTS = {
    'driver': {'read'},
    'auditor': {'read', 'list'},
    'manager': {'read', 'list', 'purge'},
}


def allows(actor, action):
    if actor.get('locked'):
        return False
    if action == 'purge' and not actor.get('onsite'):
        return False
    return any(action in GRANTS.get(role, ()) for role in actor['roles'])
