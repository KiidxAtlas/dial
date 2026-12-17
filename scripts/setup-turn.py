"""Explicit, per-user installation. Never run during capture."""
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
import urllib.request

root = Path(os.environ.get('DIAL_HOME') or Path.home() / '.dial') / 'voice' / 'turn-v3.2'
root.mkdir(mode=0o700, parents=True, exist_ok=True)
namo = 'https://huggingface.co/videosdk-live/Namo-Turn-Detector-v1-Multilingual/resolve/59245aac1f0a0f170277ebecc32ddaea418083b4/'
for name, url, digest in [
    ('turn', 'https://huggingface.co/pipecat-ai/smart-turn-v3/resolve/f766f81d3cfdf7737ac64aad813d91bbfd56bf93/smart-turn-v3.2-cpu.onnx',
     '2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f'),
    ('vad', 'https://raw.githubusercontent.com/snakers4/silero-vad/v6.2/src/silero_vad/data/silero_vad.onnx',
     '1a153a22f4509e292a94e67d6f9b85e8deb25b4988682b7e174c65279d8788e3'),
    ('text', namo + 'model_quant.onnx', '67be31dac7c49abd43a277a105222c9031a0e22ac37f0e22dab395f68b318fc9'),
    ('tokenizer', namo + 'tokenizer.json', 'b7cc6d8599efc7f57ee2fe874a7e29b82038c5dfd03a442652c2afea13fe41e5'),
]:
    path = root / (name + ('.json' if name == 'tokenizer' else '.onnx'))
    if path.exists():
        with path.open('rb') as existing:
            checksum = hashlib.sha256()
            while chunk := existing.read(1024 * 1024):
                checksum.update(chunk)
            if checksum.hexdigest() == digest:
                continue
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        staged = Path(tmp) / name
        sha = hashlib.sha256()
        with urllib.request.urlopen(url, timeout=90) as response, staged.open('wb') as out:
            while chunk := response.read(1024 * 1024):
                sha.update(chunk)
                out.write(chunk)
        if sha.hexdigest() != digest:
            raise ValueError('Unexpected model digest: ' + name)
        staged.replace(path)

venv = root / 'runtime'
python = venv / ('Scripts/python.exe' if os.name == 'nt' else 'bin/python')
if not python.exists():
    subprocess.run(['uv', 'venv', '--python', '3.12', str(venv)], check=True)
subprocess.run(['uv', 'pip', 'install', '--python', str(python), 'numpy==2.2.6', 'onnxruntime==1.22.1', 'tokenizers==0.22.1'], check=True)
subprocess.run([str(python), '-I', '-c', 'import numpy, onnxruntime, tokenizers'], check=True)
