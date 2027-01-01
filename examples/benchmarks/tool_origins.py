"""Tool provenance shared by the terminal metrics and retained stream trace readers."""
from collections import Counter


def dial_origin(call_id):
    # Dial reserves this ID prefix for runtime checks (agent/verify/evidence.rs).
    if not isinstance(call_id, str) or not call_id.strip():
        return 'unknown'
    return 'automatic' if call_id.startswith('focused-check:') else 'model'


def origin_counts(origins):
    counts = Counter(origins)
    # Legacy ledgers can omit IDs. Don't label a partial attribution as a complete split.
    return {f'{key}_tool_calls': None if counts['unknown'] else counts[key]
            for key in ('model', 'automatic')}
