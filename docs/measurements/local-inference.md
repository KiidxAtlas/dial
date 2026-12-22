# Local inference baseline — 2026-12-20

One macOS arm64 host (48 GB), running services, synthetic inputs only. These are component measurements, not a recommendation to change defaults.

## Process boundary

Matched loopback listeners to parent processes with `lsof -nP -iTCP -sTCP:LISTEN` and `ps -axo pid,ppid,rss,comm`. Checked `/v1/models`, then sent a single synthetic text input to `/v1/embeddings` on each server. Current physical footprint from `vmmap -summary PID` (M as reported, sampled sequentially before benchmarking):

| Server | Dial parents | Physical footprint per process | Embedding probe |
| --- | ---: | --- | --- |
| MLX, same EmbeddingGemma 300M 8-bit ID | 3 distinct | 785.1M, 945.8M, 782.7M | All returned 768 dimensions |
| llama.cpp, d1-Omni-2B Q8 | 1 | 494.6M | HTTP 501 on the current decision server |

The MLX catalogs also listed Whisper as not loaded. The 501 says nothing about other launch modes or retrieval quality. Footprint is not weight size, total GPU use, or reclaimable memory. The sample does not establish which feature triggered each load.

- `dial-storage/src/storage/memory_backend/semantic/local_embedding.rs` shares workers for memory and code search by Python, model and artifact stamp. Its static weak-reference map is process-local. `dial-tools/src/tools/vision/embedding.rs` has a separate image embedding launch path.
- `dial-llm/src/llm/provider.rs` passes a provider's server slot to `server::ensure_profile_tracked`; compatibility includes adapter, steering, runtime and context. Equal model names alone are not sufficient for sharing.
- `dial-llm/src/llm/decision/runtime.rs` owns managed Omni startup separately. See [role consumers and fallbacks](../model-routing.md) for logical assignments; assignment does not imply residency.

## Reproduce

Use existing local servers. No user memories are required. With Omni on port 8080:

```sh
cargo test --locked -p dial-agent --lib decision_strategy_benchmark -- --ignored --nocapture
```

For lexical only, omit both environment variables below. For hybrid, set `PORT` and `MODEL` to the local OpenAI-compatible embedding server's port and loaded model ID:

```sh
DIAL_BENCH_EMBED_PORT="$PORT" DIAL_BENCH_EMBED_MODEL="$MODEL" \
  cargo test --offline --locked -p dial-storage --lib synthetic_retrieval -- --ignored --nocapture
```

## Results

Omni matched 16/18 strategy labels versus 13/18 for test-only keyword rules and 3/18 for always choosing focused. Both misses were history requests (identify a commit, bisect a slowdown). The initial batch took 636 ms and its repeat 15 ms with the judgment cache available. No server startup included. The repeat is not an independent sample. The benchmark requires all answers and accuracy above the constant baseline, not superiority to the keyword rules.

Memory recall used 12 facts, one relevant fact per query. Recall@5 counts queries with that fact in the first five; mean reciprocal rank (MRR) uses the returned ranking, scoring a missing fact zero. Hybrid combines lexical and vector scores, not vectors alone. Hybrid indexing took 276 ms separately.

| Mode | Query type | Recall@5 | MRR | Batch time |
| --- | --- | ---: | ---: | ---: |
| Lexical | Exact | 12/12 | 1.0000 | 1.8 ms |
| Hybrid | Exact | 12/12 | 1.0000 | 75.6 ms |
| Lexical | Paraphrase | 5/12 | 0.3333 | 2.3 ms |
| Hybrid | Paraphrase | 12/12 | 0.7500 | 75.7 ms |

## Follow-up checks

After refining the history rubric, the same Omni service scored 18/18 on the original prompts (1.44 s uncached batch) and 7/8 on a separate history contrast set (372 ms; keyword rules 2/8). It still chose history for a request to explain `git bisect` without inspecting a project. These are classification scores, not evidence of faster or more successful coding.

With `DIAL_TEST_MLX_MODEL` and `DIAL_TEST_MLX_PYTHON` pointing to installed local weights and their interpreter, run `HF_HUB_OFFLINE=1 cargo test --offline --locked -p dial-storage --lib live_shared_embedding -- --ignored --nocapture` on Apple Silicon. One disposable owner embedded two texts in 1.83 s including startup. Two concurrent client processes returned identical 768-dimensional vectors in 13 and 24 ms without launching their own servers. The socket disappeared on owner release. These timings compare cold and warm requests, not isolated and shared throughput. Total memory savings remain unmeasured.

For a paired investigation with advice off/on see the [benchmark instructions](../../examples/benchmarks/README.md). Run `python3 examples/benchmarks/helper_quality.py` with Python 3.11+ and a single loaded LM Studio chat model to check synthetic helper outputs. No chat model was loaded for these comparisons; the Omni decision server returned HTTP 501 on `/v1/chat/completions`. Neither end-to-end advice benefits nor helper quality have been established.
