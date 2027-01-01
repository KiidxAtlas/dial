"""Turn one trial's retained Dial or Pi logs into a step-by-step trace.

A pure function of the saved files: no model, network or clock, so rerunning it gives identical bytes.
The logs and traces hold unredacted prompts, code and tool output; keep them private.

    python3 trial_trace.py TRIAL_DIR...     # writes agent/trace.json and agent/trace.md, exits 1 on gaps

Expected in TRIAL_DIR/agent: stream.jsonl (native JSON events), state/ (session journals),
provenance.json and first_request.json.
"""
from collections import Counter, deque
import json
from pathlib import Path
import sys

from tool_origins import dial_origin, origin_counts

RESULT_KINDS = ('success', 'negative_discovery', 'failed_verification', 'execution_error', 'uncertain')


def read_jsonl(path):
    """Records plus the number of unreadable lines (a killed process can leave a torn last line)."""
    records, bad = [], 0
    if not path.is_file():
        return records, bad
    for line in path.read_text(encoding='utf-8', errors='replace').split('\n'):
        if not line.startswith('{'):
            bad += bool(line.strip())
            continue
        try:
            records.append(json.loads(line))
        except ValueError:
            bad += 1
    return records, bad


def plain(content):
    if isinstance(content, str):
        return content
    if isinstance(content, list):
        return ''.join(b.get('text') or f"[{b.get('type')}]" for b in content if isinstance(b, dict))
    return '' if content is None else json.dumps(content, sort_keys=True)


def parsed(raw):
    try:
        return json.loads(raw)
    except ValueError:
        return raw


def dial_trace(events, journals):
    steps, problems = [], []
    results, injected, answered_at, assistants, prompts = {}, {}, [], 0, 0
    main = journals[0] if journals else []
    for journal in journals:
        for entry in journal:
            message = entry.get('message') or {}
            if message.get('role') == 'tool' and message.get('tool_call_id'):
                results.setdefault(message['tool_call_id'], deque()).append(message)
            elif entry.get('type') == 'custom' and entry.get('custom_type') == 'focused_check_v1':
                record = entry.get('data') or {}
                if isinstance(record, dict) and record.get('call_id') and isinstance(record.get('content'), str):
                    results.setdefault(record['call_id'], deque()).append(record)
                else:
                    problems.append('incomplete focused check journal record')
    for entry in main:
        message = entry.get('message') or {}
        if message.get('role') == 'assistant':
            assistants += 1
            answered_at.append(entry.get('ts'))
        elif message.get('role') == 'user':
            prompts += 1
            if prompts > 1:
                injected.setdefault(assistants, []).append(plain(message.get('content')))

    request, closed, arguments, final = 1, False, {}, {}

    def add(kind, **fields):
        steps.append({'request': request, 'kind': kind, **fields})

    def advance():
        nonlocal request, closed
        if closed:
            request, closed = request + 1, False

    for event in events:
        kind = event.get('type')
        if kind in ('reasoning', 'text'):
            advance()
            if steps and steps[-1]['kind'] == kind and steps[-1]['request'] == request:
                steps[-1]['text'] += event['delta']
            else:
                add(kind, text=event['delta'])
        elif kind == 'tool_arguments':
            advance()
            arguments.setdefault(event['id'], []).append(event['delta'])
        elif kind == 'usage':
            advance()
            closed = True
            add('usage', input=event.get('prompt_tokens'), output=event.get('output_tokens'),
                seconds=event.get('seconds'))
        elif kind == 'cached_usage':
            for step in reversed(steps):
                if step['kind'] == 'usage':
                    step.update(cache_read=event.get('read_tokens'), cache_write=event.get('write_tokens'))
                    break
        elif kind == 'tool_call':
            call = event.get('call_id')
            args = parsed(''.join(arguments.pop(call))) if call in arguments else event.get('arguments')
            if results.get(call) and 'arguments' in results[call][0]:
                recorded = results[call][0]['arguments']
                if args is not None and args != recorded:
                    problems.append(f'arguments disagree with journal for {call}')
                args = recorded
            add('tool_call', id=call, name=event.get('name'), summary=event.get('summary'), arguments=args)
        elif kind == 'tool_result':
            call = event.get('call_id')
            message = results[call].popleft() if results.get(call) else None
            evidence = message.get('dial_evidence') if message else None
            label = evidence.get('result_kind') if isinstance(evidence, dict) else None
            add('tool_result', id=call, name=event.get('name'), is_error=event.get('is_error'),
                result_kind=label if label in RESULT_KINDS else 'unknown', seconds=event.get('seconds'),
                text=plain(message.get('content')) if message else event.get('text'),
                source='journal' if message else 'stream (may be clipped)')
        elif kind == 'result_review':
            review = event['review']
            add('result_review', text=review.get('reply'), **{k: review.get(k) for k in (
                'status', 'detail', 'reasoning', 'messages', 'usage', 'seconds')})
        elif kind in ('notice', 'background'):
            add('harness', text=event.get('message'))
        elif kind == 'result':
            final = event
    if any(record.get('call_id') for queue in results.values() for record in queue):
        problems.append('focused check journal record missing from stream')
    # Messages Dial put in the conversation itself, e.g. completion nudges.
    placed = []
    for index, step in enumerate(steps):
        placed.append(step)
        following = steps[index + 1]['request'] if index + 1 < len(steps) else None
        if following != step['request']:
            placed += [{'request': step['request'], 'kind': 'harness_message', 'text': text}
                       for text in injected.get(step['request'], [])]
    total = ((final.get('usage') or {}).get('total') or {}).get('all') or {}
    if not final:
        problems.append('no final result event')
    if not main:
        problems.append('no session journal')
    rounds = [s for s in placed if s['kind'] == 'usage']
    if len(rounds) == len(answered_at):
        for step, at in zip(rounds, answered_at):
            step['at'] = at
    missing = [s['id'] for s in placed if s['kind'] == 'tool_result' and s['source'] != 'journal']
    if main and missing:
        problems.append(f'{len(missing)} tool results are not in the journal')
    efficiency = final.get('efficiency') or {}
    projection = efficiency.get('projection_bytes') or {}
    observed = projection.get('provider_observations')
    if observed:
        # Failed attempts, missing observations or omitted rows can shift positional matches.
        prepared = projection.get('prepared_requests', [])
        sizes = [row.get('provider_bytes') for row in prepared]
        if (len(rounds) == observed == len(sizes) == projection.get('requests')
                and all(isinstance(row, dict) and isinstance(row.get('payload_bytes'), int) for row in sizes)
                and sum(row['payload_bytes'] for row in sizes) == projection.get('provider_payload_bytes')):
            for step, row in zip(rounds, sizes):
                step['provider_bytes'] = row
        else:
            problems.append('provider byte measurements incomplete or not aligned with usage')
    outcome = {'ok': final.get('ok'), 'outcome': final.get('outcome'), 'error': final.get('error'),
               'completion_evidence': efficiency.get('completion_evidence'),
               'incomplete_stops': projection.get('incomplete_stops'),
               'completion_nudges': projection.get('completion_nudges')}
    if observed is not None:
        outcome.update(provider_observations=observed, provider_payload_bytes=projection.get('provider_payload_bytes'))
    return placed, outcome, {'requests': total.get('requests'), 'input': total.get('input'),
                             'output': total.get('output')}, problems


def pi_trace(events, journals):
    steps, problems, request = [], [], 0
    totals = {'requests': 0, 'input': 0, 'output': 0}
    stop, ended, prompts = {}, False, 0
    for event in events:
        kind = event.get('type')
        if kind == 'agent_end':
            ended = True
        elif kind == 'auto_retry_start':
            steps.append({'request': request, 'kind': 'harness', 'text': json.dumps(event, sort_keys=True)})
        if kind != 'message_end':
            continue
        message = event.get('message') or {}
        role = message.get('role')
        if role == 'assistant':
            request += 1
            for block in message.get('content') or []:
                if block.get('type') == 'thinking':
                    steps.append({'request': request, 'kind': 'reasoning', 'text': block.get('thinking') or ''})
                elif block.get('type') == 'text':
                    steps.append({'request': request, 'kind': 'text', 'text': block.get('text') or ''})
                elif block.get('type') == 'toolCall':
                    steps.append({'request': request, 'kind': 'tool_call', 'id': block.get('id'),
                                  'name': block.get('name'), 'arguments': block.get('arguments')})
            usage = message.get('usage') or {}
            read, write = usage.get('cacheRead') or 0, usage.get('cacheWrite') or 0
            row = {'input': (usage.get('input') or 0) + read + write, 'output': usage.get('output') or 0}
            steps.append({'request': request, 'kind': 'usage', **row, 'cache_read': read, 'cache_write': write,
                          'at': message.get('timestamp')})
            totals['requests'] += 1
            for key in row:
                totals[key] += row[key]
            stop = {'stop_reason': message.get('stopReason'), 'error': message.get('errorMessage')}
        elif role == 'toolResult':
            steps.append({'request': request, 'kind': 'tool_result', 'id': message.get('toolCallId'),
                          'name': message.get('toolName'), 'is_error': message.get('isError'),
                          'result_kind': 'unknown', 'text': plain(message.get('content')), 'source': 'stream'})
        elif role == 'user':
            prompts += 1
            if prompts > 1:
                steps.append({'request': request, 'kind': 'harness_message', 'text': plain(message.get('content'))})
    if not ended:
        problems.append('no agent_end event')
    if not journals:
        problems.append('no session journal')
    return steps, stop, totals, problems


def compact_bytes(value):
    return len(json.dumps(value, ensure_ascii=False, separators=(',', ':')).encode('utf-8'))


def snapshot_tools(first):
    # Dial's snapshot precedes public grouping and provider conversion. Pi's may be native.
    request = first.get('request', first)
    tools = request.get('tools') if isinstance(request, dict) else None
    if not isinstance(tools, list):
        return []
    rows = []
    for tool in tools:
        if not isinstance(tool, dict):
            continue
        definition = tool.get('function') or tool
        mark = tool.get('dial_tool_offer') or {}
        if isinstance(definition, dict) and isinstance(mark, dict):
            rows.append({'name': definition.get('name'), 'bytes': compact_bytes(tool),
                         'deferred': bool(mark.get('deferred') or tool.get('defer_loading'))})
    return rows


def build(trial):
    agent = Path(trial) / 'agent'
    problems = []
    try:
        provenance = json.loads((agent / 'provenance.json').read_text())
    except (OSError, ValueError):
        raise SystemExit(f'{agent}: no provenance.json; this trial was not run with log capture')
    events, bad = read_jsonl(agent / 'stream.jsonl')
    if provenance.get('unsynced'):
        problems.append(f"files incomplete on the host: {provenance['unsynced']}")
    if bad:
        problems.append(f'{bad} unreadable stream lines')
    journals = []
    for path in sorted((agent / 'state').rglob('*.jsonl')):
        records, torn = read_jsonl(path)
        if torn:
            problems.append(f'{torn} unreadable lines in {path.name}')
        if records and records[0].get('type') == 'session':
            journals.append(records)
    session = next((e.get('session_id') for e in events if e.get('type') == 'system'), None)
    journals.sort(key=lambda j: j[0].get('id') != session)
    harness = provenance['agent']
    reader = {'dial': dial_trace, 'pi': pi_trace}[harness]
    steps, outcome, totals, found = reader(events, journals)
    problems += found
    usage = [s for s in steps if s['kind'] == 'usage']
    # Dial's result review is a separate request outside the conversation; it reports its own usage.
    reviews = [s for s in steps if s['kind'] == 'result_review']
    spent = usage + [s['usage'] or {} for s in reviews]
    observed = {'requests': len(spent), **{k: sum(s.get(k) or 0 for s in spent) for k in ('input', 'output')}}
    if observed != totals:
        problems.append(f'per-request usage {observed} does not add up to the reported {totals}: '
                        'a model request is missing from the logs')
    calls = Counter(s['id'] for s in steps if s['kind'] == 'tool_call')
    for step in steps:
        if step['kind'] in ('tool_call', 'tool_result'):
            key = step['id']
            step['origin'] = (dial_origin(key) if harness == 'dial' else
                              'model' if key and key in calls else 'unknown')
    results = [s for s in steps if s['kind'] == 'tool_result']
    answered = Counter(s['id'] for s in results)
    counts = dict.fromkeys((*RESULT_KINDS, 'unknown'), 0)
    for result in results:
        counts[result['result_kind']] += 1
    if calls != answered:
        mismatches = (calls - answered) | (answered - calls)
        problems.append(f'tool calls without a matching result: {sorted(map(str, mismatches))}')
    if any(count > 1 for count in calls.values()):
        problems.append('repeated tool call IDs; journal attribution may be ambiguous')
    if any(s['kind'] == 'tool_call' and s.get('arguments') is None for s in steps):
        problems.append('a tool call has no recorded arguments')
    tools = []
    try:
        first = json.loads((agent / 'first_request.json').read_text())
        if not isinstance(first, dict) or not first:
            raise ValueError
        tools = snapshot_tools(first)
    except (OSError, ValueError):
        problems.append('no first request snapshot')
    # Providers may return thinking without readable text; report it rather than calling it an error.
    reasoning = [len(s['text']) for s in steps if s['kind'] == 'reasoning']
    result = Path(trial) / 'result.json'
    graded = json.loads(result.read_text()) if result.is_file() else {}
    return {'agent': harness, 'task': graded.get('task_name'),
            'reward': ((graded.get('verifier_result') or {}).get('rewards') or {}).get('reward'),
            'exception': (graded.get('exception_info') or {}).get('exception_type'),
            'exit_code': provenance.get('exit_code'), 'outcome': outcome, 'totals': totals,
            'tool_calls': sum(calls.values()),
            **origin_counts(s['origin'] for s in steps if s['kind'] == 'tool_call'),
            'tool_errors': sum(s['is_error'] is True for s in results), 'tool_result_counts': counts,
            'snapshot_tools': tools,
            'argument_bytes': sum(compact_bytes(s['arguments']) for s in steps
                                  if s['kind'] == 'tool_call' and s['arguments'] is not None),
            'text_chars': sum(len(s['text']) for s in steps if s['kind'] == 'text'),
            'reasoning_blocks': len(reasoning), 'reasoning_chars': sum(reasoning),
            'problems': problems, 'steps': steps}


def markdown(trace):
    lines = [f"# {trace['agent']}: {trace['task']}", '',
             f"reward {trace['reward']}, exit {trace['exit_code']}, exception {trace['exception']}, "
             f"totals {json.dumps(trace['totals'])}, tool errors {trace['tool_errors']}, "
             f"readable reasoning {trace['reasoning_chars']} chars", '',
             f"Recorded arguments {trace['argument_bytes']} JSON bytes, assistant text {trace['text_chars']} chars",
             'First snapshot tools (JSON bytes, not tokens): ' + ', '.join(
                 f"{row['name']} {row['bytes']}" + (' deferred' if row['deferred'] else '')
                 for row in trace['snapshot_tools']), '',
             f"Tool calls: {trace.get('tool_calls', 'unknown')} total, "
             + ', '.join(f"{label} {value if value is not None else 'unknown'}"
                         for label, value in [('model', trace.get('model_tool_calls')),
                                              ('automatic', trace.get('automatic_tool_calls'))]), '',
             'Tool results: ' + ', '.join(f'{k} {v}' for k, v in trace['tool_result_counts'].items()), '',
             'Reasoning is the provider\'s summary, not the full hidden reasoning.', '',
             'Log gaps: ' + ('; '.join(trace['problems']) or 'none'), '']
    current = None
    for step in trace['steps']:
        if step['request'] != current:
            current = step['request']
            lines += [f'## Request {current}', '']
        kind = step['kind']
        if kind == 'usage':
            fields = {k: v for k, v in step.items() if k not in ('kind', 'request')}
            lines += [f'- usage: {json.dumps(fields)}', '']
            continue
        title, body = kind, step.get('text')
        if kind == 'tool_call':
            title, body = f"tool_call {step['name']}", json.dumps(step['arguments'], indent=2, ensure_ascii=False)
            title += f" ({step.get('origin', 'unknown')})"
        elif kind == 'tool_result':
            title = f"tool_result {step['name']}{' ERROR' if step.get('is_error') else ''} ({step['result_kind']})"
            title += f" ({step.get('origin', 'unknown')})"
        elif kind == 'result_review':
            title = f"result_review {step['status']} (separate request, {json.dumps(step['usage'])})"
            body = '\n\n'.join(filter(None, (step['reasoning'], step['text'], json.dumps(step['detail']),
                                             *(f"[{m['role']}] {plain(m['content'])}" for m in step['messages']))))
        body = body or ''
        fence = '```'
        while fence in body:
            fence += '`'
        lines += [f'### {title}', '', fence, body, fence, '']
    lines += ['## Outcome', '', '```json', json.dumps(trace['outcome'], indent=2, sort_keys=True), '```', '']
    return '\n'.join(lines)


def write(trial):
    trace = build(trial)
    agent = Path(trial) / 'agent'
    (agent / 'trace.json').write_text(json.dumps(trace, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    (agent / 'trace.md').write_text(markdown(trace), encoding='utf-8')
    return trace


def main(argv):
    if not argv:
        raise SystemExit(__doc__)
    failed = False
    for trial in argv:
        trace = write(trial)
        failed |= bool(trace['problems'])
        print(f"{trace['agent']} {trace['task']}: reward {trace['reward']}, {trace['totals']}, "
              f"{trace['reasoning_blocks']} reasoning blocks, gaps: {trace['problems'] or 'none'}")
    return int(failed)


if __name__ == '__main__':
    sys.exit(main(sys.argv[1:]))
