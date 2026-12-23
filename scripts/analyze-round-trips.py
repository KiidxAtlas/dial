#!/usr/bin/env python3
"""Find model rounds in saved Dial sessions that may not have needed a model decision.

Read-only and offline. Prints aggregate counts and timings, never prompts, commands, paths or
tool output. A "round" is one saved assistant response. Every round lands in exactly one bucket,
based on the round before it. Buckets are upper bounds: they show that a round's inputs were
available or its shape was routine, not that skipping it would have been correct.

The predictors are stricter. Each replays one fixed engine rule against history and reports how
often the model did what the rule would have done (precision). Worker transcripts are excluded.
"""
import argparse
import json
import re
import statistics
import sys
from bisect import bisect_left
from collections import Counter, defaultdict
from datetime import datetime
from pathlib import Path

LOOKUP_TOOLS = {'read', 'grep', 'find', 'glob', 'search', 'ast_search', 'history', 'session_search',
                'dep_source', 'inspect', 'code_intel'}
BOOKKEEPING_TOOLS = {'todo', 'plan', 'tool_search', 'tools', 'skill', 'message', 'peers', 'memory',
                     'memory_search', 'tts'}
GIT_READS = {'status', 'diff', 'log', 'show', 'blame', 'branches', 'remotes', 'tags', 'reflog',
             'rev_parse', 'stash_list', 'stash_show', 'grep', 'ls-files', 'rev-parse', 'merge-base', 'cat-file'}
WAIT_ACTIONS = {'wait', 'output', 'list', 'status', 'peek', 'watches'}
READ_COMMANDS = {'rg', 'grep', 'cat', 'sed', 'ls', 'find', 'head', 'tail', 'wc', 'nl', 'jq', 'awk',
                 'stat', 'file', 'tree', 'cut', 'sort', 'uniq', 'echo', 'printf', 'pwd', 'cd', 'true',
                 'which', 'test', 'diff', 'du', 'df', 'fd', 'tr', 'ps', 'lsof', 'date', 'sleep', 'shasum',
                 'basename', 'dirname', '[', '[[', 'for', 'done', 'fi', 'Q'}
CHECK = re.compile(
    r'\b(cargo\s+(\+\S+\s+)?(test|check|build|clippy|nextest|fmt)|make\s+(test|lint|check|preflight)\S*'
    r'|pytest|unittest|(npm|bun|pnpm|yarn|deno)\s+(run\s+)?(test|build|lint|check|typecheck)\S*'
    r'|node\s+--test|vitest|jest|tsc|vue-tsc|eslint|ruff|mypy|go\s+(test|vet|build))\b')
FAILED_TEXT = re.compile(r'test result: FAILED|^error(\[E\d+\])?:|\bFAILED\b|^not ok |\b[1-9]\d* failed\b', re.M)
PATH = re.compile(r'(?:[\w.@~+-]*/)*[\w@+-][\w.@+-]*\.[A-Za-z][A-Za-z0-9]{0,7}\b|(?:[\w.@~+-]+/)+[\w.@+-]+')
WORD = re.compile(r'[A-Za-z_]\w{3,}')
HANDLE = re.compile(r'(@f\d+)\(([^)\n]+)\)')
HANDLE_REF = re.compile(r'@f\d+')

BUCKETS = {
    'first': 'first response to a message',
    'poll': 'only waits on or polls background work',
    'bookkeeping': 'only plan, discovery, skill or messaging calls',
    'wrap_up_after_check': 'final answer right after a passing check',
    'wrap_up_other': 'final answer after anything else',
    'detached_check': 'only runs checks, right after an edit',
    'failure_lookup': 'after a failed check, looks up files its output named',
    'same_file': 'looks again at the files just looked at',
    'available_earlier': 'lookup whose targets were known before the last result',
    'from_last_result': 'lookup whose targets came from the last result',
    'new_lookup': 'lookup with a target not seen before',
    'edit': 'changes files',
    'check': 'only runs checks, not right after an edit',
    'mixed_lookup': 'lookups combined with waits, bookkeeping or checks',
    'other': 'runs scripts, browser or other actions',
}
# Rounds with a plausible mechanical replacement. Everything else is treated as a decision.
CANDIDATES = ('poll', 'bookkeeping', 'wrap_up_after_check', 'detached_check', 'failure_lookup',
              'same_file', 'available_earlier', 'from_last_result')


def key(path):
    """Identify a file by its last two components, so relative and absolute spellings match."""
    return '/'.join([p for p in path.split('/') if p not in ('', '.')][-2:])


def shell_kind(command):
    if CHECK.search(command):
        return 'check'
    if re.search(r'(?<![0-9&])>(?!&|\s*/dev/null)|<<|\bsed\s+(-\w*\s+)*-i|\bfind\b.*-(delete|exec)', command):
        return 'other'
    unquoted = re.sub(r"'[^']*'|\"[^\"]*\"", 'Q', command)
    for part in re.split(r'\|\||&&|[|;\n]', unquoted):
        words = part.split()
        while words and ('=' in words[0] or words[0] in ('do', 'then', 'else', 'if', '(', '{', '}', '!')):
            words.pop(0)
        if not words:
            continue
        if words[0] == 'git':
            words = words[3:] if words[1:2] == ['-C'] else words[1:]
            if not words or words[0] not in GIT_READS:
                return 'other'
            continue
        if words[0] not in READ_COMMANDS:
            return 'other'
    return 'lookup'


def call_kind(name, args):
    name = name.split('.')[0]
    action = str(args.get('action', ''))
    if name in ('bash', 'shell'):
        return shell_kind(str(args.get('command', '')))
    if name == 'finish' or (name == 'plan' and action == 'finish'):
        return 'finish'
    if name in ('edit', 'write'):
        return 'edit'
    if name == 'verify':
        return 'check'
    if name in ('bg', 'jobs', 'task', 'agent'):
        if action in WAIT_ACTIONS:
            return 'wait'
        if action == 'start' and CHECK.search(str(args.get('command', ''))):
            return 'check'
        return 'other'
    if name == 'git':
        return 'lookup' if (args.get('operation') or action) in GIT_READS else 'other'
    if name in LOOKUP_TOOLS:
        return 'lookup'
    return 'bookkeeping' if name in BOOKKEEPING_TOOLS else 'other'


class Call:
    def __init__(self, raw, handles):
        function = raw.get('function') or {}
        self.id = raw.get('id')
        self.name = function.get('name', '')
        try:
            args = json.loads(function.get('arguments') or '{}')
        except ValueError:
            args = {}
        self.args = args if isinstance(args, dict) else {}
        self.kind = call_kind(self.name, self.args)
        # A launched check has no outcome yet; a later wait collects it.
        self.background = bool(self.args.get('background')) or self.name in ('bg', 'jobs')
        self.verifies = bool(self.args.get('verify') or self.args.get('acceptance'))
        self.failed = False
        self.text = ''
        if self.name in ('bash', 'shell'):
            spec = str(self.args.get('command', ''))
        elif self.name == 'edit':
            spec = ' '.join(re.findall(r'^\[([^\]#]+)', str(self.args.get('input', '')), re.M))
        else:
            values = [self.args.get('path'), self.args.get('paths')]
            spec = ' '.join(str(p) for v in values if v for p in (v if isinstance(v, list) else [v]))
        spec = HANDLE_REF.sub(lambda m: handles.get(m.group(), m.group()), spec)
        self.files = {key(p) for p in PATH.findall(spec)}
        query = self.args.get('pattern') or self.args.get('query') or ''
        self.words = set(WORD.findall(str(query)))


class Round:
    def __init__(self, calls):
        self.calls = calls
        self.kinds = {c.kind for c in calls}
        self.total_ms = self.wait_ms = 0  # filled in by charge_requests
        self.files = set()
        self.words = set()
        self.bucket = 'other'

    def checks(self):
        """Checks whose outcome this round's results already show."""
        return [c for c in self.calls
                if (c.kind == 'check' and not c.background) or (c.kind == 'edit' and c.verifies)]

    def final(self):
        return self.kinds <= {'finish'}


def lookup_origin(call, prev, files, words):
    """Where a lookup's inputs were first available: the last result, earlier history, or nowhere."""
    if (call.files & prev.files) or (call.words and not call.words <= words and call.words <= words | prev.words):
        return 'last'
    if (call.files or call.words) and call.files <= files and call.words <= words:
        return 'earlier'
    return 'new'


def classify(cur, prev, files, words):
    if prev is None:
        return 'first'
    if cur.final():
        checks = prev.checks()
        return 'wrap_up_after_check' if checks and not any(c.failed for c in prev.calls) else 'wrap_up_other'
    if cur.kinds <= {'wait'}:
        return 'poll'
    if cur.kinds <= {'bookkeeping'}:
        return 'bookkeeping'
    if 'edit' in cur.kinds:
        return 'edit'
    if cur.kinds <= {'check'}:
        edited = any(c.kind == 'edit' and not c.failed for c in prev.calls)
        return 'detached_check' if edited and not prev.checks() else 'check'
    if cur.kinds != {'lookup'}:
        return 'other' if 'other' in cur.kinds else 'mixed_lookup'
    targets = set().union(*(c.files for c in cur.calls))
    if any(c.failed and c.kind == 'check' for c in prev.calls) and targets & prev.files:
        return 'failure_lookup'
    looked = set().union(*(c.files for c in prev.calls if c.kind == 'lookup'))
    if targets and targets <= looked:
        return 'same_file'
    origins = {lookup_origin(c, prev, files, words) for c in cur.calls}
    if 'new' in origins:
        return 'new_lookup'
    return 'from_last_result' if 'last' in origins else 'available_earlier'


def score_predictors(cur, prev, scores, matched, open_failure=False):
    """Score fixed rules a non-model engine could have applied; exact matches go to `matched`."""
    def score(name, hit, exact):
        entry = scores[name]
        entry['fired'] += 1
        entry['hit'] += hit
        entry['exact'] += exact
        if exact:
            matched.append((entry, cur))

    targets = set().union(*(c.files for c in cur.calls)) if cur.calls else set()
    lookup = cur.kinds == {'lookup'}
    searches = [c for c in prev.calls if c.name in ('grep', 'find', 'glob')]
    if len(prev.calls) == 1 and searches:
        found = {key(p) for _, p in HANDLE.findall(searches[0].text)}
        if len(found) == 1:
            score('search names one file -> open it', bool(targets & found), lookup and targets == found)
    if len(prev.calls) == 1 and prev.calls[0].name == 'read' and not prev.calls[0].failed and len(prev.calls[0].files) == 1:
        same = prev.calls[0].files
        score('read -> read same file', bool(targets & same), lookup and targets == same)
    failed = [c for c in prev.calls if c.kind == 'check' and c.failed]
    if failed:
        named = [key(p) for p in PATH.findall(failed[0].text) if '.' in key(p).split('/')[-1]]
        if named:
            top = {named[0]}
            score('failed check -> open first file it names', bool(targets & top), lookup and targets == top)
    edits = [c for c in prev.calls if c.kind == 'edit']
    if edits and len(edits) == len(prev.calls) and not prev.checks() and not any(c.failed for c in edits):
        score('edit without a check -> run a check', 'check' in cur.kinds, cur.kinds == {'check'})
        if open_failure:
            score('edit after failed check -> rerun check', 'check' in cur.kinds, cur.kinds == {'check'})
    if prev.checks() and not any(c.failed for c in prev.calls):
        score('checks passed -> finish', cur.final(), cur.final())
    if prev.kinds == {'wait'} and not any(c.failed for c in prev.calls):
        score('waited -> wait again', 'wait' in cur.kinds, cur.kinds == {'wait'})


def epoch_ms(stamp):
    try:
        return datetime.fromisoformat(str(stamp).replace('Z', '+00:00')).timestamp() * 1000
    except ValueError:
        return None


def charge_requests(requests, events, diagnostics):
    """Add each request's latency to the response it produced.

    The journal writes a request's final timing after the response it belongs to, so file order
    would charge the next round. Match on start time: a request belongs to the first response saved
    after it started, unless it was interrupted and a user message came first.
    """
    events = sorted((e for e in events if e[0] is not None), key=lambda e: e[0])
    stamps = [e[0] for e in events]
    timed = set()
    for started, total, wait, interrupted in requests:
        if started is None:
            diagnostics['requests without a start time'] += 1
            continue
        for _, owner in events[bisect_left(stamps, started):]:
            if owner is not None:
                owner.total_ms += total
                owner.wait_ms += wait
                timed.add(id(owner))
                break
            if interrupted:
                diagnostics['interrupted request seconds'] += total // 1000
                break
    diagnostics['rounds without timing'] += sum(o is not None and id(o) not in timed for _, o in events)


def analyze_session(lines, scores, seen_ids, diagnostics):
    """Return (rounds, rounds per user turn). `seen_ids` drops rounds copied into forks."""
    rounds, turns, handles, requests, events, matched = [], [], {}, {}, [], []
    files, words = set(), set()
    prev, pending = None, {}
    open_failure = False

    def settle():
        """Fold the finished round's text into what the model had already seen."""
        nonlocal open_failure
        if prev is not None:
            files.update(prev.files, *(c.files for c in prev.calls))
            words.update(prev.words, *(c.words for c in prev.calls))
            checks = prev.checks()
            if checks:
                open_failure = any(c.failed for c in checks)

    for line in lines:
        try:
            record = json.loads(line)
        except ValueError:
            diagnostics['malformed lines'] += 1
            continue
        if record.get('type') == 'runtime':
            node = record.get('node') or {}
            result = node.get('result') or {}
            if node.get('kind') == 'inference' and result.get('phase') in ('completed', 'interrupted'):
                timing = (result.get('data') or {}).get('latency') or {}
                requests[node.get('id')] = (  # later revisions replace earlier ones
                    (result.get('timeline') or {}).get('started_ms'), timing.get('total_ms') or 0,
                    timing.get('response_wait_ms') or 0, result['phase'] == 'interrupted')
            continue
        if record.get('type') != 'message':
            continue
        message = record.get('message') or {}
        role = message.get('role')
        if role == 'user':
            settle()
            prev = None
            open_failure = False
            events.append((epoch_ms(record.get('ts')), None))
            text = str(message.get('content') or '')
            files.update(key(p) for p in PATH.findall(text))
            words.update(WORD.findall(text))
            if 'dial_worker_result' not in message:
                turns.append(0)
        elif role == 'assistant':
            calls = [Call(c, handles) for c in message.get('tool_calls') or []]
            current = Round(calls)
            events.append((epoch_ms(record.get('ts')), current))
            settle()
            current.bucket = classify(current, prev, files - prev.files if prev else files, words)
            if record.get('id') in seen_ids:
                diagnostics['rounds copied by forks'] += 1
            else:
                seen_ids.add(record.get('id'))
                if prev is not None:
                    score_predictors(current, prev, scores, matched, open_failure=open_failure)
                rounds.append(current)
                if turns:
                    turns[-1] += 1
            prev, pending = current, {c.id: c for c in calls}
        elif role == 'tool':
            call = pending.get(message.get('tool_call_id'))
            if call is None:
                continue
            call.text = str(message.get('dial_model_content') or message.get('content') or '')
            process = (message.get('dial_execution') or {}).get('process') or {}
            # Pipes such as `cargo test | tail` hide the exit status, so read the output as well.
            call.failed = bool(message.get('is_error') or process.get('exit_code')
                               or (call.kind == 'check' and FAILED_TEXT.search(call.text)))
            for handle, path in HANDLE.findall(call.text):
                handles[handle] = path
            prev.files.update(key(p) for p in PATH.findall(call.text))
            prev.words.update(WORD.findall(call.text))
    charge_requests(requests.values(), events, diagnostics)
    for entry, current in matched:
        entry['exact_ms'] += current.total_ms
    return rounds, [t for t in turns if t]


def analyze(paths):
    scores = defaultdict(Counter)
    diagnostics, seen, rounds, turns, sessions = Counter(), set(), [], [], 0
    for path in paths:
        try:
            with open(path, encoding='utf-8', errors='replace') as lines:
                found, per_turn = analyze_session(lines, scores, seen, diagnostics)
        except OSError:
            diagnostics['unreadable sessions'] += 1
            continue
        sessions += bool(found)
        for r in found:  # keep aggregates only; session text can be large
            for c in r.calls:
                c.text = ''
            r.files = r.words = None
        rounds += found
        turns += per_turn
    return summarize(rounds, turns, sessions, scores, diagnostics)


def summarize(rounds, turns, sessions, scores, diagnostics):
    total_ms = sum(r.total_ms for r in rounds)
    buckets = {}
    for name in BUCKETS:
        members = [r for r in rounds if r.bucket == name]
        buckets[name] = {
            'rounds': len(members),
            'round_share': len(members) / len(rounds) if rounds else 0,
            'model_ms': sum(r.total_ms for r in members),
            'time_share': sum(r.total_ms for r in members) / total_ms if total_ms else 0,
            'wait_ms': sum(r.wait_ms for r in members),
            'median_ms': statistics.median(r.total_ms for r in members) if members else 0,
        }
    all_calls = [c for r in rounds for c in r.calls]
    edits = [c for c in all_calls if c.kind == 'edit']
    greps = [c for c in all_calls if c.name == 'grep']
    reads = [c for c in all_calls if c.name == 'read']
    verifies = [c for c in all_calls if c.name == 'verify']
    tool_rounds = [r for r in rounds if r.calls]
    ordered = sorted(turns)
    mechanical_rounds = sum(buckets[name]['rounds'] for name in CANDIDATES)
    mechanical_ms = sum(buckets[name]['model_ms'] for name in CANDIDATES)
    decision_rounds = len(rounds) - mechanical_rounds
    feature_adoption = {
        'grep_calls': len(greps),
        'grep_with_preview': sum(bool(c.args.get('preview')) for c in greps),
        'grep_with_focus': sum(c.args.get('focus_line') is not None for c in greps),
        'read_calls': len(reads),
        'read_with_structural_context': sum(bool(c.args.get('structural_context')) for c in reads),
        'read_with_widen': sum(bool(c.args.get('widen')) for c in reads),
        'read_batched_paths': sum(isinstance(c.args.get('paths'), list) and len(c.args['paths']) > 1 for c in reads),
        'edit_calls': len(edits),
        'edits_with_check_attached': sum(c.verifies for c in edits),
        'verify_calls': len(verifies),
        'verify_with_failed_target': sum(
            isinstance(c.args.get('targets'), list) and 'failed' in c.args['targets'] for c in verifies
        ),
    }
    return {
        'sessions': sessions,
        'rounds': len(rounds),
        'user_turns': len(turns),
        'rounds_per_turn_median': statistics.median(ordered) if ordered else 0,
        'rounds_per_turn_p90': ordered[int(0.9 * (len(ordered) - 1))] if ordered else 0,
        'model_ms': total_ms,
        'wait_ms': sum(r.wait_ms for r in rounds),
        'slow_rounds': {'rounds': sum(r.total_ms > 300_000 for r in rounds),
                        'model_ms': sum(r.total_ms for r in rounds if r.total_ms > 300_000)},
        'single_call_share': sum(len(r.calls) == 1 for r in tool_rounds) / len(tool_rounds) if tool_rounds else 0,
        'decision_rounds': decision_rounds,
        'mechanical_rounds': mechanical_rounds,
        'decision_density': decision_rounds / len(rounds) if rounds else 0,
        'decision_time_share': (total_ms - mechanical_ms) / total_ms if total_ms else 0,
        'edits': len(edits),
        'edits_with_check_attached': feature_adoption['edits_with_check_attached'],
        'feature_adoption': feature_adoption,
        'buckets': buckets,
        'predictors': {name: dict(score) for name, score in scores.items()},
        'diagnostics': dict(diagnostics),
    }


def render(report):
    hours = 3.6e6
    slow = report['slow_rounds']
    adopt = report.get('feature_adoption') or {}
    out = [f"{report['sessions']} sessions, {report['user_turns']} user turns, {report['rounds']} model rounds, "
           f"{report['model_ms'] / hours:.1f} h model time ({report['wait_ms'] / hours:.1f} h waiting for a response)",
           f"Rounds per user turn: median {report['rounds_per_turn_median']:g}, p90 {report['rounds_per_turn_p90']}",
           f"Decision density (diagnostic lower bound): {report['decision_density']:.0%} of rounds "
           f"({report['decision_rounds']} of {report['rounds']}), {report['decision_time_share']:.0%} of model time",
           f"Rounds over 5 minutes: {slow['rounds']}, holding {slow['model_ms'] / hours:.1f} h of the total",
           f"Tool rounds with a single call: {report['single_call_share']:.0%}",
           f"Edits with a check attached: {report['edits_with_check_attached']} of {report['edits']}",
           f"Flag adoption: grep preview {adopt.get('grep_with_preview', 0)}/{adopt.get('grep_calls', 0)}, "
           f"focus {adopt.get('grep_with_focus', 0)}/{adopt.get('grep_calls', 0)}; "
           f"read structural_context {adopt.get('read_with_structural_context', 0)}/{adopt.get('read_calls', 0)}, "
           f"batched {adopt.get('read_batched_paths', 0)}/{adopt.get('read_calls', 0)}; "
           f"verify failed {adopt.get('verify_with_failed_target', 0)}/{adopt.get('verify_calls', 0)}", '',
           f"{'bucket':<21}{'rounds':>8}{'share':>7}{'hours':>7}{'time':>6}{'median':>8}  meaning"]
    ranked = sorted(report['buckets'].items(), key=lambda item: -item[1]['model_ms'])
    for name, b in ranked:
        mark = '*' if name in CANDIDATES else ' '
        out.append(f"{mark}{name:<20}{b['rounds']:>8}{b['round_share']:>7.1%}{b['model_ms'] / hours:>7.1f}"
                   f"{b['time_share']:>6.0%}{b['median_ms'] / 1000:>7.1f}s  {BUCKETS[name]}")
    marked = [report['buckets'][n] for n in CANDIDATES]
    out += [f"* possible mechanical rounds, upper bound: {sum(b['round_share'] for b in marked):.0%} of rounds, "
            f"{sum(b['time_share'] for b in marked):.0%} of model time", '',
            f"{'fixed rule replayed against history':<44}{'fired':>7}{'included':>10}{'exact':>7}{'hours':>7}"]
    for name, s in sorted(report['predictors'].items(), key=lambda item: -item[1].get('exact_ms', 0)):
        out.append(f"{name:<44}{s['fired']:>7}{s.get('hit', 0) / s['fired']:>10.0%}{s.get('exact', 0) / s['fired']:>7.0%}"
                   f"{s.get('exact_ms', 0) / hours:>7.1f}")
    out.append('included: the next round did this, perhaps with other work. exact: it did only this.')
    if report['diagnostics']:
        out += ['', 'Coverage: ' + ', '.join(f'{v} {k}' for k, v in sorted(report['diagnostics'].items()))]
    return '\n'.join(out)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument('paths', nargs='*', type=Path, help='session .jsonl files (default: every saved session)')
    parser.add_argument('--root', type=Path, default=Path.home() / '.dial' / 'projects')
    parser.add_argument('--project', default='', help='only project state directories containing this text')
    parser.add_argument('--since', default='', help='only sessions started on or after YYYYMMDD')
    parser.add_argument('--json', action='store_true')
    options = parser.parse_args()
    paths = options.paths or sorted(
        p for p in options.root.glob('*/sessions/*.jsonl')
        if options.project in p.parent.parent.name and p.name >= options.since)
    report = analyze(paths)
    if not report['rounds']:
        sys.exit('no model rounds found')
    print(json.dumps(report, indent=2) if options.json else render(report))


if __name__ == '__main__':
    main()
