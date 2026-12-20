"""Stream diagnostics for the retained five-task Dial Harbor adapter, not a raw transcript."""
import itertools
import json
import math
import re
import shlex
import time

from cross_agent import REDACTED, parse_dial_json, redact
from dial_harbor import ENV, MODEL, DialAgent as SiteAgent

MAX_EXCERPT = 2048
MAX_EXCERPTS = 128
# Drop entire suspect messages, including quoted JSON values and multiline credentials.
SENSITIVE = re.compile(
    r"(?i)authorization|bearer\s|cookie|password|passwd|secret|credential|private[ _-]key|"
    r"api[ _-]?key|(?:refresh|access|auth|session)[ _-]?token|token[\"']?\s*[:=]|"
    r"://[^/\s]+@|[\w+/-]{40,}|<\s*(?:think|reasoning)\b"
)
ARGUMENT_FIELDS = {'action', 'path', 'paths', 'command', 'content', 'input', 'pattern', 'query',
                   'files', 'verify', 'acceptance', 'check', 'check_paths', 'cwd', 'background'}
ERROR_CLASSES = ('effects_unknown', 'bad_args', 'unknown_tool', 'call_refused', 'resource_exhausted',
                 'edit_source_changed', 'edit_target_not_found', 'edit_refused', 'check_failed',
                 'verify_refused', 'integration', 'not_started', 'capture_incomplete', 'signalled',
                 'command_not_found', 'not_executable', 'nonzero_exit', 'tool_error',
                 'read_fetch_required', 'sqlite_wal_guard', 'blocked', 'skipped', 'timeout', 'aborted')


def excerpt(text):
    # Redact after joining deltas, before clipping (either boundary can split a credential).
    if SENSITIVE.search(text) or redact(text) != text:
        return REDACTED
    return text if len(text) <= MAX_EXCERPT else text[:MAX_EXCERPT - 1] + '…'


def counters(mapping, depth=0):
    result = {}
    for key, value in mapping.items():
        if not re.fullmatch('[a-z][a-z0-9_]{0,63}', key) or excerpt(key) != key:
            continue
        if type(value) in (int, float) and math.isfinite(value):
            result[key] = value
        elif depth and isinstance(value, dict):
            result[key] = counters(value, depth - 1)
    return result


def tool_name(name):
    if isinstance(name, str) and re.fullmatch('[a-z][a-z0-9_.]{0,47}', name) and excerpt(name) == name:
        return name
    return 'unknown'


def dispatch_errors(trace):
    # Dispatch ordinals do not index the UI's tool_calls (e.g. nested calls and skipped tools).
    errors = []
    for call in trace['calls']:
        if call.get('outcome') != 'error':
            continue
        error = {'tool': tool_name(call.get('tool'))}
        if type(call.get('ordinal')) is int:
            error['ordinal'] = call['ordinal']
        if call.get('error_class') in ERROR_CLASSES:
            error['error_class'] = call['error_class']
        errors.append(error)
    result = {'errors': errors}
    if type(trace.get('calls_omitted')) is int:
        result['calls_omitted'] = trace['calls_omitted']
    return result


def completion_evidence(evidence):
    # Never retain check records, commands, paths, requirement names or claimed deliverables.
    result = {}
    if type(evidence.get('work_completion_accepted')) is bool:
        result['work_completion_accepted'] = evidence['work_completion_accepted']
    if evidence.get('verification_coverage') in ('failed', 'partial_or_stale', 'not_observed',
                                                 'failed_or_unavailable', 'observed_checks_passed'):
        result['verification_coverage'] = evidence['verification_coverage']
    checks = evidence.get('checks') or {}
    counts = ('current_checks', 'passing_checks', 'passing_syntax_only_checks',
              'passing_behavioral_checks', 'stale_checks')
    row = {k: checks[k] for k in counts if type(checks.get(k)) is int}
    if type(checks.get('current_shell_pass')) is bool:
        row['current_shell_pass'] = checks['current_shell_pass']
    if checks.get('current_inspection') in ('input_only', 'saved_output', 'environment', 'browser'):
        row['current_inspection'] = checks['current_inspection']
    reason = checks.get('unattended_evidence_reason')
    if reason in ('not_required', 'shell_check', 'ungrounded_shell_check', 'focused_behavior',
                  'file_bound_eval', 'visual_contract', 'prose_read_back', 'missing_current_check'):
        row['unattended_evidence_reason'] = reason
    if row:
        result['checks'] = row
    return result


def ledger(result):
    # The result also contains text, tool summaries, structured output and sometimes a trace.
    # Keep accounting, never forward that record wholesale.
    usage = result.get('usage') or {}
    total = usage.get('total') or {}
    models = total.get('by_model') or {}
    all_usage = total.get('all') or {}
    accounting = counters(all_usage)
    if all_usage.get('cost_coverage') in ('non_invoice', 'complete', 'partial', 'unknown'):
        accounting['cost_coverage'] = all_usage['cost_coverage']
    if 'observed_cost_usd' in all_usage and all_usage['observed_cost_usd'] is None:
        accounting['observed_cost_usd'] = None
    by_model = {key: counters(models[key], 1) for key in (MODEL, f'anthropic/{MODEL}') if key in models}
    calls = [{'name': tool_name(call.get('name')), 'is_error': call.get('is_error') is True,
              'seconds': counters(call).get('seconds')} for call in result.get('tool_calls') or []]
    efficiency = result.get('efficiency') or {}
    metrics = counters(efficiency)
    for field in ('projection_bytes', 'storage_io', 'inference_latency'):
        if isinstance(efficiency.get(field), dict):
            metrics[field] = counters(efficiency[field], 1)
    projection = efficiency.get('projection_bytes') or {}
    if isinstance(projection.get('prepared_requests'), list):
        requests = []
        for request in projection['prepared_requests']:
            fields = ('system_bytes', 'tool_schema_bytes', 'history_bytes', 'request_tail_bytes',
                      'visible_result_bytes', 'superseded_draft_projections', 'superseded_draft_saved_bytes',
                      'estimated_fixed_tokens', 'estimated_history_tokens', 'estimated_system_tokens',
                      'estimated_tool_schema_tokens', 'estimated_request_tail_tokens')
            row = {k: request[k] for k in fields if type(request.get(k)) is int}
            if request.get('guidance_priority') in ('safety', 'blocker', 'failure', 'repetition',
                                                    'loop', 'review', 'todo', 'pacing'):
                row['guidance_priority'] = request['guidance_priority']
            if request.get('artifact_guidance') in ('artifact_plan', 'check_pending', 'check_passed'):
                row['artifact_guidance'] = request['artifact_guidance']
            if request.get('phase') in ('general', 'investigation', 'editing', 'verification', 'recovery', 'delivery'):
                row['phase'] = request['phase']
            requests.append(row)
        metrics['projection_bytes']['prepared_requests'] = requests
    evidence = completion_evidence(efficiency.get('completion_evidence') or {})
    if evidence:
        metrics['completion_evidence'] = evidence
    trace = result.get('tool_trace')
    outcome = result.get('outcome')
    return {'type': 'result', 'ok': result.get('ok') is True, 'tool_calls': calls,
            **({'dispatch': dispatch_errors(trace)} if isinstance(trace, dict) and isinstance(trace.get('calls'), list) else {}),
            'usage': {**counters(usage), 'total': {'all': accounting, 'by_model': by_model}},
            'efficiency': metrics,
            **({'outcome': outcome} if outcome in ('completed', 'incomplete', 'answered', 'blocked',
                                                   'needs_input', 'interrupted', 'failed') else {}),
            **{k: result[k] for k in ('steps', 'duration_ms') if type(result.get(k)) is int}}


def capture(stdout):
    """Yield only known public observations, in stream order; leave missing usage unknown."""
    text = []
    arguments = {}
    excerpts = 0
    events = (json.loads(line) for line in stdout.split('\n') if line.startswith('{'))
    for event in itertools.chain(events, [{'type': 'end'}]):
        kind = event.get('type')
        if kind == 'text':
            text.append(event['delta'])
            continue
        if kind == 'tool_result':
            # The mutation can succeed even when its attached check fails.
            name, data = event.get('name'), event.get('data')
            if name in ('edit', 'write') and isinstance(data, dict):
                check = data.get(f'post_{name}_verify')
                if isinstance(check, dict) and type(check.get('is_error')) is bool:
                    yield {'type': 'attached_verification', 'name': name, 'is_error': check['is_error']}
            continue
        if kind not in ('tool_arguments', 'tool_call', 'usage', 'cached_usage', 'notice', 'result', 'end'):
            continue
        if text:
            if excerpts < MAX_EXCERPTS:
                yield {'type': 'assistant', 'text': excerpt(''.join(text))}
            elif excerpts == MAX_EXCERPTS:
                yield {'type': 'assistant_limit'}
            excerpts += 1
            text.clear()
        if kind == 'tool_arguments':
            if type(event.get('index')) is int:
                _, chunks = arguments.setdefault(event['index'], (tool_name(event.get('name')), []))
                chunks.append(event['delta'])
            continue
        for index, (name, chunks) in arguments.items():
            raw = ''.join(chunks)
            try:
                obj = json.loads(raw)
            except (ValueError, RecursionError):
                obj = None
            fields = sorted(ARGUMENT_FIELDS.intersection(obj)) if isinstance(obj, dict) else None
            yield {'type': 'tool_arguments', 'name': name, 'index': index,
                   'bytes': len(raw.encode()), 'fields': fields}
        arguments.clear()
        if kind in ('usage', 'cached_usage'):
            counts = counters(event)
            fields = ('prompt_tokens', 'output_tokens', 'seconds') if kind == 'usage' else ('read_tokens', 'write_tokens')
            yield {'type': kind, **{k: counts.get(k) for k in fields}}
        elif kind == 'notice' and event['message'].startswith('Completion deferred:'):
            yield {'type': kind, 'message': excerpt(event['message'])}
        elif kind == 'result':
            yield ledger(event)


class DialAgent(SiteAgent):
    """Keep site setup, version, sandbox, model and scoring; replace its raw log writer."""

    async def run(self, instruction, environment, context):
        cmd = shlex.join(['/usr/local/bin/dial', '-p', '-y', '--sandbox', 'dev', '--provider', 'anthropic',
                          '-m', MODEL, '--smol', MODEL, '--slow', MODEL, '--thinking', 'off', '--effort', 'low',
                          '--output-format', 'stream-json', '--', instruction])
        start = time.monotonic()
        result = await environment.exec(cmd, cwd='/app', user='bench', env=ENV)
        elapsed = time.monotonic() - start
        events = list(capture(result.stdout or ''))
        (self.logs_dir / 'dial.json').write_text(''.join(json.dumps(e) + '\n' for e in events))
        disabled = await environment.exec('grep -rlq "no sandbox is available" /home/bench/.dial/projects',
                                          user='bench', env=ENV)
        if disabled.return_code == 0:
            raise RuntimeError('Dial disabled bash because its sandbox self-test failed; invalid trial')
        final = next((e for e in reversed(events) if e['type'] == 'result'), None)
        if not final or not final['usage']['total']['all'].get('successful_requests'):
            raise RuntimeError('Dial completed no model requests; see private agent logs')
        _, usage = parse_dial_json(json.dumps(final))
        context.metadata = {'elapsed_sec': elapsed, 'exit_code': result.return_code,
                            'requests': usage['requests'] or None,
                            **{k: usage[k] for k in ('usage_complete', 'models', 'tool_calls', 'tool_errors')}}
        if usage['usage_complete'] and final['usage']['total']['all'].get('reported_responses'):
            context.n_input_tokens = usage['input_total']
            context.n_output_tokens = usage['output']
            context.n_cache_tokens = usage['cache_read']
