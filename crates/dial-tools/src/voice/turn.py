"""CPU-only Silero v6 + Smart Turn v3.2. Input: up to 8 s of mono 16 kHz f32le."""
import base64
from functools import cache
import json
from pathlib import Path
import sys
import numpy as np
import onnxruntime as ort


@cache
def session(root, name):
    options = ort.SessionOptions()
    options.intra_op_num_threads = options.inter_op_num_threads = 1
    return ort.InferenceSession(str(root / (name + '.onnx')), options,
                                providers=['CPUExecutionProvider'])


def speech(vad, audio):
    # Silero's streaming contract: 64 samples of context and recurrent state.
    state = np.zeros((2, 1, 128), np.float32)
    samples = np.pad(audio, (64, -len(audio) % 512))
    run = 0
    for pos in range(0, len(audio), 512):
        prob, state = vad.run(None, {'input': samples[None, pos:pos+576],
                                    'state': state, 'sr': np.array(16000, np.int64)})
        run = run + 1 if prob.item() >= 0.5 else 0
        if run >= 3:
            return True
    return False


def features(audio):
    # WhisperFeatureExtractor(chunk_length=8, do_normalize=True), left padded.
    x = np.pad(audio, (128000-len(audio), 0))
    x = (x - x.mean()) / np.sqrt(x.var() + 1e-7)
    frames = np.lib.stride_tricks.sliding_window_view(np.pad(x, 200, 'reflect'), 400)[::160][:-1]
    power = abs(np.fft.rfft(frames * np.hanning(401)[:-1])) ** 2
    # Area-normalized Slaney triangular mel filters, 80 channels from 0 to 8 kHz.
    step = np.log(6.4) / 27
    mel = np.linspace(0, 15 + np.log(8) / step, 82)
    hz = np.where(mel < 15, mel * 1000 / 15, 1000 * np.exp((mel-15)*step))
    slopes = (np.arange(201)[:, None]*40 - hz[:-1]) / np.diff(hz)
    filters = np.maximum(0, np.minimum(slopes[:, :-1], 1-slopes[:, 1:]))
    filters *= 2 / (hz[2:] - hz[:-2])
    log = np.log10(np.maximum(1e-10, np.einsum('fm,tf->mt', filters, power)))
    return ((np.maximum(log, log.max()-8) + 4) / 4)[None].astype(np.float32)


def score(root, audio):
    if not np.isfinite(audio).all():
        raise ValueError('invalid samples')
    if not speech(session(root, 'vad'), audio):
        return None
    # A soft continuation can be tens of dB below the opening words. Limit
    # gain and only adjust the classifier copy, never VAD or provider audio.
    tail = audio[-16000:]
    gain = min(8, np.max(np.abs(audio)) / max(0.01, np.max(np.abs(tail))))
    if gain >= 2:
        audio = audio.copy()
        audio[-16000:] *= gain
    model = session(root, 'turn')
    def predict(samples):
        return model.run(None, {'input_features': features(samples)})[0].item()

    probability = predict(audio)
    # Marginal offsets are sensitive to frame alignment. Check a second
    # fixed crop of this snapshot, never retry on additional wall-clock silence.
    if 0.2 < probability <= 0.5:
        active = np.flatnonzero(np.abs(audio) > 0.005)
        if active.size:
            tail = audio[:active[-1] + 1]
            return predict(np.pad(tail, (0, 3200))[-128000:])
    return probability


@cache
def text_tokenizer(root):
    from tokenizers import Tokenizer
    tokenizer = Tokenizer.from_file(str(root / 'tokenizer.json'))
    tokenizer.enable_truncation(max_length=512, direction='left')
    return tokenizer


def transcript_score(root, text):
    # Normalize provider casing, apostrophes and inferred terminal punctuation.
    normalized = text.strip().lower().replace("'", '’').rstrip('.?!…。，！？')
    # A completed earlier sentence should neither mask nor veto the last one.
    import re
    normalized = re.split(r'[.!?。！？]+\s+', normalized)[-1]
    if not normalized:
        return 0.0
    encoded = text_tokenizer(root).encode(normalized)
    logits = session(root, 'text').run(None, {
        'input_ids': np.array([encoded.ids], dtype=np.int64),
        'attention_mask': np.array([encoded.attention_mask], dtype=np.int64),
    })[0][0]
    probabilities = np.exp(logits - logits.max())
    return float(probabilities[1] / probabilities.sum())


def respond(root, line):
    request = json.loads(line)
    if 'audio' in request:
        data = base64.b64decode(request['audio'], validate=True)
        result = score(root, np.frombuffer(data, dtype='<f4'))
    else:
        result = transcript_score(root, request['text'])
    return json.dumps({'id': request['id'], 'result': 'noise' if result is None else result},
                      allow_nan=False)


if __name__ == '__main__':
    root = Path(sys.argv[1])
    # Load while capture starts. Only weights and tokenizer survive a request;
    # recurrent state is initialized by speech() for each independent snapshot.
    for name in ('vad', 'turn', 'text'):
        session(root, name)
    text_tokenizer(root)
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            break
        print(respond(root, line), flush=True)
        del line
