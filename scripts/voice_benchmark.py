"""Offline synthetic voice regression suite. See docs/voice-benchmark.md."""
import argparse
from array import array
import hashlib
import json
import math
from pathlib import Path
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
import wave

RATE = 16000
COUNTS = dict(normal=200, quiet=150, short=150, developer=200, noise=150,
              hesitation=100, interruption=100, echo=100)
ACTIONS = 'open check review explain update compare copy inspect rebuild format'.split()
OBJECTS = ('report summary example project settings library workspace editor terminal directory '
           'package helper configuration application service database server session document module').split()
TERMS = ('GitHub Git Rust Cargo Python TypeScript JavaScript JSON YAML TOML SQL API CLI HTTP '
         'WebSocket Docker Kubernetes SQLite PostgreSQL Linux').split()
SHORT = 'yes no stop cancel wait continue send retry back next help pause resume go done'.split()


def cases(limit):
    for group, count in COUNTS.items():
        for i in range(min(count, limit)):
            obj = TERMS if group == 'developer' else OBJECTS
            phrase = f'{ACTIONS[i % 10]} the {obj[(i // 10 + i) % 20]}'
            if group == 'short':
                phrase = SHORT[i % len(SHORT)]
            elif group == 'echo' or (group == 'noise' and i % 2 == 0):
                phrase = ''
            yield group, i, phrase


def pcm(samples):
    data = array('h', samples)
    if sys.byteorder == 'big':
        data.byteswap()
    return data


def synthesize(program, text, speed, path):
    path.unlink(missing_ok=True)
    if Path(program).stem == 'say':
        cmd = [program, '--file-format=WAVE', '--data-format=LEI16@16000', '-o', path]
        cmd += ['-r', str(speed), text]
    else:
        cmd = [program, '-w', path, '-s', str(speed), text]
    subprocess.run(cmd, check=True, timeout=30)
    with wave.open(str(path), 'rb') as wav:
        if (wav.getnchannels(), wav.getsampwidth()) != (1, 2):
            raise ValueError('expected mono 16-bit speech')
        step = wav.getframerate() / RATE
        samples = pcm(wav.readframes(wav.getnframes()))
    peak = max(map(abs, samples), default=0)
    if not peak:
        raise ValueError('speech synthesizer returned silence')
    # Trim synthesizer padding so endpoint references follow the last spoken sample.
    first = next(i for i, x in enumerate(samples) if abs(x) > peak * .01)
    end = len(samples) - next(i for i, x in enumerate(reversed(samples)) if abs(x) > peak * .01)
    return [samples[first + int(j * step)] / peak for j in range(int((end - first) / step))]


def render(group, i, text, speak):
    rng = random.Random(f'{group}-{i}')
    speed = 130 + (i * 7 % 91)
    start = 300
    signal = []
    if group == 'hesitation':
        verb, rest = text.split(' ', 1)
        signal = speak(verb, speed) + [0] * (16 * (400 + i * 10)) + speak(rest, speed)
    elif text:
        signal = speak(text, speed)
    playback = []
    if group in ('interruption', 'echo'):
        playback = speak(f'I finished checking the {OBJECTS[i % 20]} for you', 165)
        start = 550 + i * 5
    end = start * 16 + len(signal)
    track = [0.] * (max(end, len(playback) + 8000, RATE) + RATE)
    if group == 'noise':
        for j in range(len(track)):
            track[j] = rng.uniform(-1, 1) * (.01 + (i % 15) * .004)
    for j, sample in enumerate(playback):
        track[j + 3200] += sample * .20
        track[j + 3200 + 16 * (70 + i)] += sample * .08
    gain = .004 + i * .0002 if group == 'quiet' else .60
    for j, sample in enumerate(signal):
        track[start * 16 + j] += sample * gain
    return pcm(round(x * 32767) for x in track), (math.ceil(end / 16) if text else None)


def generate(directory, program, limit):
    directory.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory() as tmp, (directory / 'cases.jsonl').open('x') as out:
        def speak(text, speed):
            return synthesize(program, text, speed, Path(tmp) / 'speech.wav')

        for group, i, text in cases(limit):
            key = f'{group}-{i:03}'
            path = directory / (key + '.wav')
            samples, end = render(group, i, text, speak)
            with wave.open(str(path), 'wb') as wav:
                wav.setparams((1, 2, RATE, 0, 'NONE', 'not compressed'))
                wav.writeframes(samples.tobytes())
            row = dict(id=key, group=group, text=text, speech_end_ms=end,
                       sha256=hashlib.sha256(path.read_bytes()).hexdigest())
            print(json.dumps(row), file=out)


def read_rows(path):
    rows = {}
    with path.open(encoding='utf8') as src:
        for line in src:
            row = json.loads(line)
            if row['id'] in rows:
                raise ValueError(f'duplicate id in {path}')
            rows[row['id']] = row
    return rows


def recognize(directory, corpus, model, output):
    with output.open('x', encoding='utf8') as out:
        for key, case in corpus.items():
            path = directory / (key + '.wav')
            if hashlib.sha256(path.read_bytes()).hexdigest() != case['sha256']:
                raise ValueError(f'{key}: WAV changed')
            start = time.monotonic()
            result = subprocess.run(['whisper-cli', '-m', model, '-f', path, '-l', 'en', '-nt', '-np'],
                                    check=True, timeout=120, capture_output=True, encoding='utf8')
            elapsed = round((time.monotonic() - start) * 1000, 2)
            text = result.stdout.strip()
            if not text and result.stderr:
                raise ValueError(f'{key}: whisper-cli emitted diagnostics without a transcript')
            # Like stt::clean_transcript, ignore a standalone sound marker.
            if re.fullmatch(r'\[[^\[(]*\]|\([^\[(]*\)', text) or not words(text):
                text = ''
            row = dict(id=key, sha256=case['sha256'], texts=[text] if text else [], elapsed_ms=elapsed)
            print(json.dumps(row), file=out, flush=True)


def words(text):
    return re.findall(r'\w+', text.casefold())


def distance(reference, hypothesis):
    costs = list(range(len(hypothesis) + 1))
    for word in reference:
        row = [costs[0] + 1]
        for j, other in enumerate(hypothesis):
            row.append(min(row[-1] + 1, costs[j + 1] + 1, costs[j] + (word != other)))
        costs = row
    return costs[-1]


def ratio(num, den):
    return round(num / den, 6) if den else None


def milliseconds(value):
    if type(value) not in (int, float) or not math.isfinite(value) or value < 0:
        raise ValueError('expected nonnegative finite milliseconds')
    return value


def metrics(rows):
    positives = missed = false = premature = duplicates = edits = total = endpoints = 0
    durations = []
    for case, obs in rows:
        if obs['sha256'] != case['sha256']:
            raise ValueError(f"{case['id']}: observations from different audio")
        if not isinstance(obs['texts'], list):
            raise ValueError('expected texts array')
        outputs = [tuple(words(t)) for t in obs['texts']]
        if not all(outputs):
            raise ValueError('use [] for no transcript')
        if 'elapsed_ms' in obs:
            durations.append(milliseconds(obs['elapsed_ms']))
        ref = words(case['text'])
        if not ref:
            false += bool(outputs)
            continue
        positives += 1
        missed += not outputs
        total += len(ref)
        edits += distance(ref, [w for output in outputs for w in output])
        if 'end_ms' in obs:
            if not isinstance(obs['end_ms'], list) or len(obs['end_ms']) != len(outputs):
                raise ValueError('expected one endpoint per output')
            endpoints += 1
            ends = [milliseconds(t) for t in obs['end_ms']]
            premature += any(t < case['speech_end_ms'] for t in ends)
            duplicates += len(set(outputs)) < len(outputs)
    durations.sort()
    return dict(cases=len(rows), speech=positives, wer=ratio(edits, total),
                missed=ratio(missed, positives), false=ratio(false, len(rows) - positives),
                endpoint_cases=endpoints, premature=ratio(premature, endpoints),
                duplicate=ratio(duplicates, endpoints), timed=len(durations),
                p95_ms=durations[math.ceil(.95 * len(durations)) - 1] if durations else None)


def report(corpus, observations):
    if not corpus or corpus.keys() != observations.keys():
        raise ValueError('need one observation per corpus case')
    rows = [(case, observations[key]) for key, case in corpus.items()]
    result = {'all': metrics(rows)}
    for group in COUNTS:
        subset = [row for row in rows if row[0]['group'] == group]
        if subset:
            result[group] = metrics(subset)
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('action', choices=['generate', 'run', 'score'])
    parser.add_argument('directory', type=Path)
    parser.add_argument('--tts', choices=['say', 'espeak-ng', 'espeak'])
    parser.add_argument('--limit', type=int, default=200, help='maximum cases per group')
    parser.add_argument('--model', type=Path, help='installed whisper.cpp model file')
    parser.add_argument('--results', type=Path, help='observations JSONL')
    args = parser.parse_args()
    if args.action == 'generate':
        engine = args.tts or next((p for p in ['espeak-ng', 'espeak', 'say'] if shutil.which(p)), None)
        if not engine or not shutil.which(engine) or args.limit < 1:
            parser.error('need installed TTS and a positive limit')
        generate(args.directory, engine, args.limit)
        return
    if not args.results:
        parser.error('--results required')
    corpus = read_rows(args.directory / 'cases.jsonl')
    if args.action == 'run':
        if not args.model or not args.model.is_file() or not shutil.which('whisper-cli'):
            parser.error('need whisper-cli and local --model')
        recognize(args.directory, corpus, args.model, args.results)
    print(json.dumps(report(corpus, read_rows(args.results)), indent=2))


if __name__ == '__main__':
    main()
