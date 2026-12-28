"""Thinking is redirected inside one completion; answer/tool tokens retain normal sampling."""
import os
import unittest
from pathlib import Path
from types import SimpleNamespace as NS

import dial_server as dial


class Token:
    def __init__(self, value): self.value = value
    def item(self): return self.value


class Tokenizer:
    has_thinking = True
    think_start_tokens = (100,)
    think_end_tokens = (101,)
    def decode(self, tokens): return "x" * len(tokens)


def controller(tokens, initial="reasoning", max_bytes=10000, max_seconds=0, max_tokens=8192,
               tokenizer=None):
    iterator = iter(tokens)
    sampled = []
    def base(_):
        token = next(iterator)
        sampled.append(token)
        return Token(token)
    guard = dial._ThinkingSampler(base, tokenizer or Tokenizer(),
        {"max_bytes": max_bytes, "max_seconds": max_seconds}, initial, max_tokens,
        lambda _, token: Token(token))
    return guard, sampled


class ThinkingTests(unittest.TestCase):
    def test_repeating_reasoning_closes_then_same_completion_produces_action(self):
        block = list(range(8))
        # Base sampling stops exactly when the repetition is recognized, then resumes with the
        # action. The injected token does not consume or execute a partial tool call.
        action = [200, 201, 202, 203]
        guard, sampled = controller(block * 4 + action)
        output = [guard(None).item() for _ in range(37)]
        self.assertEqual(output, block * 4 + [101] + action)
        self.assertEqual(sampled, block * 4 + action)
        self.assertFalse(guard.thinking)

    def test_choice_trace_records_probabilities_and_flushes_on_redirect(self):
        import json, tempfile
        tok = Tokenizer()
        tok.eos_token_ids = (200,)
        trace = dial._ChoiceTrace(tok, prompt_tokens=[10, 11, 12], metadata={"kv_bits": 4}, ring_size=4)
        scores = [-5.0] * 210
        scores[1] = 2.0
        scores[101] = 1.0  # </think> runner-up at rank 2
        scores[200] = -1.0
        with tempfile.TemporaryDirectory() as tmp:
            guard = dial._ThinkingSampler(
                lambda _: Token(1), tok, {"max_bytes": 2, "max_seconds": 0}, "reasoning", 100,
                lambda _, t: Token(t), trace=trace, trace_dir=tmp,
            )
            for _ in range(4):
                guard(scores)
            self.assertIsNotNone(trace.flushed_path)
            saved = json.loads(Path(trace.flushed_path).read_text())
            self.assertEqual(saved["prompt_tokens"], [10, 11, 12])
            self.assertEqual(saved["metadata"]["kv_bits"], 4)
            self.assertEqual(saved["redirect_reason"], "max_bytes")
            self.assertTrue(1 <= len(saved["choices"]) <= 4)
            first = saved["choices"][0]
            self.assertEqual(first["token"], 1)
            self.assertEqual(first["think_end"]["rank"], 2)
            self.assertGreater(first["think_end"]["prob"], 0.1)
            self.assertGreater(first["entropy"], 0.0)
            self.assertEqual(len(first["top"]), 5)

    def test_gated_steering_ramps_only_after_repeated_hesitation_and_resets_after_think_end(self):
        import dial_steering as steering
        vocab = {1: "First ", 2: "Actually ", 3: "wait ", 4: "actually ", 5: "let me write ", 101: "</think>", 200: "Answer"}
        class WordTokenizer(Tokenizer):
            def decode(self, tokens): return "".join(vocab.get(t, "") for t in tokens)
        gate = steering.GatedThinkingSteering(max_strength=0.6, min_pivots=2, ramp_pivots=3)
        seq = [1, 2, 3, 4, 5, 101, 200]
        it = iter(seq)
        guard = dial._ThinkingSampler(
            lambda _: Token(next(it)), WordTokenizer(),
            {"max_bytes": 10000, "max_seconds": 0}, "reasoning", 1000,
            lambda _, t: Token(t), gated_steering=gate,
        )
        strengths = []
        for _ in seq:
            guard(None)
            strengths.append(round(gate.strength, 4))
        # First pivot ("Actually") stays at 0.0; 2nd+ ramp up; </think> and answer snap back to 0.0.
        self.assertEqual(strengths[0], 0.0)
        self.assertEqual(strengths[1], 0.0)
        self.assertGreater(strengths[2], 0.0)
        self.assertGreater(strengths[3], strengths[2])
        self.assertEqual(strengths[4], 0.6)
        self.assertEqual(strengths[5], 0.0)
        self.assertEqual(strengths[6], 0.0)

    def test_prefill_and_unique_reasoning_are_not_mistaken_for_a_loop(self):
        guard, _ = controller(range(90))
        guard.clock = lambda: 10000  # No constructor-time deadline includes model loading.
        self.assertEqual([guard(None).item() for _ in range(90)], list(range(90)))
        self.assertFalse(guard.redirected)

    def test_gpu_wait_before_the_first_token_does_not_consume_thinking_time(self):
        guard, _ = controller([1, 200], max_seconds=2)
        now = [0]
        base = guard.sampler
        def slow_prefill(scores):
            now[0] = 100
            return base(scores)
        guard.sampler = slow_prefill
        guard.clock = lambda: now[0]
        self.assertEqual(guard(None).item(), 1)
        self.assertEqual(guard.started, 100)
        self.assertEqual(guard(None).item(), 200)
        self.assertFalse(guard.redirected)

    def test_repetition_detection_does_not_depend_on_token_chunk_alignment(self):
        block = list(range(21))
        guard, _ = controller(block * 4 + [200])
        self.assertEqual([guard(None).item() for _ in range(86)], block * 4 + [101, 200])

    def test_bytes_and_time_close_thinking_without_stopping_answer(self):
        guard, _ = controller([1, 2, 3, 200], max_bytes=3)
        self.assertEqual([guard(None).item() for _ in range(5)], [1, 2, 3, 101, 200])
        guard, _ = controller([1, 200], max_seconds=2)
        now = [100]
        guard.clock = lambda: now[0]
        self.assertEqual(guard(None).item(), 1)
        now[0] = 102
        self.assertEqual(guard(None).item(), 101)
        self.assertEqual(guard(None).item(), 200)

    def test_output_budget_reserves_space_for_action(self):
        guard, _ = controller([1, 2, 3, 4, 200, 201, 202], max_tokens=8)
        self.assertEqual([guard(None).item() for _ in range(8)], [1, 2, 3, 4, 101, 200, 201, 202])

    def test_separate_thinking_spans_share_the_byte_allowance(self):
        guard, _ = controller([1, 2, 101, 200, 100, 3, 201], max_bytes=3)
        self.assertEqual([guard(None).item() for _ in range(8)], [1, 2, 101, 200, 100, 3, 101, 201])

    def test_repeated_answer_and_tool_arguments_are_not_changed(self):
        tokens = [100, 1, 101] + list(range(8)) * 10
        guard, _ = controller(tokens, initial="normal")
        self.assertEqual([guard(None).item() for _ in tokens], tokens)
        self.assertFalse(guard.redirected)

    def test_multi_token_markers_close_in_order_and_cannot_restart_overthinking(self):
        tokenizer = Tokenizer()
        tokenizer.think_start_tokens = (100, 102)
        tokenizer.think_end_tokens = (101, 103)
        guard, _ = controller([1, 200, 100, 102, 201], max_bytes=1, tokenizer=tokenizer)
        self.assertEqual([guard(None).item() for _ in range(9)],
                         [1, 101, 103, 200, 100, 102, 101, 103, 201])

    def test_hesitation_loop_closes_cleanly_at_paragraph_boundary_and_flushes_trace(self):
        import json, tempfile
        vocab = {
            1: "Checking ", 2: "Actually, ", 3: "wait, ", 4: "let me double-check ",
            5: "still thinking ", 6: "done.\n\n", 7: "Actually ", 101: "</think>", 200: "Final answer."
        }
        class WordTokenizer(Tokenizer):
            eos_token_ids = (200,)
            def decode(self, tokens): return "".join(vocab.get(t, "") for t in tokens)
        # First cluster has 3 hesitation words back-to-back -> counts as only 1 spaced pivot.
        # Second spaced pivot crosses threshold=2, finishes its paragraph ("still thinking done.\n\n"),
        # then closes </think> right before the next "Actually " and lets "Final answer." emit.
        seq = [2, 3, 4, 1, 1, 1, 1, 2, 5, 6, 200]
        it = iter(seq)
        tok = WordTokenizer()
        trace = dial._ChoiceTrace(tok, prompt_tokens=[10], metadata={"kv_bits": 4}, ring_size=16)
        scores = [-5.0] * 210
        scores[2] = 2.0
        scores[101] = 0.0
        with tempfile.TemporaryDirectory() as tmp:
            guard = dial._ThinkingSampler(
                lambda _: Token(next(it)), tok,
                {"max_bytes": 10000, "max_seconds": 0, "max_hesitation_pivots": 2, "hesitation_spacing": 4},
                "reasoning", 1000, lambda _, t: Token(t), trace=trace, trace_dir=tmp,
            )
            out = [guard(scores).item() for _ in range(len(seq) + 1)]
            self.assertEqual(out, [2, 3, 4, 1, 1, 1, 1, 2, 5, 6, 101, 200])
            self.assertEqual(guard.hesitation_pivots, 2)
            self.assertTrue(guard.redirected)
            self.assertFalse(guard.thinking)
            self.assertIsNotNone(trace.flushed_path)
            saved = json.loads(Path(trace.flushed_path).read_text())
            self.assertEqual(saved["redirect_reason"], "hesitation_loop")

    def test_hesitation_closing_respects_disabled_threshold_and_productive_checks(self):
        vocab = {1: "work ", 2: "Wait, ", 3: "Actually, ", 4: "done.\n\n", 101: "</think>", 200: "Answer"}
        class WordTokenizer(Tokenizer):
            def decode(self, tokens): return "".join(vocab.get(t, "") for t in tokens)
        # Productive turn with only 2 spaced pivots stays untouched under default threshold (6).
        seq = [1, 2, 1, 1, 1, 1, 3, 4, 101, 200]
        it = iter(seq)
        guard = dial._ThinkingSampler(
            lambda _: Token(next(it)), WordTokenizer(),
            {"max_bytes": 10000, "max_seconds": 0, "hesitation_spacing": 4},
            "reasoning", 1000, lambda _, t: Token(t),
        )
        self.assertEqual([guard(None).item() for _ in seq], seq)
        self.assertFalse(guard.redirected)
        # Explicitly disabling (max_hesitation_pivots=0) never closes on hesitation.
        it2 = iter([2, 1, 1, 1, 1, 3, 4, 101, 200])
        guard2 = dial._ThinkingSampler(
            lambda _: Token(next(it2)), WordTokenizer(),
            {"max_bytes": 10000, "max_seconds": 0, "max_hesitation_pivots": 0, "hesitation_spacing": 4},
            "reasoning", 1000, lambda _, t: Token(t),
        )
        self.assertEqual([guard2(None).item() for _ in range(9)], [2, 1, 1, 1, 1, 3, 4, 101, 200])
        self.assertFalse(guard2.redirected)

    def test_post_redirect_eos_guard_masks_eos_until_real_answer_starts(self):
        vocab = {1: "x", 2: "\n", 3: "Answer", 101: "</think>", 200: "<eos>"}
        class EosTokenizer(Tokenizer):
            eos_token_ids = (200,)
            def decode(self, tokens): return "".join(vocab.get(t, "") for t in tokens)
        seen_eos_scores = []
        def greedy(scores):
            seen_eos_scores.append(scores[200])
            best = max(range(len(scores)), key=lambda i: scores[i])
            return Token(best)
        guard = dial._ThinkingSampler(
            greedy, EosTokenizer(), {"max_bytes": 1, "max_seconds": 0}, "reasoning", 100,
            lambda _, t: Token(t),
        )
        # Step 1: emits 1 ("x") -> hits max_bytes=1
        s1 = [-5.0] * 210; s1[1] = 2.0
        self.assertEqual(guard(s1).item(), 1)
        # Step 2: forced </think> (101), arms EOS guard
        self.assertEqual(guard(s1).item(), 101)
        # Step 3: model tries to emit <eos> (200) right after </think>; guard masks EOS so it picks "\n" (2)
        s3 = [-5.0] * 210; s3[200] = 5.0; s3[2] = 1.0
        self.assertEqual(guard(s3).item(), 2)
        self.assertLess(seen_eos_scores[-1], -1e8)
        # Step 4: model emits real answer token "Answer" (3) -> clears EOS guard
        s4 = [-5.0] * 210; s4[200] = 5.0; s4[3] = 1.0
        self.assertEqual(guard(s4).item(), 3)
        self.assertLess(seen_eos_scores[-1], -1e8)
        # Step 5: now EOS is unmasked and allowed
        s5 = [-5.0] * 210; s5[200] = 5.0; s5[3] = 1.0
        self.assertEqual(guard(s5).item(), 200)
        self.assertEqual(seen_eos_scores[-1], 5.0)

    def test_speculative_thinking_guard_catches_hesitation_loop_on_committed_stream(self):
        import json, tempfile
        vocab = {1: "work ", 2: "Actually, ", 3: "done.\n\n", 101: "</think>"}
        class WordTok(Tokenizer):
            def decode(self, tokens): return "".join(vocab.get(t, "") for t in tokens)
        tok = WordTok()
        trace = dial._ChoiceTrace(tok, prompt_tokens=[1], ring_size=8)
        with tempfile.TemporaryDirectory() as tmp:
            guard = dial._SpeculativeThinkingGuard(
                tok, {"max_bytes": 10000, "max_seconds": 0, "max_hesitation_pivots": 2, "hesitation_spacing": 3},
                "reasoning", 1000, trace=trace, trace_dir=tmp,
            )
            stream = [(2, "Actually, "), (1, "work "), (1, "work "), (1, "work "), (2, "Actually, "), (3, "done.\n\n")]
            reasons = [guard.observe(tid, txt) for tid, txt in stream]
            self.assertEqual(reasons[:-1], [None, None, None, None, None])
            self.assertEqual(reasons[-1], "hesitation_loop")
            self.assertTrue(guard.redirected)
            self.assertIsNotNone(trace.flushed_path)
            saved = json.loads(Path(trace.flushed_path).read_text())
            self.assertEqual(saved["redirect_reason"], "hesitation_loop")


class BoundaryTests(unittest.TestCase):
    def server(self):
        base = lambda _: Token(7)
        class Generator:
            model_provider = NS(draft_model=None, is_distributed=False)
            def _tokenize(self, tokenizer, request, args):
                return [], [], [], "reasoning"
            def generate(self, request, args, progress_callback=None):
                self._tokenize(Tokenizer(), request, args)
                return server._make_sampler(args, Tokenizer())
        class Handler:
            def __init__(self, body): self.body = body
            def handle_completion(self):
                self.args = NS(max_tokens=100)
                return Generator().generate(None, self.args)
        server = NS(APIHandler=Handler, ResponseGenerator=Generator,
                    _make_sampler=lambda *a: base)
        return server, base

    def test_limits_cross_gpu_queue_and_do_not_leak_to_other_requests(self):
        server, base = self.server()
        dial.install_thinking_control(server)
        dial.install_thinking_control(server)
        handler = server.APIHandler({"dial_reasoning": {"max_bytes": 12, "max_seconds": 0}})
        controlled = handler.handle_completion()
        self.assertIsInstance(controlled, dial._ThinkingSampler)
        self.assertEqual(controlled.max_bytes, 12)
        self.assertIs(server.APIHandler({}).handle_completion(), base)
        self.assertIs(server.ResponseGenerator().generate(None, NS(max_tokens=100)), base)

    def test_bad_limits_and_speculative_or_distributed_decoders_use_fallback(self):
        server, base = self.server()
        dial.install_thinking_control(server)
        for limits in [None, {}, {"max_bytes": True, "max_seconds": 0},
                       {"max_bytes": 1, "max_seconds": float("nan")},
                       {"max_bytes": 1, "max_seconds": -1}]:
            self.assertIs(server.APIHandler({"dial_reasoning": limits}).handle_completion(), base)
        valid = {"max_bytes": 12, "max_seconds": 0}
        for provider in [NS(draft_model=object()), NS(is_distributed=True)]:
            server.ResponseGenerator.model_provider = provider
            self.assertIs(server.APIHandler({"dial_reasoning": valid}).handle_completion(), base)


@unittest.skipUnless(os.environ.get("DIAL_THINKING_TOKENIZER"), "optional real MLX/tokenizer check")
class MlxTests(unittest.TestCase):
    def test_pinned_sampler_and_text_parser_preserve_a_complete_tool_call(self):
        import mlx.core as mx
        from mlx_lm import server
        from mlx_lm.generate import TextStateMachine, make_text_state_machine
        from mlx_lm.tokenizer_utils import load
        tokenizer = load(Path(os.environ["DIAL_THINKING_TOKENIZER"]), {"trust_remote_code": False})
        dial.install_thinking_control(server)
        args = NS(sampling=NS(temperature=0, top_p=1, top_k=0, min_p=0,
                              xtc_probability=0, xtc_threshold=0), max_tokens=8192,
                  _dial_thinking_limits={"max_bytes":10000, "max_seconds":0},
                  _dial_thinking_supported=True, _dial_initial_state="reasoning")
        sampler = server._make_sampler(args, tokenizer)
        loop = tokenizer.encode("self.bullet.set_linear_velocity(Point(0, 0, 0))\n", add_special_tokens=False)
        action = "<tool_call>\n<function=read>\n<parameter=path>\ngame.py\n</parameter>\n</function>\n</tool_call>"
        action_tokens = tokenizer.encode(action, add_special_tokens=False)
        base_tokens = loop * 4 + action_tokens
        # HF vocab_size excludes added markers, but model logits must include them.
        logit_width = max(tokenizer.get_vocab().values()) + 1
        self.assertLess(max(base_tokens + list(tokenizer.think_end_tokens)), logit_width)
        output = []
        index = 0
        while index < len(base_tokens):
            scores = mx.full((1, logit_width), -100.0)
            scores[:, base_tokens[index]] = 0.0
            forced = bool(sampler.closing) or sampler.redirected and sampler.thinking
            token = sampler(scores).item()
            output.append(token)
            # The first forced marker is recognized by its id; it is absent from the script.
            if not forced and token != tokenizer.think_end_tokens[0]:
                index += 1
        self.assertTrue(sampler.redirected)
        self.assertFalse(sampler.thinking)
        self.assertEqual(output[-len(action_tokens):], action_tokens)
        self.assertEqual(output[len(loop) * 4:len(loop) * 4 + len(tokenizer.think_end_tokens)],
                         list(tokenizer.think_end_tokens))
        state = make_text_state_machine(tokenizer).make_state("reasoning")
        tool_text = ""
        for token in output:
            state, text, phase = TextStateMachine.step(state, tokenizer.decode([token]))
            if phase == "tool": tool_text += text
        tools = [{"type":"function", "function":{"name":"read", "parameters":{
            "type":"object", "properties":{"path":{"type":"string"}}}}}]
        parsed = tokenizer.tool_parser(tool_text, tools)
        self.assertEqual(parsed["name"], "read")
        self.assertEqual(parsed["arguments"], {"path":"game.py"})


if __name__ == "__main__":
    unittest.main()
