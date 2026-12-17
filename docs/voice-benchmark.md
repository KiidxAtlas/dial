# Offline voice regression benchmark

Use Python 3.9+ and an installed `espeak-ng`, `espeak` or macOS `say` English voice. Nothing is installed or downloaded. The suite uses only generated audio, not the microphone, session data or workspace vocabulary. Use a new directory outside the checkout; full generation takes thousands of local synthesis calls and roughly 150 MB. Try `--limit 2` first (two clips per group).

```sh
python3 scripts/voice_benchmark_test.py
python3 scripts/voice_benchmark.py generate ../voice-clips
python3 scripts/voice_benchmark.py run ../voice-clips --model /path/to/ggml-model.bin --results ../baseline.jsonl
python3 scripts/voice_benchmark.py score ../voice-clips --results ../baseline.jsonl
```

`generate` writes 16 kHz mono PCM WAVs and `cases.jsonl`. The fixed English cases vary phrase, speaking rate and signal conditions. They comprise 200 normal requests, 150 attenuated requests, 150 one-word replies, 200 developer terms in context, 150 seeded noise clips (75 with speech), 100 requests with a 400–1390 ms internal pause, 100 requests over synthetic assistant playback and 100 playback-only echo negatives. This is a stress test, **not** evidence of accuracy on human voices, acoustic echo cancellation or hardware reliability. Pin the same synthesis program (`--tts say` or `--tts espeak-ng`), version and default voice for regeneration. Reuse the same generated directory for comparisons; OS voices can differ. Generation and recognition refuse to overwrite existing outputs. After a failure, use fresh output paths.

`run` uses the installed `whisper-cli` on each entire WAV with Dial's English whisper.cpp command flags (no developer hints), saves observations and prints a JSON summary. It does **not** invoke the Dial app: the microphone RPC has no file input. No VAD, streaming, prompt submission or real playback is exercised. A separate CLI process loads the model for every clip; p95 is elapsed process time in milliseconds, not interactive latency. Repeat with another `--results` path after changing the model or recognizer. Compare the overall and group summaries side by side, keeping machine and model settings fixed unless deliberately testing them. `score` reproduces the report without a model.

For independently measured endpoint behavior, `score` also accepts one JSON object per line per case. Copy `id` and `sha256` from the manifest for the actual WAV tested. Supply `texts` in final submission order (`[]` if none), optionally `elapsed_ms` and `end_ms` (one endpoint timestamp from clip start per submission; `[]` for measured misses). Do not include partial hypotheses or estimate endpoints from word counts.

```json
{"id":"normal-000","sha256":"<WAV SHA-256>","texts":["Open the report."],"end_ms":[1650],"elapsed_ms":302}
```

- `wer` is total word edits divided by reference words across speech cases. Case and punctuation are ignored; submissions are concatenated. Repetitions may push WER above 1.
- `missed` counts speech clips with no output; `false` counts negative clips with any output. These are transcript rates, not detector triggers.
- Among speech cases with `end_ms`, `premature` counts clips with a submission before the synthesized speech ends; `duplicate` counts clips with repeated normalized submissions. `endpoint_cases` and `timed` show measurement coverage. Unavailable rates and timings are `null`, not passing zeros. The built-in whole-file runner cannot measure endpoint or duplicate behavior.
