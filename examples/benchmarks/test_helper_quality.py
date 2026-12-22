"""Offline grading and loopback request regressions; never contact a server."""

from contextlib import redirect_stderr, redirect_stdout
import io
import json
from pathlib import Path
import sys
import unittest
from unittest.mock import patch

with patch.object(sys, 'path', [str(Path(__file__).resolve().parent), *sys.path]):
    import helper_quality as quality


class HelperQualityTests(unittest.TestCase):
    def test_grade(self):
        expected = {"path": "new", "owner": None}
        for content, passed, retained, unsupported in [
            ('{"owner":null,"path":"new"}', True, 1, 0),
            ('{"path":"old","owner":"Sam"}', False, 0, 2),
            ('{"path":"new","owner":null,"extra":"yes"}', False, 1, 1),
            ('{"path":"new"}', False, 1, 0),
            ('{"path":"old","path":"new","owner":null}', False, 0, None),
            ('{"path": ["new"]}', False, 0, None),
            ('not json', False, 0, None),
        ]:
            with self.subTest(content=content):
                self.assertEqual(quality.grade(content, expected), {
                    "passed": passed, "valid_object": unsupported is not None,
                    "facts": 1, "retained": retained, "unsupported": unsupported,
                })

    @patch("helper_quality.request")
    def test_unloaded_model_never_gets_chat_request(self, request):
        request.return_value = {"data": [{"type": "llm", "id": "private-id", "state": "not-loaded"}]}
        with redirect_stderr(io.StringIO()) as error, self.assertRaises(SystemExit) as failure:
            quality.main(["--model", "private-id"])
        self.assertEqual(failure.exception.code, 2)
        self.assertNotIn("private-id", error.getvalue())
        request.assert_called_once_with(1234, "/api/v0/models")

    @patch("helper_quality.http.client.HTTPConnection")
    def test_loopback_report(self, connect):
        conn = connect.return_value
        response = conn.getresponse.return_value
        response.status = 200
        for bad in (False, True):
            replies = [json.dumps({"choices": [{"message": {"content": json.dumps(expected)}}]})
                       for _, expected in quality.CASES.values()]
            if bad:
                replies[-1] = json.dumps({"choices": [{"message": {"content": "private-reply"}}]})
            response.read.side_effect = replies
            with redirect_stdout(io.StringIO()) as report:
                status = quality.main(["--port", "4321", "--model", "private-id", "--openai-compatible"])
            self.assertEqual(status, int(bad))
            self.assertNotIn("private", report.getvalue())
            self.assertEqual(set(json.loads(report.getvalue())), set(quality.CASES))
        self.assertEqual(connect.call_args.args[:2], ("127.0.0.1", 4321))
        for call in conn.request.call_args_list:
            method, path, body, headers = call.args
            self.assertEqual((method, path), ("POST", "/v1/chat/completions"))
            self.assertEqual(json.loads(body)["model"], "private-id")
            self.assertNotIn("Authorization", headers)
            self.assertEqual(json.loads(body)["max_tokens"], 512)
            self.assertNotIn("response_format", json.loads(body))

    @patch("helper_quality.request")
    def test_schema_does_not_reveal_answers_or_relax_grading(self, request):
        request.return_value = {"choices": [{"message": {"content": "{}"}}]}
        with redirect_stdout(io.StringIO()):
            status = quality.main(["--openai-compatible", "--model", "test", "--json-schema",
                                   "--max-tokens", "2048"])
        self.assertEqual(status, 1)
        payload = request.call_args_list[0].args[2]
        self.assertEqual(payload["max_tokens"], 2048)
        fmt = payload["response_format"]["json_schema"]
        self.assertTrue(fmt["strict"])
        keys = ["target", "test_result", "next_command", "deployment_id"]
        self.assertEqual(fmt["schema"], {
            "type": "object", "additionalProperties": False, "required": keys,
            "properties": {k: {"type": ["string", "null"]} for k in keys},
        })
