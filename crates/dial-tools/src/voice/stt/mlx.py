"""One offline MLX Whisper model per open listener, independent PCM snapshots."""
import base64
import contextlib
import json
import sys

# Libraries can print progress or language detection. Reserve stdout for JSON.
protocol = sys.stdout
with contextlib.redirect_stdout(sys.stderr):
    import mlx.core as mx
    import numpy as np
    from mlx_whisper.transcribe import ModelHolder, transcribe

    model, language, hints = sys.argv[1:]
    snapshot = b''
    ModelHolder.get_model(model, mx.float16)

    def decode(line):
        global snapshot
        request = json.loads(line)
        prefix = request['prefix']
        if prefix and prefix * 4 != len(snapshot):
            raise ValueError('stale audio prefix')
        pcm = base64.b64decode(request['pcm'], validate=True)
        if prefix:
            pcm = snapshot + pcm
        snapshot = pcm if request['preview'] else b''
        prompt = ' '.join(filter(None, (hints, request['glossary'])))
        audio = np.frombuffer(pcm, dtype='<f4')
        if not np.isfinite(audio).all():
            raise ValueError('invalid samples')
        result = transcribe(audio, path_or_hf_repo=model, verbose=None, best_of=5,
                            initial_prompt=prompt or None,
                            language=None if language == 'auto' else language)
        return json.dumps({'id': request['id'], 'result': result['text']})

    while line := sys.stdin.buffer.readline():
        print(decode(line), file=protocol, flush=True)
        del line
