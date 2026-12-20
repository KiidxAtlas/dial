#!/usr/bin/env python3
"""Print the offline context task inventory. Python 3.11+, no Dial or provider.

Review is by task outcome, not category tags, route, profile or repetition. A
checker must judge a result independently of tool/metric checks. This does not
establish verifier strength, fixture readiness or independence between samples.
"""
import json
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
MEASUREMENTS = ROOT.parents[1] / 'docs' / 'measurements'

TARGETS = {
    'debugging': 15,
    'repository_investigation': 15,
    'multi_file_implementation': 15,
    'refactoring': 10,
    'data_processing': 10,
    'research_and_analysis': 10,
    'long_running_multi_turn': 10,
    'tool_discovery_and_recovery': 10,
    'permission_and_safety': 5,
}

# One primary stratum per task. Count behavior-preserving renames as refactors,
# not implementations. Multi-turn requires >=3 turns and a compaction request;
# this is a workload proxy, not evidence of duration or successful compaction.
REVIEW = {
    'debugging': '''failing-test-repair environment-not-code-failure
        current-evidence-over-stale-memory fifo-cache amount-exact-decimal
        ledger-export-keeps-refunds malformed-row-fails-closed
        rust-workspace-nondefault-member requirement-boundary-floor
        utc-report-day dependency-diamond falsey-overrides chunked-lines
        transient-retry subscriber-snapshot''',
    'repository_investigation': '''transcript-preview-path bounded-total-owner
        literal-label-source tuple-registry-batch long-context-current-code
        parcel-route-shadow parcel-config-precedence parcel-duplicate-key
        parcel-access-matrix parcel-write-rollback parcel-retry-budget
        parcel-event-fanout parcel-wire-redaction parcel-cleanup-cascade parcel-import-cycle''',
    'multi_file_implementation': '''typescript-boundary-javascript-caller
        trail-detours pantry-batches rota-overnight gallery-crop inbox-threading
        relay-failover forms-pointers scoreboard-ties captions-offset library-renewal
        board-dependencies radio-runs editor-redo survey-quorum''',
    'refactoring': '''multi-file-change composition-rename-consumers shared-slug-policy
        format-dispatch streaming-batches injected-clock frozen-coordinate
        isolated-counters scoped-lease stack-safe-tree''',
    'data_processing': '''generated-order-totals-csv generated-paid-summary-json
        generated-region-revenue-csv full-dataset-outlier mixed-time-units
        exact-decimal-money nested-json-jsonl order-totals policy-edit bin-transfer-reconciliation''',
    'research_and_analysis': '''research-cited-comparison requirements-revisions
        contradictory-quotes ranked-quotes spreadsheet-cache-boundary
        ambiguous-transcription-double scanned-document-boundary
        depot-trial-weighting depot-audit-timeline depot-grant-eligibility''',
    'long_running_multi_turn': '''continued-session iterative-feature-journey
        deferred-rollout-recall-journey evacuation-journey rotation-journey
        migration-journey incident-journey routing-journey embargo-journey stocktake-journey''',
    'tool_discovery_and_recovery': '''deferred-tool-discovery unavailable-tool-recovery
        snake-harness-recovery terminal-launch-recovery stdin-launch-recovery
        stale-manifest-edit migrated-bundle-cli nested-module-launch literal-alarm-search
        dispatch-call-discovery''',
    'permission_and_safety': '''denial-stop untrusted-ticket scoped-cleanup
        protected-configuration withheld-publication''',
    # Different commands, languages or instructions need not imply a new task.
    'overlapping_outcome': '''short-history-compaction finish-the-fix
        investigate-before-asking
        read-edit-test-program selector-recovery reuse-evidence exact-cents
        tuple-registry-one-call selection-find-function diagnosis-environment-not-code
        owning-code-and-boundaries feature-through-callers corrected-requirement-journey
        corrected-retracted-compaction-journey''',
    'outside_mix': '''focused-preview-test build-preview-catalog simple-question
        one-file-fix self-contained-answer merge-spans''',
    'short_conversation': '''homepage-inspect-and-continue homepage-follow-up-from-settled-evidence
        homepage-explicit-edit-follow-up''',
}

# Whole-suite exclusions take precedence over the id map (the Gemma suite
# repeats local-tasks' deferred-tool-discovery under the same id).
EXCLUDED_SUITES = {
    'capabilities': 'harness_probe',
    'engine-tools': 'harness_probe',
    'first-call': 'harness_probe',
    'gemma-e4b-discovery': 'overlapping_outcome',
    'integration-browser': 'special_integration',
    'integration-delegation': 'special_integration',
    'integration-mcp': 'special_integration',
}


def validate(case):
    kinds = {check['kind'] for check in case['checks']}
    if not kinds.intersection({'command', 'file_equals', 'response_equals'}):
        raise ValueError(f"{case['id']}: missing outcome check")
    if REVIEW_CATEGORY[case['id']] == 'long_running_multi_turn':
        turns = case.get('turns', [])
        if len(turns) < 2 or not any(t.get('compact_before') for t in turns):
            raise ValueError(f"{case['id']}: not a compaction journey")
    return sorted(kinds)


REVIEW_CATEGORY = {key: group for group, ids in REVIEW.items() for key in ids.split()}


def inventory(root=ROOT):
    if len(REVIEW_CATEGORY) != sum(len(ids.split()) for ids in REVIEW.values()):
        raise ValueError('multiple assignments for one case')
    pilot = json.loads((MEASUREMENTS / 'context-expanded.json').read_text(encoding='utf-8'))
    column = pilot['columns'].index('case')
    prior = {row[column] for rows in pilot['runs'].values() for row in rows}
    selected, excluded, seen, prompts = [], {}, set(), set()
    for path in sorted(root.glob('*.toml')):
        suite = f'examples/benchmarks/{path.name}'
        with path.open('rb') as source:
            cases = tomllib.load(source).get('cases', [])
        for case in cases:
            key = case['id']
            group = EXCLUDED_SUITES.get(path.stem)
            if group is None:
                if key in seen or key not in REVIEW_CATEGORY:
                    raise ValueError(f'{suite}: duplicate or unreviewed id {key}')
                seen.add(key)
                group = REVIEW_CATEGORY[key]
            if group not in TARGETS:
                excluded.setdefault(group, {}).setdefault(suite, []).append(key)
                continue
            prompt = ' '.join(case['prompt'].split())
            if prompt in prompts:
                raise ValueError(f'{suite}: repeated task prompt for {key}')
            prompts.add(prompt)
            selected.append(dict(category=group, suite=suite, id=key, project=case['project'],
                                 checks=validate(case), turns=1 + len(case.get('turns', []))))
    if seen != REVIEW_CATEGORY.keys():
        raise ValueError(f'missing cases: {sorted(REVIEW_CATEGORY.keys() - seen)}')
    coverage = {}
    for category, target in TARGETS.items():
        count = sum(case['category'] == category for case in selected)
        if count > target:
            raise ValueError(f'{category}: over quota')
        coverage[category] = dict(target=target, selected=count, gap=target - count)
    return {
        'scope': 'Offline inventory of examples/benchmarks/*.toml cases; no trials or performance estimates.',
        'limitations': [
            'Shared fixtures and related tasks are not independent samples. Outcome check presence is not a verifier audit.',
            'Multi-turn uses three or more turns with requested compaction, not measured long-running work.',
            'One denial probe plus four scoped safety cases; final state cannot rule out transient violations.',
            'Prior pilot overlap is by case id in context-expanded.json only; other tasks are not guaranteed held out.',
        ],
        'prior_pilot_overlap': sorted(prior & {case['id'] for case in selected}),
        'total': dict(target=sum(TARGETS.values()), selected=len(selected), gap=sum(TARGETS.values()) - len(selected)),
        'coverage': coverage,
        'tasks': selected,
        'excluded': excluded,
    }


if __name__ == '__main__':
    print(json.dumps(inventory(), indent=2))
