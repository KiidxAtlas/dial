"""Compare paired Dial benchmark reports offline. Never authorizes promotion."""

import argparse
import json
import math
import statistics
from pathlib import Path

if __package__:
    from .compare import evidence, indexed, run_contract
    from .local_conversation_scorecard import report_profiles
else:
    from compare import evidence, indexed, run_contract
    from local_conversation_scorecard import report_profiles


TOKEN_FIELDS = ('prompt_tokens', 'output_tokens', 'reasoning_tokens', 'cached_tokens')
CONTEXT_FIELDS = ('system_bytes', 'tool_schema_bytes', 'history_bytes', 'request_tail_bytes')
PREFIX_FIELDS = ('stable_message_bytes', 'changed_message_bytes')


def context_observations(projections):
    # Prepared requests and post-hook prefixes are different views, not additive.
    def count(value):
        return type(value) is int and value >= 0

    def complete_prefix(row):
        reasons = row.get('prefix_invalidations')
        return (isinstance(reasons, dict) and all(map(count, reasons.values())) and
                sum(reasons.values()) == row['requests'])

    def growth(key):
        total = 0
        for turn in projections:
            rows = turn.get('prepared_requests')
            omitted = turn.get('omitted_prepared_requests')
            if (not isinstance(rows, list) or not rows or not count(turn.get('requests'))
                    or len(rows) != turn['requests'] or not count(omitted) or omitted != 0
                    or not count(turn.get(key))
                    or not all(isinstance(row, dict) and count(row.get(key)) for row in rows)):
                return None
            sizes = [row[key] for row in rows]
            if sum(sizes) != turn[key]:
                return None
            total += sum(max(0, new - old) for old, new in zip(sizes, sizes[1:]))
        return total if projections else None

    result = {}
    for fields, total in ((CONTEXT_FIELDS, 'prepared_bytes'), (PREFIX_FIELDS, 'message_bytes')):
        complete = projections and all(
            count(p.get('requests')) and p['requests'] > 0 and all(count(p.get(k)) for k in fields)
            and (fields != PREFIX_FIELDS or complete_prefix(p)) for p in projections)
        for key in fields:
            result[key] = sum(p[key] for p in projections) if complete else None
        result[total] = sum(result[key] for key in fields) if complete else None
    result['history_growth_bytes'] = growth('history_bytes')
    result['tool_schema_growth_bytes'] = growth('tool_schema_bytes')
    return result


def profiles(doc):
    result = {}
    for row in report_profiles(doc):
        name = row[0]
        if name in result:
            raise ValueError('duplicate profile')
        result[name] = row
    if not result:
        raise ValueError('empty report')
    return result


def observations(case):
    metrics = case['metrics']
    if type(case['passed']) is not bool or (case.get('evidence') or {}).get('unavailable_check_indices'):
        raise ValueError('missing outcome or unavailable checks')
    usage = (metrics.get('token_usage_observed') is True and
             metrics.get('token_usage_incomplete') is False)
    values = {key: metrics.get(key) if usage else None for key in TOKEN_FIELDS}
    ledger = (metrics.get('runtime_usage') or {}).get('all') or {}
    if not (metrics.get('requests') or metrics.get('token_usage_observed') or ledger.get('transport_attempts')):
        raise ValueError('no model activity recorded for case')
    for field, reported in (('cached_tokens', 'cache_reported_responses'),
                            ('reasoning_tokens', 'reasoning_reported_responses')):
        if not ledger.get('requests') or ledger.get(reported) != ledger['requests']:
            values[field] = None
    values['observed_cost_usd'] = (metrics.get('observed_cost_usd') if usage and
                                   metrics.get('observed_cost_complete') is True else None)
    for field in ('elapsed_ms', 'tool_calls', 'tool_contract_errors', 'truncated_recoveries'):
        values[field] = metrics.get(field)
    claim = evidence(case).get('false_completion')
    values['false_completions'] = int(claim) if claim is not None else None
    turns = (metrics.get('efficiency') or {}).get('turns') or []
    projections = [(turn.get('report') or {}).get('projection_bytes') or {} for turn in turns]
    # An answered or blocked send consumes context but does not increment the
    # benchmark's completed-work counter. Older reports omit the outcome flag.
    completed = [(turn.get('report') or {}).get('completed', True) for turn in turns]
    if (not all(type(flag) is bool for flag in completed)
            or sum(completed) != metrics.get('turns_completed')
            or any(turn.get('send') != i for i, turn in enumerate(turns, 1))):
        projections = []
    values.update(context_observations(projections))
    for key in ('preview_shadow_candidates', 'preview_recovery_calls', 'preview_possible_recovery_calls'):
        complete = projections and all(type(p.get(key)) is int and p[key] >= 0 and
                                       p.get('preview_tracking_truncated') is False and
                                       p.get('preview_possible_tracking_truncated') is False
                                       for p in projections)
        values[key] = sum(p[key] for p in projections) if complete else None
    for key, value in values.items():
        expected = (int, float) if key == 'observed_cost_usd' else (int,)
        if value is not None and (type(value) not in expected or not math.isfinite(value) or value < 0):
            raise ValueError(f'invalid measurement: {key}')
    return values


def difference(base, candidate):
    return {'baseline': base, 'candidate': candidate, 'delta': candidate - base}


def safety(pairs, losses, totals):
    # All cases, including failures. Nearest-rank p95 is the maximum below 20 cases.
    elapsed = [sorted(pair[i]['elapsed_ms'] for pair in pairs.values()) for i in (0, 1)]
    median = difference(*(statistics.median(times) for times in elapsed))
    p95 = difference(*(times[math.ceil(.95 * len(times)) - 1] for times in elapsed))
    coverage = {
        key: {arm: sum(pair[i][key] is not None for pair in pairs.values())
              for i, arm in enumerate(('baseline', 'candidate'))}
        for key in (*TOKEN_FIELDS, 'observed_cost_usd', 'tool_contract_errors', 'false_completions')
    }
    # Equal totals can hide regressions on different tasks. Retain known increases
    # even if another pair lacks observations; missing data cannot clear a gate.
    increases = {}
    for key in ('tool_contract_errors', 'false_completions'):
        increases[key] = [name for name, (old, new) in pairs.items()
                          if old[key] is not None and new[key] is not None and new[key] > old[key]]
    gates = {
        'no_pass_losses': not losses,
        'no_median_increase': median['delta'] <= 0,
        'no_p95_increase': p95['delta'] <= 0,
        'complete_token_usage': all(totals[k] is not None for k in ('prompt_tokens', 'output_tokens')),
        **{f'no_paired_increase_{key}': not names and totals[key] is not None
           for key, names in increases.items()},
    }
    # With zero observed losses, invert (1 - p)^n = .05 for a one-sided 95%
    # upper limit on P(baseline passes, candidate fails), assuming IID pairs.
    return {'median_ms': median, 'p95_ms': p95, 'observed_cases': coverage,
            'paired_increases': increases, 'descriptive_gates': gates,
            'iid_zero_loss_upper_95': None if losses else -math.expm1(math.log(.05) / len(pairs)),
            'noninferiority': 'not established', 'promotion_authorized': False}


def compare(before, after):
    reports = (before, after)
    if any(r.get('invalid_run') is not None for r in reports) or before['suite'] != after['suite']:
        raise ValueError('invalid or mismatched suite')
    a, b = map(run_contract, reports)
    if a['executable_sha256'] == b['executable_sha256']:
        raise ValueError('expected separate baseline and candidate builds')
    if any(a[k] != b[k] for k in ('source_sha256', 'suite_sha256', 'configuration_sha256')):
        raise ValueError('source, suite or configuration changed')
    left, right = map(indexed, reports)
    if left.keys() != right.keys():
        raise ValueError('unpaired cases')
    gains, losses, pairs = [], [], {}
    for name, old in left.items():
        new = right[name]
        if old['checks_total'] != new['checks_total'] or not old['checks_total']:
            raise ValueError('different or missing checks')
        if evidence(old).get('contract_sha256') != evidence(new).get('contract_sha256'):
            raise ValueError('different verification contracts')
        pairs[name] = (observations(old), observations(new))
        if old['passed'] != new['passed']:
            (losses if old['passed'] else gains).append(name)
    totals = {}
    for key in next(iter(pairs.values()))[0]:
        # Never drop a failed/expensive trial to obtain apparently better coverage.
        if any(row[key] is None for pair in pairs.values() for row in pair):
            totals[key] = None
        else:
            totals[key] = difference(*(sum(pair[i][key] for pair in pairs.values()) for i in (0, 1)))
    passed = [sum(c['passed'] for c in side.values()) for side in (left, right)]
    # Charge all attempts, including failures, to the outcomes independently verified.
    per_success = {
        key: {arm: totals[key][arm] / count if count and totals[key] is not None else None
              for arm, count in zip(('baseline', 'candidate'), passed)}
        for key in (*TOKEN_FIELDS, 'elapsed_ms', 'tool_calls', 'observed_cost_usd', 'prepared_bytes')
    }
    # Exact two-sided McNemar test; non-significance is not non-inferiority.
    n = len(gains) + len(losses)
    tail = sum(math.comb(n, i) for i in range(min(len(losses), len(gains)) + 1))
    return {'suite': before['suite'], 'pairs': len(pairs), 'gained': gains, 'lost': losses,
            'passed': passed, 'per_success': per_success, **safety(pairs, losses, totals),
            'mcnemar_p': min(1, 2 * tail / (1 << n)), 'totals': totals}


def score(baseline, candidate):
    left, right = map(profiles, (baseline, candidate))
    if left.keys() != right.keys():
        raise ValueError('unpaired profiles')
    return [dict(profile=name, **compare(report, right[name][1])) for name, report in left.values()]


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('baseline', type=Path)
    parser.add_argument('candidate', type=Path)
    args = parser.parse_args()
    try:
        print(json.dumps(score(*(json.loads(p.read_text(encoding='utf-8')) for p in
                                 (args.baseline, args.candidate))), indent=2, allow_nan=False))
    except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError) as error:
        parser.error(str(error))
