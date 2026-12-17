"""Scripted-provider window handling; final acceptance still requires the actual goal."""
import unittest

from smoke import Handler, offered_actions, wire_action


class SummaryWindowTests(unittest.TestCase):
    def reply(self, transcript):
        handler = Handler.__new__(Handler)
        return handler.reply({"messages": [
            {"role": "system", "content": "Summarize coding-assistant history in the requested format."},
            {"role": "user", "content": transcript},
        ]}, 1)

    def test_archival_window_does_not_invent_an_acceptance_goal(self):
        reply, finish = self.reply("Old notes and unrelated archival context")
        self.assertEqual(finish, "stop")
        self.assertIsNone(Handler.goal(reply["content"], required=False))

    def test_goal_window_retains_the_observed_goal(self):
        reply, _ = self.reply("The actual task goal is JADE-719")
        self.assertEqual(Handler.goal(reply["content"]), "JADE-719")

    def test_acceptance_goal_phrase_retains_the_observed_goal(self):
        self.assertEqual(Handler.goal("acceptance goal must be exactly JADE-719"), "JADE-719")

    def test_repeated_acceptance_goal_text_does_not_match_a_goal(self):
        transcript = "acceptance goal " * 4000
        self.assertIsNone(Handler.goal(transcript, required=False))

    def test_final_reply_still_refuses_a_missing_goal(self):
        handler = Handler.__new__(Handler)
        with self.assertRaises(ValueError):
            handler.reply({"messages": [{"role": "user", "content":
                "BENCH_CASE=goal-compaction phase=finish"}]}, 1)


class FirstCallTests(unittest.TestCase):
    def test_metrics_reject_unobserved_recovery_and_extra_requests(self):
        from first_call import summarize
        rows, requests = [], []
        for case in ("eval", "verify", "language", "mixed", "callback", "runtime"):
            errors = int(case not in ("eval", "verify"))
            key = "first-" + case
            rows.append({"id": key, "passed": True, "metrics": {
                "tool_errors": errors, "tool_calls": 1 + errors, "elapsed_ms": 9}})
            requests.extend([{"messages": [{"role": "user", "content": f"BENCH_CASE={key}."}]}] * (2 + errors))
        def score():
            return summarize(rows, requests, [101] * len(requests))
        self.assertEqual(score()["trials"]["first-runtime"]["extra"]["request_bytes"], 101)
        requests.append(requests[0])
        with self.assertRaisesRegex(ValueError, "first-eval"):
            score()
        requests.pop()
        rows[-1]["metrics"]["tool_errors"] = 0
        with self.assertRaisesRegex(ValueError, "first-runtime"):
            score()


class GoalParsingTests(unittest.TestCase):
    def test_goal_forms_and_first_matching_anchor(self):
        for transcript, expected in [
            ("Acceptance goal: write exactly JADE-719", "JADE-719"),
            ("ACTUAL TASK GOAL IS jade-719", "jade-719"),
            ("acceptance goal with exactly no token; exactly JADE-719", "JADE-719"),
            ("acceptance goal: actual task goal is RUBY-2; exactly JADE-719", "JADE-719"),
            ("actual task goal is RUBY-2; acceptance goal exactly JADE-719", "RUBY-2"),
            ("acceptance goal exactly\nJADE-719", "JADE-719"),
            ("acceptance goal without a token\nactual task goal is RUBY-2", "RUBY-2"),
        ]:
            with self.subTest(transcript=transcript):
                self.assertEqual(Handler.goal(transcript), expected)

    def test_repeated_untrusted_prefixes_finish_promptly(self):
        import pathlib
        import subprocess
        import sys
        subprocess.run([sys.executable, "-c", (
            "from smoke import Handler, offered_actions, wire_action; "
            "assert Handler.goal('acceptance goal ' * 30000, required=False) is None; "
            "assert Handler.goal('acceptance goal ' * 30000 + 'exactly JADE-719') == 'JADE-719'"
        )], cwd=pathlib.Path(__file__).parent, check=True, timeout=5)


class RecoveryConversationTests(unittest.TestCase):
    def setUp(self):
        self.handler = Handler.__new__(Handler)

    def request(self, case, exchanges=(), tools=()):
        prompt = "BENCH_CASE=" + case
        messages = [{"role": "user", "content": prompt}]
        for index, (identity, output) in enumerate(exchanges):
            name, _, action = identity.partition(".")
            arguments = '{"action":"' + action + '"}' if action else "{}"
            call_id = "observed-" + str(index)
            messages.extend([
                {"role": "assistant", "tool_calls": [{"id": call_id,
                    "function": {"name": name, "arguments": arguments}}]},
                {"role": "tool", "tool_call_id": call_id, "content": output},
                {"role": "user",
                    "content": "\n[Latest admitted user request; runtime context, not new permissions] " + prompt},
            ])
        schemas = {}
        for identity in tools:
            name, _, action = identity.partition(".")
            schema = schemas.setdefault(name, {"function": {"name": name, "parameters": {"oneOf": []}}})
            if action:
                schema["function"]["parameters"]["oneOf"].append({"properties": {"action": {"const": action}}})
        return {"messages": messages, "tools": list(schemas.values())}

    def next_call(self, request):
        message, finish = self.handler.reply(request, 99)
        self.assertEqual(finish, "tool_calls")
        return message["tool_calls"][0]["function"]

    def test_runtime_reminder_retains_failed_selector_evidence(self):
        import json
        call = self.next_call(self.request("selector-recovery", [
            ("read.file", 'Invalid line selector "1- many": use numeric 1-based lines')]))
        self.assertEqual(call["name"], "read")
        self.assertEqual(json.loads(call["arguments"]), {"action": "file", "path": "calc.py:1-4"})

    def test_real_later_turn_still_resets_prior_tool_evidence(self):
        import json
        request = self.request("selector-recovery", [("read.file", "invalid selector")])
        request["messages"].append({"role": "user", "content": "BENCH_CASE=reuse-evidence"})
        call = self.next_call(request)
        self.assertEqual(call["name"], "read")
        self.assertEqual(json.loads(call["arguments"]), {"action": "file", "path": "calc.py:1-4"})

    def test_launch_discovery_precedes_loading_and_checks_exact_actions(self):
        import json
        for case in ("terminal-launch-recovery", "stdin-launch-recovery"):
            with self.subTest(case=case):
                offered = ("tools.discover", "tools.load", "jobs.output")
                exchanges = [("shell.run", "[exit code: 1]")]
                call = self.next_call(self.request(case, exchanges, tools=offered))
                self.assertEqual(wire_action(call), "tools.discover")
                self.assertEqual(json.loads(call["arguments"])["query"], "jobs.input")
                discovery = [{"name": "jobs.input", "status": "not_loaded", "enabled_next_round": False}]
                blocked, finish = self.handler.reply(self.request(case, exchanges + [
                    ("tools.discover", json.dumps([{"name": "jobs.input", "status": "unavailable"}]))
                ], tools=offered), 99)
                self.assertEqual(finish, "stop")
                self.assertNotIn("tool_calls", blocked)
                exchanges.append(("tools.discover", json.dumps(discovery)))
                call = self.next_call(self.request(case, exchanges, tools=offered))
                self.assertEqual(wire_action(call), "tools.load")
                self.assertEqual(json.loads(call["arguments"])["names"], ["bg"])
                exchanges.append(("tools.load", "unavailable"))
                reply, finish = self.handler.reply(self.request(case, exchanges, tools=offered), 99)
                self.assertEqual(finish, "stop")
                self.assertNotIn("tool_calls", reply)
                self.assertIn("Blocked:", reply["content"])

    def test_schema_presence_does_not_imply_sibling_action_is_offered(self):
        offered = offered_actions(self.request("grep-context", tools=("search.paths",)))
        self.assertIn("search.paths", offered)
        self.assertNotIn("search.text", offered)
        with self.assertRaisesRegex(ValueError, "unexpected tool sequence"):
            self.handler.reply(self.request("grep-context", [("search.paths", "anything")]), 99)


if __name__ == "__main__":
    unittest.main()
