#!/usr/bin/env python3
"""Report elapsed and unweighted runner minutes for completed CI attempts (requires gh)."""
import json
import subprocess
import sys
from datetime import datetime


def api(endpoint):
    return json.loads(subprocess.check_output(['gh', 'api', 'repos/{owner}/{repo}/' + endpoint]))


def stamp(value):
    return datetime.fromisoformat(value.replace('Z', '+00:00'))


def report(run_id):
    run = api(f'actions/runs/{int(run_id)}')
    if run['status'] != 'completed':
        raise SystemExit(f'{run_id}: still {run["status"]}; no final timing yet')
    attempt = run['run_attempt']
    # A rerun's creation time belongs to the first attempt, not the latest one.
    start = stamp(run['created_at'] if attempt == 1 else run['run_started_at'])
    jobs = []
    while True:
        page = api(f'actions/runs/{run_id}/attempts/{attempt}/jobs?per_page=100&page={len(jobs)//100+1}')
        jobs.extend(page['jobs'])
        if len(page['jobs']) < 100:
            break
    ran = [j for j in jobs if j['conclusion'] != 'skipped' and j['started_at'] and j['completed_at']]
    failures = [stamp(s['completed_at']) for j in ran for s in j['steps']
                if s['conclusion'] == 'failure' and s['completed_at']]
    failures.extend(stamp(j['completed_at']) for j in ran if j['conclusion'] == 'failure')
    elapsed = (stamp(run['updated_at']) - start).total_seconds()/60
    minutes = sum((stamp(j['completed_at']) - stamp(j['started_at'])).total_seconds()/60 for j in ran)
    first = f'{(min(failures)-start).total_seconds()/60:.1f}' if failures else '—'
    print(f'{run_id}/{attempt}\t{run["head_sha"][:12]}\t{run["conclusion"]}\t{first}\t{elapsed:.1f}\t{minutes:.1f}')


if __name__ == '__main__':
    if not sys.argv[1:]:
        raise SystemExit('usage: python3 scripts/ci-timings.py RUN_ID [RUN_ID ...]')
    print('run/attempt\tcommit\tresult\tfirst red (min)\twall (min)\trunner (min)')
    for run_id in sys.argv[1:]:
        report(run_id)
