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

    model, language = sys.argv[1:]
    ModelHolder.get_model(model, mx.float16)

    def decode(line):
        request = json.loads(line)
        pcm = base64.b64decode(request['pcm'], validate=True)
        audio = np.frombuffer(pcm, dtype='<f4')
        if not np.isfinite(audio).all():
            raise ValueError('invalid samples')
        result = transcribe(audio, path_or_hf_repo=model, verbose=None, best_of=5,
                            language=None if language == 'auto' else language)
        return json.dumps({'id': request['id'], 'result': result['text']})

    while line := sys.stdin.buffer.readline():
        print(decode(line), file=protocol, flush=True)
        del line
