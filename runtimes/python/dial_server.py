"""Dial's MLX server entry point, embedded by the Rust supervisor.

Preserve malformed tool-parser output as invalid OpenAI tool calls so the Rust agent can
diagnose/retry them. Never synthesize executable arguments for a malformed call.
"""
from collections import deque
import copy
import json
import logging
import math
import os
from pathlib import Path
import re
import time
import uuid


_TRACE_RING_SIZE = 512
_TRACE_TOP_K = 5
_TRACE_MAX_PROMPT_TOKENS = 65536
_TRACE_MAX_GEN_TOKENS = 16384
_DEFAULT_MAX_HESITATION_PIVOTS = 8
_HESITATION_PIVOT_SPACING = 40
_BOUNDARY_SENTENCE_AFTER = 64
_BOUNDARY_FORCE_AFTER = 128
_POST_REDIRECT_EOS_GUARD = 4
_DEFAULT_METAL_CACHE_RELIEF_MB = 512
_HESITATION_PIVOT_RE = re.compile(
    r"\b(?:actually|wait|hmm+|hold on|let me (?:write|draft|re-?read|re-?check|check again|think again|double[- ]check))\b",
    re.IGNORECASE,
)


class _ServerStats:
    """Thread-safe runtime telemetry for /dial/stats (redirects, cache hits, Metal memory)."""
    def __init__(self):
        import threading
        self._lock = threading.Lock()
        self.started_at_ms = int(time.time() * 1000)
        self.requests = 0
        self.prompt_cache_hits = 0
        self.prompt_cache_tokens = 0
        self.redirects = {}
        self.last_redirect = None
        self.cache_clears = 0
        self.horizon_kv = {"enabled": False}

    def record_request(self, prompt_cache_count=0):
        with self._lock:
            self.requests += 1
            cached = int(prompt_cache_count or 0)
            if cached > 0:
                self.prompt_cache_hits += 1
                self.prompt_cache_tokens += cached

    def record_redirect(self, event):
        with self._lock:
            reason = event.get("reason") or "unknown"
            self.redirects[reason] = self.redirects.get(reason, 0) + 1
            self.last_redirect = dict(event)

    def record_cache_clear(self):
        with self._lock:
            self.cache_clears += 1

    def record_horizon_kv(self, nvme_dir):
        with self._lock:
            self.horizon_kv = {"enabled": True, "nvme_dir": str(nvme_dir)}

    def snapshot(self):
        with self._lock:
            data = {
                "started_at_ms": self.started_at_ms,
                "requests": self.requests,
                "prompt_cache_hits": self.prompt_cache_hits,
                "prompt_cache_hit_rate": round(self.prompt_cache_hits / self.requests, 4) if self.requests else 0.0,
                "prompt_cache_tokens": self.prompt_cache_tokens,
                "redirects": dict(self.redirects),
                "last_redirect": dict(self.last_redirect) if self.last_redirect else None,
                "cache_clears": self.cache_clears,
                "horizon_kv": dict(self.horizon_kv),
            }
        try:
            import mlx.core as mx
            data["metal_memory"] = {
                "active_bytes": int(mx.get_active_memory()),
                "peak_bytes": int(mx.get_peak_memory()),
                "cache_bytes": int(mx.get_cache_memory()),
            }
        except Exception:
            pass
        return data


SERVER_STATS = _ServerStats()


def _maybe_clear_metal_cache():
    """Release unused Metal allocator pool between requests when it exceeds the threshold."""
    raw = os.environ.get("DIAL_METAL_CACHE_RELIEF_MB")
    threshold_mb = _DEFAULT_METAL_CACHE_RELIEF_MB
    if raw is not None:
        try:
            threshold_mb = int(raw)
        except ValueError:
            threshold_mb = _DEFAULT_METAL_CACHE_RELIEF_MB
    if threshold_mb <= 0:
        return False
    try:
        import mlx.core as mx
        if int(mx.get_cache_memory()) >= threshold_mb * 1024 * 1024:
            mx.clear_cache()
            SERVER_STATS.record_cache_clear()
            return True
    except Exception:
        pass
    return False


def _mask_eos_scores(scores, eos_ids):
    """Suppress EOS logits briefly after a forced </think> so the model emits an answer."""
    if scores is None or not eos_ids:
        return scores
    if hasattr(scores, "ndim") and hasattr(scores, "dtype"):
        try:
            import mlx.core as mx
            vocab = int(scores.shape[-1])
            valid = [int(i) for i in eos_ids if 0 <= int(i) < vocab]
            if not valid:
                return scores
            idx = mx.array(valid, dtype=mx.int32)
            masked = scores.astype(mx.float32) + mx.zeros_like(scores, dtype=mx.float32)
            masked[..., idx] = -1e9
            return masked
        except Exception:
            return scores
    if isinstance(scores, list):
        vocab = len(scores)
        out = list(scores)
        for i in eos_ids:
            if 0 <= int(i) < vocab:
                out[int(i)] = -1e9
        return out
    return scores


def _max_hesitation_pivots(limits):
    """Resolve the spaced hesitation-pivot threshold (0 disables boundary closing)."""
    raw = limits.get("max_hesitation_pivots") if isinstance(limits, dict) else None
    if type(raw) is int and raw >= 0:
        return raw
    env = os.environ.get("DIAL_MAX_HESITATION_PIVOTS")
    if env is not None:
        try:
            value = int(env)
            if value >= 0:
                return value
        except ValueError:
            pass
    return _DEFAULT_MAX_HESITATION_PIVOTS


def _score_row(scores):
    """Extract a 1-D float list of log-probabilities from an MLX array or Python sequence."""
    if scores is None:
        return None
    if hasattr(scores, "ndim"):
        row = scores
        while row.ndim > 1:
            row = row[0]
        if hasattr(row, "tolist"):
            values = row.tolist()
        else:
            values = list(row)
    elif isinstance(scores, (list, tuple)):
        values = list(scores)
    else:
        return None
    if not values or not isinstance(values[0], (int, float)):
        return None
    return values


def _choice_metrics(scores, chosen, tokenizer, think_end_id=None, eos_ids=(), top_k=_TRACE_TOP_K):
    """Compute chosen prob, entropy, top-k runners-up, and think_end/eos prob+rank for one step."""
    if scores is None:
        return None
    # Fast vectorized path for MLX arrays (avoids pulling 150k floats to Python).
    if hasattr(scores, "ndim") and hasattr(scores, "dtype"):
        try:
            import mlx.core as mx
            row = scores
            while row.ndim > 1:
                row = row[0]
            row = row.astype(mx.float32)
            lse = mx.logsumexp(row, axis=-1)
            logp = row - lse
            probs = mx.exp(logp)
            entropy = -mx.sum(probs * mx.where(probs > 0, logp, mx.zeros_like(logp)))
            vocab = int(logp.shape[-1])
            k = min(top_k, vocab)
            top_idx = mx.argpartition(-logp, kth=k - 1)[:k]
            top_lp = logp[top_idx]
            chosen_lp = logp[chosen]
            parts = [chosen_lp, entropy, top_idx, top_lp]
            think_lp = think_rank = None
            if think_end_id is not None and 0 <= think_end_id < vocab:
                think_lp = logp[think_end_id]
                think_rank = mx.sum(logp > think_lp) + 1
                parts.extend([think_lp, think_rank])
            eos_best = eos_rank = None
            valid_eos = [i for i in eos_ids if 0 <= i < vocab]
            if valid_eos:
                eos_lp = mx.max(logp[mx.array(valid_eos, dtype=mx.int32)])
                eos_best = eos_lp
                eos_rank = mx.sum(logp > eos_lp) + 1
                parts.extend([eos_best, eos_rank])
            mx.eval(*parts)
            pairs = sorted(zip(top_idx.tolist(), top_lp.tolist()), key=lambda item: -item[1])
            out = {
                "token": int(chosen),
                "text": tokenizer.decode([int(chosen)]) if tokenizer is not None else "",
                "logprob": round(float(chosen_lp.item()), 5),
                "prob": round(math.exp(float(chosen_lp.item())), 6),
                "entropy": round(max(0.0, float(entropy.item())), 5),
                "top": [
                    {
                        "id": int(tid),
                        "text": tokenizer.decode([int(tid)]) if tokenizer is not None else "",
                        "prob": round(math.exp(float(lp)), 6),
                    }
                    for tid, lp in pairs
                ],
            }
            if think_lp is not None:
                tlp = float(think_lp.item())
                out["think_end"] = {"prob": round(math.exp(tlp), 6), "rank": int(think_rank.item())}
            if eos_best is not None:
                elp = float(eos_best.item())
                out["eos"] = {"prob": round(math.exp(elp), 6), "rank": int(eos_rank.item())}
            return out
        except Exception:
            pass
    values = _score_row(scores)
    if values is None:
        return None
    vocab = len(values)
    if not (0 <= chosen < vocab):
        return None
    peak = max(values)
    if not math.isfinite(peak):
        return None
    shifted = [v - peak if math.isfinite(v) else -1e30 for v in values]
    exps = [math.exp(v) for v in shifted]
    total = sum(exps)
    if total <= 0 or not math.isfinite(total):
        return None
    log_total = math.log(total)
    logp = [v - log_total for v in shifted]
    probs = [e / total for e in exps]
    entropy = -sum(p * lp for p, lp in zip(probs, logp) if p > 0)
    ranked = sorted(range(vocab), key=lambda i: -logp[i])[:min(top_k, vocab)]
    out = {
        "token": int(chosen),
        "text": tokenizer.decode([int(chosen)]) if tokenizer is not None else "",
        "logprob": round(logp[chosen], 5),
        "prob": round(probs[chosen], 6),
        "entropy": round(max(0.0, entropy), 5),
        "top": [
            {
                "id": int(tid),
                "text": tokenizer.decode([int(tid)]) if tokenizer is not None else "",
                "prob": round(probs[tid], 6),
            }
            for tid in ranked
        ],
    }
    if think_end_id is not None and 0 <= think_end_id < vocab:
        tlp = logp[think_end_id]
        out["think_end"] = {
            "prob": round(probs[think_end_id], 6),
            "rank": 1 + sum(1 for v in logp if v > tlp),
        }
    valid_eos = [i for i in eos_ids if 0 <= i < vocab]
    if valid_eos:
        elp = max(logp[i] for i in valid_eos)
        out["eos"] = {
            "prob": round(math.exp(elp), 6),
            "rank": 1 + sum(1 for v in logp if v > elp),
        }
    return out


class _ChoiceTrace:
    """Bounded per-request trace of exact prompt tokens, runtime KV state, and token choices."""
    def __init__(self, tokenizer, prompt_tokens=None, metadata=None, ring_size=_TRACE_RING_SIZE):
        self.tokenizer = tokenizer
        self.prompt_tokens = list(prompt_tokens[:_TRACE_MAX_PROMPT_TOKENS]) if prompt_tokens else []
        self.metadata = dict(metadata or {})
        self.generated_tokens = []
        self.choices = deque(maxlen=ring_size)
        end = tuple(getattr(tokenizer, "think_end_tokens", None) or ())
        self.think_end_id = int(end[0]) if end else None
        eos = getattr(tokenizer, "eos_token_ids", None) or ()
        self.eos_ids = tuple(int(i) for i in eos)
        self.redirect_reason = None
        self.flushed_path = None

    def record(self, scores, token, thinking=False):
        step = len(self.generated_tokens)
        if step < _TRACE_MAX_GEN_TOKENS:
            self.generated_tokens.append(int(token))
        metrics = _choice_metrics(scores, int(token), self.tokenizer, self.think_end_id, self.eos_ids)
        if metrics is not None:
            metrics["step"] = step
            metrics["thinking"] = bool(thinking)
            self.choices.append(metrics)

    def to_dict(self):
        return {
            "version": 1,
            "at_ms": int(time.time() * 1000),
            "metadata": self.metadata,
            "redirect_reason": self.redirect_reason,
            "prompt_tokens": self.prompt_tokens,
            "generated_tokens": self.generated_tokens,
            "choices": list(self.choices),
        }

    def flush(self, directory, reason=None):
        if reason is not None:
            self.redirect_reason = reason
        if not directory:
            return None
        root = Path(directory)
        root.mkdir(parents=True, exist_ok=True)
        name = f"trace-{int(time.time() * 1000)}-{uuid.uuid4().hex[:8]}.json"
        target = root / name
        tmp = root / f".{name}.tmp"
        payload = json.dumps(self.to_dict(), ensure_ascii=False, allow_nan=False).encode("utf-8")
        fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        try:
            os.write(fd, payload)
        finally:
            os.close(fd)
        os.replace(str(tmp), str(target))
        self.flushed_path = str(target)
        return self.flushed_path


class _ThinkingSampler:
    """Close a recognized thinking span, then keep sampling the same completion normally."""
    def __init__(self, sampler, tokenizer, limits, initial_state, max_tokens, force_token,
                 trace=None, trace_dir=None, gated_steering=None):
        self.sampler = sampler
        self.tokenizer = tokenizer
        self.force_token = force_token
        self.trace = trace
        self.trace_dir = trace_dir
        self.gated_steering = gated_steering
        self.start = tuple(tokenizer.think_start_tokens)
        self.end = tuple(tokenizer.think_end_tokens)
        self.eos_ids = tuple(int(i) for i in (getattr(tokenizer, "eos_token_ids", None) or ()))
        self.thinking = initial_state == "reasoning"
        self.started = None  # Prefill/model loading is not thinking time.
        self.clock = time.monotonic
        self.max_bytes = limits["max_bytes"]
        self.max_seconds = limits["max_seconds"]
        self.max_tokens = max(1, max_tokens // 2)  # Reserve output space for the action/answer.
        self.max_hesitation_pivots = _max_hesitation_pivots(limits)
        self.hesitation_spacing = (limits["hesitation_spacing"]
                                   if isinstance(limits.get("hesitation_spacing"), int)
                                   and type(limits.get("hesitation_spacing")) is int
                                   and limits["hesitation_spacing"] >= 1
                                   else _HESITATION_PIVOT_SPACING)
        self.bytes = self.tokens = 0
        self.history = []
        self.closing = []
        self.redirected = False
        self.last_event = None
        self._guard_eos_steps = 0
        self.hesitation_pivots = 0
        self._last_pivot_token = -self.hesitation_spacing
        self._hesitation_tail = ""
        self._recent_text = ""
        self._close_at_boundary = False
        self._boundary_wait = 0
        if self.gated_steering is not None:
            self.gated_steering.reset(thinking=self.thinking)

    def _at_clean_boundary(self):
        if self._recent_text.endswith("\n\n"):
            return True
        if self._boundary_wait >= _BOUNDARY_FORCE_AFTER:
            return True
        if self._boundary_wait >= _BOUNDARY_SENTENCE_AFTER:
            stripped = self._recent_text.rstrip()
            if stripped and stripped[-1] in ".?!":
                return True
        return False

    def __call__(self, logprobs):
        if self.thinking and not self.closing:
            repeated = False
            # Four adjacent copies, at least 32 tokens: punctuation alone is not a loop.
            for width in range(8, min(128, len(self.history) // 4) + 1):
                block = self.history[-width:]
                if self.history[-4 * width:] == block * 4:
                    repeated = True
                    break
            timed_out = (self.max_seconds > 0 and self.started is not None
                         and self.clock() - self.started >= self.max_seconds)
            hesitation_ready = self._close_at_boundary and self._at_clean_boundary()
            reason = ("repeated" if repeated else
                      "max_seconds" if timed_out else
                      "max_bytes" if self.bytes >= self.max_bytes else
                      "max_tokens" if self.tokens >= self.max_tokens else
                      "hesitation_loop" if hesitation_ready else
                      "redirected" if self.redirected else None)
            if reason is not None:
                self.closing = list(self.end)
                self.redirected = True
                self._close_at_boundary = False
                self._boundary_wait = 0
                flushed = None
                if self.trace is not None and self.trace.flushed_path is None:
                    flushed = self.trace.flush(self.trace_dir, reason=reason)
                self.last_event = {
                    "reason": reason,
                    "hesitation_pivots": self.hesitation_pivots,
                    "thinking_tokens": self.tokens,
                    "thinking_bytes": self.bytes,
                    "trace_path": flushed,
                    "at_ms": int(time.time() * 1000),
                }
                SERVER_STATS.record_redirect(self.last_event)
                logging.info("Closing repetitive or over-budget thinking (%s); continuing the completion", reason)

        if self.closing:
            token = self.closing.pop(0)
            sampled = self.force_token(logprobs, token)
            observe = getattr(self.sampler, "observe", None)
            if observe is not None:
                observe(token)  # Inner samplers track committed tokens.
        else:
            effective = logprobs
            if not self.thinking and self._guard_eos_steps > 0:
                effective = _mask_eos_scores(logprobs, self.eos_ids)
                self._guard_eos_steps -= 1
            sampled = self.sampler(effective)
            token = int(sampled.item())
            if not self.thinking and self._guard_eos_steps > 0:
                if self.tokenizer.decode([token]).strip():
                    self._guard_eos_steps = 0
        was_thinking = self.thinking
        if self.trace is not None:
            self.trace.record(logprobs, token, thinking=was_thinking)
        self.history.append(token)
        self.history = self.history[-max(512, len(self.start), len(self.end)):]
        if tuple(self.history[-len(self.end):]) == self.end:
            self.thinking = False
            self.started = None
            self.history.clear()
            self._hesitation_tail = ""
            self._recent_text = ""
            self._close_at_boundary = False
            self._boundary_wait = 0
            if self.redirected:
                self._guard_eos_steps = _POST_REDIRECT_EOS_GUARD
        elif not self.thinking and tuple(self.history[-len(self.start):]) == self.start:
            self.thinking = True
            self.started = None
            self.history.clear()
        elif self.thinking:
            if self.started is None:
                # The first sampled token has completed; pending GPU prefill cannot consume this
                # deadline while sampled.item() waits for it.
                self.started = self.clock()
            self.tokens += 1
            # Individual pieces conservatively overcount incomplete UTF-8, leaving headroom before
            # the client ceiling without decoding the growing prompt/history on each token.
            piece = self.tokenizer.decode([token])
            self.bytes += len(piece.encode("utf-8"))
            if piece:
                self._recent_text = (self._recent_text + piece)[-32:]
                if self._close_at_boundary:
                    self._boundary_wait += 1
                elif self.max_hesitation_pivots > 0:
                    self._hesitation_tail = (self._hesitation_tail + piece)[-128:]
                    match = _HESITATION_PIVOT_RE.search(self._hesitation_tail)
                    if match is not None:
                        self._hesitation_tail = self._hesitation_tail[match.end():]
                        if self.tokens - self._last_pivot_token >= self.hesitation_spacing:
                            self.hesitation_pivots += 1
                            self._last_pivot_token = self.tokens
                            if self.hesitation_pivots >= self.max_hesitation_pivots:
                                self._close_at_boundary = True
                                self._boundary_wait = 0
            if self.gated_steering is not None:
                self.gated_steering.observe(piece, thinking=True)
        if self.gated_steering is not None and not self.thinking:
            self.gated_steering.observe("", thinking=False)
        return sampled


class _SpeculativeThinkingGuard:
    """Committed-token thinking guard for speculative decoding (--draft-model).

    Speculative verification calls `_make_sampler` on unverified draft steps, so in-sampler
    state cannot track committed tokens. This wrapper observes only committed stream chunks,
    counting verbatim loops, byte/time limits, and spaced hesitation pivots; on trigger it
    records redirect telemetry, flushes any active trace, and ends runaway thinking cleanly.
    """
    def __init__(self, tokenizer, limits, initial_state, max_tokens, trace=None, trace_dir=None):
        self.tokenizer = tokenizer
        self.trace = trace
        self.trace_dir = trace_dir
        self.start = tuple(getattr(tokenizer, "think_start_tokens", None) or ())
        self.end = tuple(getattr(tokenizer, "think_end_tokens", None) or ())
        self.thinking = initial_state == "reasoning"
        self.started = None
        self.clock = time.monotonic
        self.max_bytes = limits["max_bytes"]
        self.max_seconds = limits["max_seconds"]
        self.max_tokens = max(1, max_tokens // 2)
        self.max_hesitation_pivots = _max_hesitation_pivots(limits)
        self.hesitation_spacing = (limits["hesitation_spacing"]
                                   if type(limits.get("hesitation_spacing")) is int
                                   and limits["hesitation_spacing"] >= 1
                                   else _HESITATION_PIVOT_SPACING)
        self.bytes = self.tokens = 0
        self.history = []
        self.hesitation_pivots = 0
        self._last_pivot_token = -self.hesitation_spacing
        self._hesitation_tail = ""
        self._recent_text = ""
        self._close_at_boundary = False
        self._boundary_wait = 0
        self.redirected = False
        self.last_event = None

    def _at_clean_boundary(self):
        if self._recent_text.endswith("\n\n"):
            return True
        if self._boundary_wait >= _BOUNDARY_FORCE_AFTER:
            return True
        if self._boundary_wait >= _BOUNDARY_SENTENCE_AFTER:
            stripped = self._recent_text.rstrip()
            if stripped and stripped[-1] in ".?!":
                return True
        return False

    def observe(self, token, text=""):
        """Observe one committed token; returns redirect reason string if thinking must stop."""
        if token is not None:
            self.history.append(int(token))
            self.history = self.history[-max(512, len(self.start), len(self.end)):]
            if self.end and tuple(self.history[-len(self.end):]) == self.end:
                self.thinking = False
                self.started = None
                self.history.clear()
                self._hesitation_tail = ""
                self._recent_text = ""
                self._close_at_boundary = False
                self._boundary_wait = 0
                return None
            if not self.thinking and self.start and tuple(self.history[-len(self.start):]) == self.start:
                self.thinking = True
                self.started = None
                self.history.clear()
                return None
        if not self.thinking:
            return None
        if self.started is None:
            self.started = self.clock()
        self.tokens += 1
        piece = text if text else (self.tokenizer.decode([int(token)]) if token is not None else "")
        self.bytes += len(piece.encode("utf-8"))
        if piece:
            self._recent_text = (self._recent_text + piece)[-32:]
            if self._close_at_boundary:
                self._boundary_wait += 1
            elif self.max_hesitation_pivots > 0:
                self._hesitation_tail = (self._hesitation_tail + piece)[-128:]
                match = _HESITATION_PIVOT_RE.search(self._hesitation_tail)
                if match is not None:
                    self._hesitation_tail = self._hesitation_tail[match.end():]
                    if self.tokens - self._last_pivot_token >= self.hesitation_spacing:
                        self.hesitation_pivots += 1
                        self._last_pivot_token = self.tokens
                        if self.hesitation_pivots >= self.max_hesitation_pivots:
                            self._close_at_boundary = True
                            self._boundary_wait = 0
        repeated = False
        for width in range(8, min(128, len(self.history) // 4) + 1):
            block = self.history[-width:]
            if self.history[-4 * width:] == block * 4:
                repeated = True
                break
        timed_out = (self.max_seconds > 0 and self.started is not None
                     and self.clock() - self.started >= self.max_seconds)
        hesitation_ready = self._close_at_boundary and self._at_clean_boundary()
        reason = ("repeated" if repeated else
                  "max_seconds" if timed_out else
                  "max_bytes" if self.bytes >= self.max_bytes else
                  "max_tokens" if self.tokens >= self.max_tokens else
                  "hesitation_loop" if hesitation_ready else None)
        if reason is not None:
            self.redirected = True
            self.thinking = False
            flushed = None
            if self.trace is not None and self.trace.flushed_path is None:
                flushed = self.trace.flush(self.trace_dir, reason=reason)
            self.last_event = {
                "reason": reason,
                "hesitation_pivots": self.hesitation_pivots,
                "thinking_tokens": self.tokens,
                "thinking_bytes": self.bytes,
                "trace_path": flushed,
                "at_ms": int(time.time() * 1000),
            }
            SERVER_STATS.record_redirect(self.last_event)
            logging.info("Stopping runaway speculative thinking (%s)", reason)
        return reason


def install_thinking_control(server):
    """Request-local control for pinned MLX-LM, including its batched decoder path."""
    from contextvars import ContextVar
    if getattr(server, "_dial_thinking_installed", False):
        return
    context = ContextVar("dial_thinking_limits", default=None)
    trace_context = ContextVar("dial_trace_enabled", default=False)
    original_handle = server.APIHandler.handle_completion
    original_generate = server.ResponseGenerator.generate
    original_tokenize = server.ResponseGenerator._tokenize
    original_sampler = server._make_sampler

    def handle(handler, *args, **kwargs):
        body = getattr(handler, "body", {}) or {}
        limits = body.get("dial_reasoning")
        if not (isinstance(limits, dict)
                and type(limits.get("max_bytes")) is int and limits["max_bytes"] > 0
                and type(limits.get("max_seconds")) in (int, float)
                and math.isfinite(limits["max_seconds"]) and limits["max_seconds"] >= 0):
            limits = None
        token = context.set(dict(limits) if limits else None)
        trace_token = trace_context.set(bool(body.get("dial_trace")))
        try:
            return original_handle(handler, *args, **kwargs)
        finally:
            context.reset(token)
            trace_context.reset(trace_token)

    def generate(generator, request, args, progress_callback=None):
        # The GPU queue crosses threads; attach only these request-owned values to its arguments.
        args._dial_thinking_limits = context.get()
        args._dial_trace_requested = trace_context.get()
        generated = original_generate(generator, request, args, progress_callback=progress_callback)
        trace = getattr(args, "_dial_trace", None)
        trace_dir = os.environ.get("DIAL_TRACE_DIR")
        if isinstance(generated, tuple) and len(generated) == 2:
            ctx, response = generated
            cached = int(getattr(ctx, "prompt_cache_count", 0) or 0)
            SERVER_STATS.record_request(cached)
            if trace is not None:
                trace.metadata["prompt_cache_count"] = cached
            spec_guard = None
            limits = getattr(args, "_dial_thinking_limits", None)
            if (limits and getattr(args, "_dial_speculative", False)
                    and getattr(args, "_dial_tokenizer", None) is not None):
                tok = args._dial_tokenizer
                if getattr(tok, "has_thinking", False) and getattr(tok, "think_end_tokens", None):
                    spec_guard = _SpeculativeThinkingGuard(
                        tok, limits, getattr(args, "_dial_initial_state", "normal"),
                        getattr(args, "max_tokens", 4096), trace=trace, trace_dir=trace_dir,
                    )

            def monitored():
                try:
                    for item in response:
                        yield item
                        if spec_guard is not None:
                            tok_id = getattr(item, "token", None)
                            piece = getattr(item, "text", "") or ""
                            if spec_guard.observe(tok_id, piece) is not None:
                                break
                finally:
                    if trace is not None and getattr(args, "_dial_trace_requested", False) and trace_dir:
                        if trace.flushed_path is None:
                            trace.flush(trace_dir, reason="requested")
                    _maybe_clear_metal_cache()

            return ctx, monitored()
        return generated

    def tokenize(generator, tokenizer, request, args):
        result = original_tokenize(generator, tokenizer, request, args)
        args._dial_initial_state = result[3]
        args._dial_prompt_tokens = list(result[0]) if result and result[0] is not None else []
        args._dial_tokenizer = tokenizer
        # Speculative/distributed samplers do not necessarily observe only committed tokens.
        provider = generator.model_provider
        args._dial_speculative = getattr(provider, "draft_model", None) is not None
        args._dial_thinking_supported = (not args._dial_speculative
                                        and not getattr(provider, "is_distributed", False))
        args._dial_runtime_meta = {
            "model": getattr(request, "model", None),
            "kv_bits": getattr(provider, "kv_bits", getattr(args, "kv_bits", None)),
            "kv_group_size": getattr(provider, "kv_group_size", getattr(args, "kv_group_size", None)),
            "max_tokens": getattr(args, "max_tokens", None),
            "initial_state": result[3],
        }
        return result

    def sampler(args, tokenizer):
        base = original_sampler(args, tokenizer)
        limits = getattr(args, "_dial_thinking_limits", None)
        trace_dir = os.environ.get("DIAL_TRACE_DIR")
        want_trace = bool(trace_dir) or getattr(args, "_dial_trace_requested", False)
        trace = (_ChoiceTrace(tokenizer, getattr(args, "_dial_prompt_tokens", None),
                              getattr(args, "_dial_runtime_meta", None))
                 if want_trace else None)
        if trace is not None:
            args._dial_trace = trace
        if not (limits and getattr(args, "_dial_thinking_supported", False)
                and tokenizer.has_thinking and tokenizer.think_start_tokens and tokenizer.think_end_tokens):
            if trace is None:
                return base
            def traced_sampler(logprobs):
                sampled = base(logprobs)
                trace.record(logprobs, int(sampled.item()), thinking=False)
                return sampled
            return traced_sampler
        import dial_steering as steering
        gated = steering.active_gated_controller()
        return _ThinkingSampler(base, tokenizer, limits, args._dial_initial_state, args.max_tokens,
            lambda scores, token: server.mx.full(scores.shape[:-1], token, dtype=server.mx.uint32),
            trace=trace, trace_dir=trace_dir, gated_steering=gated)

    server.APIHandler.handle_completion = handle
    server.ResponseGenerator.generate = generate
    server.ResponseGenerator._tokenize = tokenize
    server._make_sampler = sampler
    server._dial_thinking_installed = True


def tool_grammar_enabled(environ):
    """Grammar-constrained tool calls are on unless the Rust supervisor sets DIAL_TOOL_GRAMMAR=0."""
    return environ.get("DIAL_TOOL_GRAMMAR", "1") != "0"


def install_tool_grammar(server):
    """Schema-constrain tool-call spans; must wrap the sampler before thinking control does."""
    import dial_tool_grammar as grammar
    if getattr(server, "_dial_grammar_installed", False):
        return
    original_tokenize = server.ResponseGenerator._tokenize
    original_sampler = server._make_sampler
    ops = grammar.MlxOps(server.mx)
    token_bytes = {}

    def tokenize(generator, tokenizer, request, args):
        result = original_tokenize(generator, tokenizer, request, args)
        provider = generator.model_provider
        # Speculative/distributed samplers do not necessarily observe only committed tokens.
        commits = (getattr(provider, "draft_model", None) is None
                   and not getattr(provider, "is_distributed", False))
        args._dial_tool_schemas = (grammar.tool_schemas(getattr(request, "tools", None))
                                   if commits and grammar.supported(tokenizer) else {})
        args._dial_grammar_state = result[3]
        return result

    def sampler(args, tokenizer):
        base = original_sampler(args, tokenizer)
        schemas = getattr(args, "_dial_tool_schemas", None)
        if not schemas:
            return base
        key = id(tokenizer)
        if key not in token_bytes or token_bytes[key][0] is not tokenizer:
            token_bytes.clear()  # One served tokenizer at a time; keep the table bounded.
            token_bytes[key] = (tokenizer, grammar.TokenBytes(tokenizer))
        return grammar.ToolCallSampler(base, tokenizer, schemas, args._dial_grammar_state, ops,
                                       token_bytes[key][1])

    server.ResponseGenerator._tokenize = tokenize
    server._make_sampler = sampler
    server._dial_grammar_installed = True


class ToolCallFormatter:
    def __init__(self, tool_parser, tools, streaming=False):
        self.count = 0  # mlx_lm.server uses this to choose the completion finish reason.
        self._tool_parser = tool_parser
        self._tools = tools
        self._streaming = streaming

    def _format(self, parsed):
        name = parsed.get("name") if isinstance(parsed, dict) else None
        arguments = parsed.get("arguments") if isinstance(parsed, dict) else None
        valid = isinstance(name, str) and bool(name) and isinstance(arguments, dict)
        if not valid:
            logging.warning("Model emitted an invalid tool-call structure; returning a non-executable call")
        # The Rust client marks JSON null arguments malformed. {} would incorrectly turn a missing
        # argument object into a valid call to a zero-argument tool.
        call = {
            "id": str(uuid.uuid4()),
            "type": "function",
            "function": {
                "name": name if isinstance(name, str) else "",
                "arguments": json.dumps(arguments if valid else None, ensure_ascii=False),
            },
        }
        if self._streaming:
            call["index"] = self.count
        self.count += 1
        return call

    def __call__(self, tool_calls):
        result = []
        for text in tool_calls or []:
            try:
                parsed = self._tool_parser(text, self._tools)
            except (ValueError, TypeError, KeyError, IndexError, AttributeError):
                # Invalid model syntax is data, not a server exception. Backend/infrastructure errors
                # outside parsing still propagate rather than being mislabelled as model mistakes.
                parsed = None
            calls = parsed if isinstance(parsed, list) and parsed else [parsed]
            result.extend(self._format(call) for call in calls)
        return result


# Inkling 2 writes a native tool call as reserved special tokens, which the text path cannot tell
# from literal text. Promote only the exact token sequence: complete thinking or text frames, then
# one message frame addressed to an offered tool, then the model's EOS with stop. Anything else keeps
# its text, so the Rust text parser and approval path see exactly what the model wrote.
_NATIVE_TOOL_TOKENS = {
    "message": "<|message_model|>",
    "thinking": "<|content_thinking|>",
    "text": "<|content_text|>",
    "invoke": "<|content_invoke_tool_json|>",
    "end": "<|end_message|>",
    "eos": "<|content_model_end_sampling|>",
}
# The Rust frame parser's name grammar; a name outside it is not a call Dial can recognise.
_NATIVE_TOOL_NAME = re.compile(r"[A-Za-z0-9_-]{1,256}")
# One undecided frame holds its tokens; beyond this bound the text is released as ordinary text.
_NATIVE_TOOL_MAX_TOKENS = 8192


class _NativeToolSpec:
    """Reserved token IDs and offered tool names of one Inkling 2 request."""
    def __init__(self, tokenizer, ids, names):
        self.tokenizer = tokenizer
        self.ids = ids
        self.names = names
        self.special = frozenset(tokenizer.all_special_ids)


def _native_tool_spec(generator, tokenizer, request):
    """Enable native tool frames only for Inkling 2 chat requests that offer tools and no upstream parser."""
    model = getattr(generator.model_provider, "model", None)
    if getattr(getattr(model, "args", None), "model_type", None) != "inkling2_loop":
        return None
    if getattr(request, "request_type", None) != "chat" or getattr(tokenizer, "tool_parser", None) is not None:
        return None
    import dial_tool_grammar as grammar
    names = set(grammar.tool_schemas(getattr(request, "tools", None)))
    if not names:
        return None
    special = set(tokenizer.all_special_ids)
    ids = {}
    for key, text in _NATIVE_TOOL_TOKENS.items():
        token = tokenizer.convert_tokens_to_ids(text)
        # Each reserved marker must be its own special token that round-trips to its text,
        # not an unknown-token fallback shared with another marker.
        if token is None or token not in special or tokenizer.decode([token]) != text:
            return None
        ids[key] = token
    if len(set(ids.values())) != len(ids) or ids["eos"] not in tokenizer.eos_token_ids:
        return None
    return _NativeToolSpec(tokenizer, ids, names)


def _unique_object(pairs):
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def _reject_constant(value):
    raise ValueError(f"non-standard JSON constant {value}")


def _native_call(body, name):
    """The call of one complete frame: exactly `name` and `args` keys, matching name, object args."""
    try:
        payload = json.loads(body, object_pairs_hook=_unique_object, parse_constant=_reject_constant)
    except (ValueError, RecursionError):  # Deeply nested model output is malformed, not a crash.
        return None
    if not isinstance(payload, dict) or set(payload) != {"name", "args"}:
        return None
    if payload["name"] != name or not isinstance(payload["args"], dict):
        return None
    return {"name": name, "arguments": payload["args"]}


def _without_text(gen):
    silent = copy.copy(gen)  # Keep the token, logprobs and finish reason; drop the markup text.
    silent.text = ""
    return silent


class _NativeToolFrames:
    """Decide each generated token before it reaches the text reader.

    Text is held only while a candidate frame is undecided; any refusal releases it unchanged.
    """
    def __init__(self, spec, calls):
        self.spec = spec
        self.calls = calls  # Promoted calls, drained by the reader at the next text it reads.
        self.state = "idle"
        self.eligible = True  # Only complete assistant frames may precede the tool frame.
        self.held = []
        self.tokens = []
        self.name = None
        self.call = None

    def push(self, gen):
        if not self.eligible:
            return [gen]
        if self.held and len(self.held) >= _NATIVE_TOOL_MAX_TOKENS:
            return self._refuse(gen)  # Bound the held text of one undecided frame.
        token = gen.token
        ids = self.spec.ids
        ordinary = token not in self.spec.special
        state = self.state
        if state == "idle":
            if token == ids["message"]:
                self.state = "head"
                self.held = [gen]
                return []
            self.eligible = False
            return [gen]
        if state == "content":
            if token == ids["end"]:
                self.state = "idle"
            elif not ordinary:
                self.eligible = False
            return [gen]
        if state == "head":
            if token in (ids["thinking"], ids["text"]):
                self.state = "content"
                return self._release(gen)
            if ordinary:
                self.state = "recipient"
                self.tokens = [token]
                self.held.append(gen)
                return []
        elif state == "recipient":
            if ordinary:
                self.tokens.append(token)
                self.held.append(gen)
                return []
            name = self.spec.tokenizer.decode(self.tokens)
            if token == ids["invoke"] and name in self.spec.names and _NATIVE_TOOL_NAME.fullmatch(name):
                self.state = "args"
                self.name = name
                self.tokens = []
                self.held.append(gen)
                return []
        elif state == "args":
            if ordinary:
                self.tokens.append(token)
                self.held.append(gen)
                return []
            if token == ids["end"]:
                call = _native_call(self.spec.tokenizer.decode(self.tokens), self.name)
                if call is not None:
                    self.state = "eos"
                    self.call = call
                    self.held.append(gen)
                    return []
        elif state == "eos" and token == ids["eos"] and gen.finish_reason == "stop":
            # The call reaches the reader before the first silent item is read.
            self.calls.append(json.dumps(self.call, ensure_ascii=False))
            logging.info("Promoted a native Inkling 2 tool frame to a tool call")
            self.eligible = False
            self.state = "done"
            silent = [_without_text(item) for item in self.held + [gen]]
            self.held = []
            return silent
        return self._refuse(gen)

    def _refuse(self, gen):
        self.eligible = False
        return self._release(gen)

    def _release(self, gen):
        items = self.held + [gen]
        self.held = []
        return items

    def finish(self):
        """The response ended undecided: its held text is ordinary text."""
        held, self.held = self.held, []
        return held


def _native_tool_responses(response, frames):
    try:
        for gen in response:
            yield from frames.push(gen)
        yield from frames.finish()
    finally:
        close = getattr(response, "close", None)
        if close is not None:
            close()


def _native_tool_parser(text, tools):
    """Our promoted calls are already parsed; the formatter only reads their JSON."""
    return json.loads(text)


class _NativeCallReader:
    """Adds promoted calls to the text reader's delta, at the text that follows the frame."""
    def __init__(self, reader, calls):
        self._reader = reader
        self._calls = calls

    def feed(self, text):
        return self._add(self._reader.feed(text))

    def finish(self, text=""):
        return self._add(self._reader.finish(text))

    def _add(self, delta):
        if not self._calls:
            return delta
        extra = tuple(self._calls)
        self._calls.clear()
        return delta + type(delta)(tool_calls=extra)


class _NativeCallMachine:
    def __init__(self, machine, calls):
        self._machine = machine
        self._calls = calls

    def reader(self, *args, **kwargs):
        return _NativeCallReader(self._machine.reader(*args, **kwargs), self._calls)


def install_native_tools(server):
    """Promote Inkling 2's reserved-token tool frames; every other token is unchanged."""
    if getattr(server, "_dial_native_tools_installed", False):
        return
    original_tokenize = server.ResponseGenerator._tokenize
    original_generate = server.ResponseGenerator.generate

    def tokenize(generator, tokenizer, request, args):
        result = original_tokenize(generator, tokenizer, request, args)
        args._dial_native_tools = _native_tool_spec(generator, tokenizer, request)
        return result

    def generate(generator, request, args, progress_callback=None):
        ctx, response = original_generate(generator, request, args, progress_callback=progress_callback)
        spec = getattr(args, "_dial_native_tools", None)
        if spec is None or getattr(ctx, "tool_parser", None) is not None:
            return ctx, response  # Not Inkling 2 tools, or an upstream parser already owns them.
        calls = []
        ctx.tool_parser = _native_tool_parser
        ctx.text_sm = _NativeCallMachine(ctx.text_sm, calls)
        return ctx, _native_tool_responses(response, _NativeToolFrames(spec, calls))

    server.ResponseGenerator._tokenize = tokenize
    server.ResponseGenerator.generate = generate
    server._dial_native_tools_installed = True


def _progress_packet(phase, **values):
    return {"dial_progress": {"phase": phase, **{k: v for k, v in values.items() if v is not None}}}


def _observed_tokens(iterator, publish, prompt_tokens=None):
    """Count engine tokens, including hidden reasoning/tool markup and batched vision tokens."""
    import math
    import time
    count = 0
    first = None
    last_sent = 0.0
    try:
        for item in iterator:
            cumulative = getattr(item, "generation_tokens", None)
            count = int(cumulative) if cumulative is not None else count + int(getattr(item, "token_count", 1))
            now = time.perf_counter()
            if first is None:
                first = (now, count)
            elapsed = now - first[0]
            rate = (count - first[1]) / elapsed if elapsed > 0 and count > first[1] else None
            source = "observed" if rate is not None else None
            reported_rate = getattr(item, "generation_tps", None)
            if reported_rate is not None and math.isfinite(reported_rate) and reported_rate > 0:
                rate = reported_rate
                source = "native"
            if now - last_sent >= 0.08 or getattr(item, "finish_reason", None):
                publish(_progress_packet("generating", output_tokens=count,
                    prompt_tokens=prompt_tokens or getattr(item, "prompt_tokens", None), tokens_per_second=rate, rate_source=source))
                last_sent = now
            yield item
        if first is not None:
            publish(_progress_packet("generating", output_tokens=count, prompt_tokens=prompt_tokens,
                tokens_per_second=rate, rate_source=source))
    finally:
        close = getattr(iterator, "close", None)
        if close is not None:
            close()


def install_text_progress(server):
    """Instrument the pinned MLX-LM HTTP boundary without changing decoding or tool parsing."""
    from contextvars import ContextVar
    if getattr(server, "_dial_progress_installed", False):
        return
    handler_context = ContextVar("dial_text_progress_handler", default=None)
    original_handle = server.APIHandler.handle_completion
    original_generate = server.ResponseGenerator.generate

    def handle(handler, *args, **kwargs):
        token = handler_context.set(handler if handler.stream else None)
        try:
            return original_handle(handler, *args, **kwargs)
        finally:
            handler_context.reset(token)

    def generate(generator, request, args, progress_callback=None):
        handler = handler_context.get()
        if handler is None:
            return original_generate(generator, request, args, progress_callback=progress_callback)

        def publish(packet):
            handler.wfile.write(f"data: {json.dumps(packet, allow_nan=False)}\n\n".encode())
            handler.wfile.flush()

        ctx = None
        def progress(processed, total):
            if progress_callback is not None:
                progress_callback(processed, total)
            cached = max(0, ctx.prompt_cache_count) if ctx is not None else 0
            publish(_progress_packet("processing", processed_tokens=cached + processed,
                prompt_tokens=len(ctx.prompt) if ctx is not None else total))

        ctx, response = original_generate(generator, request, args, progress_callback=progress)
        def observed():
            # Iteration starts after the handler sends SSE headers.
            publish(_progress_packet("processing", prompt_tokens=len(ctx.prompt),
                processed_tokens=max(0, ctx.prompt_cache_count)))
            yield from _observed_tokens(response, publish, len(ctx.prompt))
        return ctx, observed()

    server.APIHandler.handle_completion = handle
    server.ResponseGenerator.generate = generate
    server._dial_progress_installed = True


class _VisionProgressState:
    def __init__(self):
        import threading
        self.lock = threading.Lock()
        self.latest = _progress_packet("processing")
        self.version = 1

    def publish(self, packet):
        with self.lock:
            self.latest = packet
            self.version += 1

    def snapshot(self):
        with self.lock:
            return self.version, self.latest


class VisionProgressMiddleware:
    """Request-isolated telemetry while the vision runner prepares media or decodes hidden tokens."""
    context = None

    def __init__(self, app):
        self.app = app

    async def __call__(self, scope, receive, send):
        import asyncio
        from contextlib import suppress
        if scope["type"] != "http" or scope.get("path") not in ("/v1/chat/completions", "/chat/completions"):
            return await self.app(scope, receive, send)
        state = _VisionProgressState()
        token = self.context.set(state)
        lock = asyncio.Lock()
        task = None
        streamed = False
        finished = False
        seen = 0

        async def progress():
            nonlocal seen
            version, packet = state.snapshot()
            if version != seen:
                await send({"type": "http.response.body", "body":
                    f"data: {json.dumps(packet, allow_nan=False)}\n\n".encode(), "more_body": True})
                seen = version

        async def monitor():
            while not finished:
                async with lock:
                    if not finished:
                        await progress()
                await asyncio.sleep(0.08)

        async def observed_send(message):
            nonlocal streamed, task, finished
            async with lock:
                if message["type"] == "http.response.start":
                    streamed = any(k.lower() == b"content-type" and b"text/event-stream" in v.lower()
                        for k, v in message.get("headers", []))
                    await send(message)
                    if streamed:
                        await progress()
                        task = asyncio.create_task(monitor())
                else:
                    if streamed and message["type"] == "http.response.body":
                        await progress()
                        if not message.get("more_body", False):
                            finished = True
                    await send(message)
        try:
            await self.app(scope, receive, observed_send)
        finally:
            finished = True
            if task is not None:
                task.cancel()
                with suppress(asyncio.CancelledError):
                    await task
            self.context.reset(token)


def _disable_prefill_telemetry(generator, originals, reason, request_id=None):
    """Restore the pinned methods so later requests run exactly as upstream would."""
    generator.generate, generator._log_prefill_started, generator._log_prefill_progress = originals
    logging.warning("Vision prefill telemetry disabled (%s) for request=%s; generation continues",
        reason, request_id, exc_info=True)


def install_vision_prefill_progress(server):
    """Report measured chunked-prefill state from the pinned batching loop, when its hooks exist.

    Reads only counters MLX-VLM already maintains for each GPU step; it never estimates progress.
    Upstream exceptions propagate unchanged; only Dial's own bookkeeping is caught, and then the
    pinned methods are restored so generation continues without telemetry.
    """
    generator = server.ResponseGenerator
    if not (hasattr(generator, "_log_prefill_started") and hasattr(generator, "_log_prefill_progress")):
        logging.warning("MLX-VLM lacks prefill hooks; vision prefill telemetry stays at the coarse processing phase")
        return
    originals = (generator.generate, generator._log_prefill_started, generator._log_prefill_progress)
    original_generate, original_started, original_progress = originals

    def generate(self, *args, **kwargs):
        # The request thread owns the context; the GPU thread reads the state from the request args.
        try:
            state = VisionProgressMiddleware.context.get()
            gen_args = kwargs.get("args", args[3] if len(args) > 3 else None)
            if state is not None and gen_args is not None:
                gen_args._dial_prefill_state = state
        except Exception:
            _disable_prefill_telemetry(generator, originals, "request annotation failed")
        return original_generate(self, *args, **kwargs)

    def started(self, request, **kwargs):
        log_state = original_started(self, request, **kwargs)
        try:
            state = getattr(getattr(request, "args", None), "_dial_prefill_state", None)
            if state is not None:
                log_state["dial_prefill"] = {"state": state, "total": int(request.prompt_tokens), "last": -1}
        except Exception:
            _disable_prefill_telemetry(generator, originals, "request bookkeeping failed",
                getattr(request, "request_id", None))
        return log_state

    def progress(self, batch_gen, active):
        original_progress(self, batch_gen, active)
        request_id = None
        try:
            for info in active.values():
                prefill = info.get("dial_prefill")
                if prefill is None:
                    continue
                request_id = info.get("request_id")
                processed = int(info.get("prefill_processed", -1))
                if processed <= prefill["last"]:
                    continue
                prefill["last"] = processed
                prefill["state"].publish(_progress_packet("processing", processed_tokens=processed,
                    prompt_tokens=prefill["total"]))
        except Exception:
            _disable_prefill_telemetry(generator, originals, "measured publish failed", request_id)

    generator.generate = generate
    generator._log_prefill_started = started
    generator._log_prefill_progress = progress


def install_vision_cache_policy(server, apc=None, runtime=None):
    """Cache a vision model's prefixes only when MLX-VLM's self-check proves its layout is supported.

    The upstream self-check never raises and app.py discards its result, so this wrapper acts on the
    returned value. Unsupported, raising or unverifiable layouts close the shared APC manager and
    prefill runs uncached. If the validation hooks are absent, APC creation is refused outright.
    """
    import importlib
    if not hasattr(server, "ResponseGenerator"):
        return  # Same compatibility rule as install_vision_progress: nothing to guard.
    generator = server.ResponseGenerator
    if apc is None:
        apc = importlib.import_module("mlx_vlm.apc")
    if runtime is None:
        runtime = importlib.import_module("mlx_vlm.server.runtime").runtime
    if not (hasattr(apc, "self_check_model_apc") and hasattr(apc, "from_env")
            and hasattr(generator, "wait_until_ready")):
        logging.warning("MLX-VLM lacks APC self-check hooks; vision prefix cache is disabled")
        apc.from_env = lambda *args, **kwargs: None
        return

    def refuse(self, reason):
        manager = self.apc_manager
        self.apc_manager = None
        self.apc_mode = None
        if getattr(runtime, "apc_manager", None) is manager:
            runtime.apc_manager = None
        if manager is not None:
            manager.close()
        logging.warning("Vision prefix cache refused for this model (%s); prefill runs uncached", reason)

    original_ready = generator.wait_until_ready
    import threading
    validation_lock = threading.Lock()

    def wait_until_ready(self, timeout=None):
        # Upstream load errors propagate; the check runs once, after the model is ready.
        result = original_ready(self, timeout)
        # Other request threads must not observe "checked" before refusal finishes detaching
        # the manager: their GPU batch could otherwise retain a cache we are about to close.
        with validation_lock:
            if getattr(self, "_dial_apc_checked", False) or self.apc_manager is None:
                return result
            try:
                check = apc.self_check_model_apc(result[0], kv_bits=self.kv_bits, log=True)
                supported = bool(check.ok) and check.apc_mode is not None
                reason = "; ".join(check.notes or []) or "unsupported cache layout"
            except Exception as exc:
                supported, reason = False, f"self-check raised {type(exc).__name__}: {exc}"
                logging.warning("APC self-check raised; refusing cache", exc_info=True)
            if not supported:
                refuse(self, reason)
            self._dial_apc_checked = True
        return result

    generator.wait_until_ready = wait_until_ready


def install_vision_progress(server):
    from contextvars import ContextVar
    if not hasattr(server, "ResponseGenerator") or not hasattr(server, "app"):
        return
    if getattr(server, "_dial_progress_installed", False):
        return
    VisionProgressMiddleware.context = ContextVar("dial_vision_progress", default=None)
    original = server.ResponseGenerator.generate
    def generate(generator, *args, **kwargs):
        state = VisionProgressMiddleware.context.get()
        ctx, iterator = original(generator, *args, **kwargs)
        if state is None:
            return ctx, iterator
        state.publish(_progress_packet("processing", prompt_tokens=ctx.prompt_tokens))
        return ctx, _observed_tokens(iterator, state.publish, ctx.prompt_tokens)
    server.ResponseGenerator.generate = generate
    # The non-batching fallback is called in worker threads with the request context copied by to_thread.
    import importlib
    openai = importlib.import_module("mlx_vlm.server.openai")
    original_stream = openai.stream_generate
    def stream(*args, **kwargs):
        iterator = original_stream(*args, **kwargs)
        state = VisionProgressMiddleware.context.get()
        return iterator if state is None else _observed_tokens(iterator, state.publish)
    openai.stream_generate = stream
    server.app.add_middleware(VisionProgressMiddleware)
    install_vision_prefill_progress(server)
    server._dial_progress_installed = True


def watch_parent():
    # A hard-killed Dial cannot run Rust Drop. Release the model even in that case.
    import os
    import threading
    import time
    parent = int(os.environ.get("DIAL_PARENT_PID", "0"))
    if parent > 1:
        def watch_parent():
            while True:
                if os.getppid() != parent:
                    os._exit(0)
                time.sleep(1)
        threading.Thread(target=watch_parent, daemon=True).start()


def install_lm_remapping(utils=None):
    """Map qwen4_moe checkpoints onto MLX-LM's qwen4_exp implementation."""
    if utils is None:
        import importlib
        try:
            utils = importlib.import_module("mlx_lm.utils")
        except ImportError:
            return
    remapping = getattr(utils, "MODEL_REMAPPING", None)
    if isinstance(remapping, dict):
        remapping.setdefault("qwen4_moe", "qwen4_exp")


def horizon_kv_enabled(env=None):
    source = os.environ if env is None else env
    return str(source.get("DIAL_HORIZON_KV", "")).strip().lower() in ("1", "true", "yes", "on")


def install_horizon_kv(server, env=None, module=None):
    """Attach HorizonKV (ashhart/HKV) to MLX-LM's loaded model when experimental.horizon_kv is on."""
    import sys
    import tempfile

    source = os.environ if env is None else env
    if not horizon_kv_enabled(source):
        return False
    if getattr(server, "_dial_horizon_kv_installed", False):
        return True
    if module is None:
        try:
            import horizonkv as module
        except ModuleNotFoundError as error:
            if error.name == "horizonkv":
                raise RuntimeError(
                    "experimental.horizon_kv is enabled, but 'horizonkv' is not installed in Dial's Python runtime. "
                    "Install it from Settings (or run `/setup horizon-kv yes`), or run: "
                    f"{sys.executable} -m pip install git+https://github.com/ashhart/HKV.git "
                    "(or disable experimental.horizon_kv in Settings)."
                ) from error
            raise
    attach = getattr(module, "attach", None)
    if not callable(attach):
        raise RuntimeError(
            "experimental.horizon_kv requires horizonkv.attach; upgrade horizonkv or disable experimental.horizon_kv"
        )
    provider_class = getattr(server, "ModelProvider", None)
    original = getattr(provider_class, "_load", None)
    if not callable(original):
        raise RuntimeError(
            "experimental.horizon_kv requires a compatible MLX-LM server with ModelProvider._load"
        )
    configured_dir = str(source.get("DIAL_HORIZON_KV_DIR", "")).strip()

    def load(provider, model_path, adapter_path=None, draft_model_path=None):
        original(provider, model_path, adapter_path, draft_model_path)
        model = getattr(provider, "model", None)
        if model is None:
            return
        if configured_dir:
            nvme_dir = Path(configured_dir)
            nvme_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
            nvme_path = str(nvme_dir)
        else:
            nvme_path = tempfile.mkdtemp(prefix="dial-hkv-")
        attach(model, nvme_dir=nvme_path)
        SERVER_STATS.record_horizon_kv(nvme_path)
        print(
            f"dial: experimental.horizon_kv attached (nvme_dir={nvme_path})",
            file=sys.stderr,
            flush=True,
        )

    provider_class._load = load
    server._dial_horizon_kv_installed = True
    return True


def install_stats_endpoint(server):
    """Expose GET /dial/stats on MLX-LM's HTTP handler."""
    handler_class = getattr(server, "APIHandler", None)
    original_get = getattr(handler_class, "do_GET", None)
    if not callable(original_get) or getattr(server, "_dial_stats_installed", False):
        return

    def do_get(handler):
        if handler.path == "/dial/stats":
            raw = json.dumps(SERVER_STATS.snapshot(), allow_nan=False).encode("utf-8")
            handler.send_response(200)
            handler.send_header("Content-Type", "application/json")
            handler.send_header("Content-Length", str(len(raw)))
            handler.end_headers()
            handler.wfile.write(raw)
        else:
            original_get(handler)

    handler_class.do_GET = do_get
    server._dial_stats_installed = True


def install_vision_stats(server):
    """Expose GET /dial/stats on MLX-VLM's FastAPI app."""
    app = getattr(server, "app", None)
    add_route = getattr(app, "add_api_route", None)
    if not callable(add_route) or getattr(server, "_dial_vision_stats_installed", False):
        return
    add_route("/dial/stats", lambda: SERVER_STATS.snapshot(), methods=["GET"])
    server._dial_vision_stats_installed = True


class _VlmTokenizerAdapter:
    """Expose MLX-LM-compatible thinking token attributes for an MLX-VLM tokenizer."""
    def __init__(self, tokenizer, start_id, end_id):
        self._tokenizer = tokenizer
        self.has_thinking = True
        self.think_start_tokens = (int(start_id),)
        self.think_end_tokens = (int(end_id),)
        eos = getattr(tokenizer, "eos_token_ids", None)
        if eos is None:
            single = getattr(tokenizer, "eos_token_id", None)
            eos = (single,) if isinstance(single, int) else ()
        self.eos_token_ids = tuple(int(i) for i in eos if isinstance(i, int))

    def decode(self, tokens):
        return self._tokenizer.decode(tokens)


def install_vision_thinking_control(server):
    """Install _ThinkingSampler, trace capture, stats, and cache relief on MLX-VLM."""
    generator = getattr(server, "ResponseGenerator", None)
    if generator is None or getattr(server, "_dial_vision_thinking_installed", False):
        return
    original_make_sampler = getattr(generator, "_make_sampler", None)
    original_generate = getattr(generator, "generate", None)
    if not (callable(original_make_sampler) and callable(original_generate)):
        return

    def make_sampler_wrapped(self, args):
        base = original_make_sampler(self, args)
        if not getattr(args, "enable_thinking", True):
            return base
        tok_ids_fn = getattr(self, "_thinking_token_ids", None)
        tokenizer = getattr(self, "tokenizer", None)
        if not callable(tok_ids_fn) or tokenizer is None:
            return base
        try:
            start_id, end_id = tok_ids_fn(args)
        except Exception:
            return base
        import mlx.core as mx
        adapter = _VlmTokenizerAdapter(tokenizer, start_id, end_id)
        if base is None:
            base = lambda logprobs: mx.argmax(logprobs, axis=-1)
        limits = getattr(args, "_dial_thinking_limits", None) or {
            "max_bytes": 1000000,
            "max_seconds": 0,
        }
        trace_dir = os.environ.get("DIAL_TRACE_DIR")
        trace = (_ChoiceTrace(adapter, metadata={"engine": "mlx-vlm", "max_tokens": getattr(args, "max_tokens", None)})
                 if trace_dir else None)
        if trace is not None:
            args._dial_trace = trace
        import dial_steering as steering
        gated = steering.active_gated_controller()
        return _ThinkingSampler(
            base, adapter, limits, "reasoning", int(getattr(args, "max_tokens", 4096) or 4096),
            lambda scores, token: mx.full(scores.shape[:-1], token, dtype=mx.uint32),
            trace=trace, trace_dir=trace_dir, gated_steering=gated,
        )

    def generate_wrapped(self, *args, **kwargs):
        ctx, iterator = original_generate(self, *args, **kwargs)
        SERVER_STATS.record_request(int(getattr(ctx, "prompt_cache_count", 0) or 0))

        def wrapped():
            try:
                yield from iterator
            finally:
                _maybe_clear_metal_cache()

        return ctx, wrapped()

    generator._make_sampler = make_sampler_wrapped
    generator.generate = generate_wrapped
    server._dial_vision_thinking_installed = True


def install_embedding_remapping(loader=None):
    """Load VLM-architecture embedding checkpoints (Qwen3-VL-Embedding) as embedding models.

    Their config.json names the chat architecture (`qwen3_vl`), so MLX-VLM's embedding loader would
    build a generator that "does not produce embeddings". This server only ever loads embeddings.
    """
    if loader is None:
        import importlib
        loader = importlib.import_module("mlx_vlm.embedding_loader")
    loader.EMBEDDING_MODEL_REMAPPING.setdefault("qwen3_vl", "qwen3_vl_embedding")


def main():
    watch_parent()
    import os
    if os.environ.get("DIAL_MODEL_ENGINE") == "mlx-vlm-embedding":
        try:
            from mlx_vlm import server
        except ModuleNotFoundError as error:
            if error.name == "mlx_vlm":
                raise RuntimeError("Local image embeddings require MLX-VLM in Dial's Python runtime; run dial setup") from error
            raise
        install_embedding_remapping()
        server.main()
        return
    if os.environ.get("DIAL_MODEL_ENGINE") == "mlx-vlm":
        try:
            from mlx_vlm import server
        except ModuleNotFoundError as error:
            if error.name == "mlx_vlm":
                raise RuntimeError("Local vision requires MLX-VLM in Dial's Python runtime; run dial setup") from error
            raise
        install_vision_progress(server)
        install_vision_cache_policy(server)
        install_vision_thinking_control(server)
        install_vision_stats(server)
        from dial_steering import install_vision_server
        specification = os.environ.get("DIAL_STEERING_SPEC", "")
        install_vision_server(server, json.loads(specification) if specification else None)
        server.main()
        return
    install_lm_remapping()
    from mlx_lm import server
    install_horizon_kv(server)
    # The pinned server has no formatter factory parameter; replace this single protocol boundary.
    server.ToolCallFormatter = ToolCallFormatter
    if tool_grammar_enabled(os.environ):
        install_tool_grammar(server)
    install_thinking_control(server)
    install_stats_endpoint(server)
    install_text_progress(server)  # Inside the native wrapper: progress observes the raw model tokens.
    install_native_tools(server)
    from dial_steering import install_server
    specification=os.environ.get("DIAL_STEERING_SPEC", "")
    install_server(server, json.loads(specification) if specification else None)
    import sys
    if any(arg.startswith("--draft-model") for arg in sys.argv[1:]):
        print("dial: speculative decoding enabled; tool grammar is disabled and thinking control uses committed-stream guarding", file=sys.stderr, flush=True)
    server.main()


if __name__ == "__main__":
    main()
