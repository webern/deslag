"""Tests for the labelling runner, offline: a fake transport stands in for OpenRouter and a fake
`deslag-gold` for the validator, so no key, no network and no build is needed. One end-to-end test
runs the real `deslag-gold` over a hand-made skeleton, and is skipped when it is not built.

Every sample here is made in a temporary directory from invented sentences; nothing reads the gold
sets or the corpus.
"""

import contextlib
import copy
import email.utils
import glob
import hashlib
import http.server
import io
import json
import multiprocessing
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import threading
import time
import unittest
import unittest.mock

import confine
import guard
import label
import ledger
import openrouter

LISTING = {
    "data": {
        "id": "x/y",
        "endpoints": [
            {
                "tag": "host/fp8", "provider_name": "Host", "quantization": "fp8",
                "model_version": "2026-09-30",
                "pricing": {"prompt": "0.000001", "completion": "0.000002"},
                "supported_parameters": ["max_tokens", "temperature", "reasoning"],
            },
            {
                "tag": "bare", "provider_name": "Bare", "quantization": "unknown",
                "pricing": {"prompt": "0.000001", "completion": "0.000002"},
                "supported_parameters": ["max_tokens"],
            },
        ],
    }
}

# The commit the tests' runs are made at: a clean one, whatever the state of the checkout they run in,
# since a part of a draw is labelled only at a clean commit.
COMMIT = "c0" * 20

# What voters.json says of each model's licence; a run copies it into its record.
LICENSED = {"license": "MIT", "license_url": "https://example.org/card", "license_checked": "2026-10-01"}

CONFIG = {
    "voters": ["one", "two"],
    "adjudicator": "judge",
    "settings": {"batch_size": 2, "per_part": 60, "retries": 2, "http_attempts": 3, "timeout_s": 5},
    "models": {
        "one": {"model": "x/one", "provider": "host/fp8", "quantizations": ["fp8"], "temperature": 0,
                "reasoning": {"enabled": False}, "max_tokens": 1000, **LICENSED},
        "two": {"model": "x/two", "provider": "bare", "temperature": None, "reasoning": None, "max_tokens": 1000,
                **LICENSED, "license": "Apache-2.0"},
        "judge": {"model": "x/judge", "provider": "bare", "temperature": None, "reasoning": None, "max_tokens": 1000,
                  **LICENSED, "license": "Terms"},
    },
    "external": {"spacy": {"model": "en-core-web-trf", **LICENSED}},
}

SENTENCES = [("d1", ["Run", "it", "now", "."]), ("d2", ["Files", "are", "ready", "."]),
             ("d3", ["Build", "first", "."])]


def skeleton():
    out = "# exam.tokens = deslag\n# exam.from = dev\n"
    for sent_id, forms in SENTENCES:
        out += f"# sent_id = {sent_id}\n# exam.context = prose\n# text = {' '.join(forms)}\n"
        for index, form in enumerate(forms, 1):
            kind = "Punctuation" if form == "." else "Word"
            out += f"{index}\t{form}\t_\t_\t_\t_\t_\t_\t_\tKind={kind}\n"
        out += "\n"
    return out


def good_line(sent_id, forms):
    return f"{sent_id}: " + " ".join("_" if form == "." else "N.s" for form in forms)


def batch_line(sent_id, forms):
    return f"{sent_id}: " + " ".join(f"{i} {f if f != '.' else '[.]'}" for i, f in enumerate(forms, 1))


class FakeGold:
    """The five stages of deslag-gold the runner calls, with the behaviour the runner relies on."""

    def __init__(self):
        self.calls = []
        self.dispute = ["d1.2", "d2.3"]
        self.already = {}
        self.trains = None

    def batches(self, directory, size):
        self.calls.append("batches")
        for number in range(0, len(SENTENCES), size):
            text = "".join(batch_line(*sent) + "\n" for sent in SENTENCES[number : number + size])
            label.write(os.path.join(directory, "batches", f"batch-{number // size + 1:02d}.txt"), text)

    def read_tags(self, directory, name, run, files):
        self.calls.append(("read_tags", name, run, [os.path.basename(f) for f in files]))
        counts = {sent_id: len(forms) for sent_id, forms in SENTENCES}
        good, bad = {}, []
        for path in files:
            for line in label.read(path).splitlines():
                sent_id, _, rest = line.partition(":")
                if sent_id not in counts:
                    bad.append(("-", "not a sentence"))
                elif len(rest.split()) == counts[sent_id]:
                    good.setdefault(sent_id, line)
                elif sent_id not in good:
                    bad.append((sent_id, f"{len(rest.split())} codes for {counts[sent_id]} tokens"))
        bad = [(sent_id, why) for sent_id, why in bad if sent_id not in good]
        label.write(os.path.join(directory, "tags", f"{name}.conllu"),
                    "".join(f"# sent_id = {i}\n# Runs = {run}\n\n" for i in good))
        label.write(os.path.join(directory, "tags", f"{name}.problems.tsv"),
                    "sent_id\tproblem\n" + "".join(f"{i}\t{w}\n" for i, w in bad))
        label.write(os.path.join(directory, "tags", f"{name}.retry.txt"),
                    "".join(batch_line(*s) + "\n" for s in SENTENCES if s[0] not in good))

    def merge(self, directory, into, voters, per_part, settled=None, same_votes=False, min_voters=None,
              trains="no"):
        self.calls.append(("merge", into, list(voters)))
        self.min_voters = min_voters
        self.merge_trains = trains
        self.settled_path = settled
        self.same_votes = same_votes
        already = set()
        if settled:
            already = {line.split("\t")[0] for line in label.read(settled).splitlines()[1:]}
        self.already[into] = already
        rows = "".join(f"{item}\t{item.split('.')[0]}\n" for item in self.dispute)
        folder = os.path.join(directory, into)
        for name in os.listdir(folder) if os.path.isdir(folder) else []:
            if name.startswith("worklist"):
                os.remove(os.path.join(folder, name))
        label.write(os.path.join(folder, "worklist.tsv"), "item\tsent_id\n" + rows)
        asked = [item for item in self.dispute if item not in already]
        if asked:
            slots = "".join(f"{item}: \n" for item in asked)
            label.write(os.path.join(folder, "worklist-01.txt"), f"Adjudicate.\n\nSlots:\n{slots}")
        return "agreement text"

    def read_answers(self, directory, into, run, files, per_part):
        self.calls.append(("read_answers", into, run))
        already = self.already.get(into, set())
        answered = {}
        for path in files:
            for line in label.read(path).splitlines():
                item, _, rest = line.partition(":")
                if item in self.dispute and "|" in rest and item not in answered and item not in already:
                    answered[item] = rest
        open_items = [item for item in self.dispute if item not in answered and item not in already]
        folder = os.path.join(directory, into)
        for name in os.listdir(folder):
            if name.startswith("adjudicated.retry-"):
                os.remove(os.path.join(folder, name))
        label.write(os.path.join(folder, "adjudicated.problems.tsv"),
                    "item\tproblem\n" + "".join(f"{i}\tno answer\n" for i in open_items))
        label.write(os.path.join(folder, "adjudicated.tsv"),
                    "item\tanswer\trun\n" + "".join(
                        f"{i}\t{answered.get(i, 'settled earlier')}\t{run or 'earlier'}\n"
                        for i in self.dispute if i not in open_items))
        if open_items:
            slots = "".join(f"{item}: \n" for item in open_items)
            label.write(os.path.join(folder, "adjudicated.retry-01.txt"), f"Adjudicate.\n\nSlots:\n{slots}")

    def finish(self, directory, into, trains="no", leave_open=False):
        self.calls.append(("finish", into))
        self.trains = trains
        self.left_open = leave_open
        label.write(os.path.join(directory, into, "labelled.conllu"), "labelled\n")
        return "wrote labelled"


class FakeTransport:
    """Stands in for OpenRouter: replies from `responder(body)`, and keeps every request."""

    def __init__(self, responder, listing=LISTING):
        self.responder = responder
        self.listing = listing
        self.posts = []
        self.gets = []
        self.keys = []

    def get(self, url, timeout):
        self.gets.append(url)
        return copy.deepcopy(self.listing)

    def post(self, url, body, key, timeout):
        self.posts.append(body)
        self.keys.append(key)
        response = self.responder(body, len(self.posts))
        response.setdefault("model", body["model"])
        return response


def chat(content, provider="Bare", cost=0.001, prompt=100, completion=20, reasoning=0, finish="stop"):
    return {
        "id": "gen-1", "provider": provider,
        "choices": [{"message": {"content": content}, "finish_reason": finish}],
        "usage": {"prompt_tokens": prompt, "completion_tokens": completion, "cost": cost,
                  "completion_tokens_details": {"reasoning_tokens": reasoning}},
    }


def asked_ids(body):
    """The sentence ids a request's batch asks about."""
    user = body["messages"][1]["content"]
    return re.findall(r"^(d\d+): 1 ", user, re.M)


PROVIDERS = {"host/fp8": "Host", "bare": "Bare", "alt/fp8": "Alt", "alt2/bf16": "Alt2", "low/int4": "Low"}

# LISTING with other endpoints of the same model: one as precise as host/fp8, one more precise, and one less.
WIDE_LISTING = copy.deepcopy(LISTING)
for _tag, _name, _quantization in (("alt/fp8", "Alt", "fp8"), ("alt2/bf16", "Alt2", "bf16"), ("low/int4", "Low", "int4")):
    WIDE_LISTING["data"]["endpoints"].append({
        "tag": _tag, "provider_name": _name, "quantization": _quantization,
        "pricing": {"prompt": "0.000001", "completion": "0.000002"},
        "supported_parameters": ["max_tokens", "temperature", "reasoning"],
    })


def with_fallbacks(**fallbacks):
    """CONFIG with `provider_fallback` lists on the named models, whose `quantizations` (where they
    have any) are widened to fp8 and bf16, so that a bf16 alternative of an fp8 pin is allowed."""
    config = copy.deepcopy(CONFIG)
    for name, tags in fallbacks.items():
        config["models"][name]["provider_fallback"] = tags
        if config["models"][name].get("quantizations"):
            config["models"][name]["quantizations"] = ["fp8", "bf16"]
    return config


def tolerant(share=0.5, config=None):
    """CONFIG, or `config`, that lets `share` of a run's sentences abstain before it fails: the fixture
    has three sentences, and one abstaining is a third of them."""
    config = copy.deepcopy(config or CONFIG)
    config["settings"]["abstain_limit"] = share
    return config


def priced(cost):
    """A responder that answers every sentence rightly, and bills `cost` for the call."""

    def respond(body, _count):
        response = answer_all(body)
        response["usage"]["cost"] = cost
        return response

    return respond


def answer_all(body, _count=0):
    """Right answers to every sentence the request asks, from the provider it pins."""
    lines = "\n".join(good_line(i, dict(SENTENCES)[i]) for i in asked_ids(body))
    return chat(lines, provider=PROVIDERS[body["provider"]["order"][0]])


class Base(unittest.TestCase):
    KEY = "sk-test-SECRETVALUE"

    def setUp(self):
        self.root = os.path.realpath(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        self.label_root = os.path.join(self.root, ".label")
        self.dir = os.path.join(self.label_root, "dev")
        label.write(os.path.join(self.dir, "sample.conllu"), skeleton())
        # The ledger and the run ids live in a state directory outside the checkout: here, a temporary
        # one, never the real one.
        self.state = os.path.join(self.root, "state")
        self.saved = {
            name: os.environ.get(name)
            for name in ("OPENROUTER_API_KEY", guard.ROOT_VARIABLE, ledger.STATE_VARIABLE)
        }
        os.environ["OPENROUTER_API_KEY"] = self.KEY
        os.environ[guard.ROOT_VARIABLE] = self.label_root
        os.environ[ledger.STATE_VARIABLE] = self.state
        self.addCleanup(self.restore_environment)
        # What the Make target would write for the gold: here, the fixture's skeleton.
        self.saved_generator = guard.GENERATOR
        self.addCleanup(setattr, guard, "GENERATOR", guard.GENERATOR)
        guard.GENERATOR = lambda name: skeleton().replace("= dev", f"= {name}").encode()
        commit = unittest.mock.patch.object(label, "deslag_commit", return_value=COMMIT)
        commit.start()
        self.addCleanup(commit.stop)
        # A `claude --version` that cannot be read is read again after this pause: none in a test.
        pause = unittest.mock.patch.object(label, "VERSION_PAUSE_S", 0)
        pause.start()
        self.addCleanup(pause.stop)
        self.said = []
        self.slept = []
        self.warned = []

    def restore_environment(self):
        for name, value in self.saved.items():
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value

    def ledger(self):
        return ledger.Ledger(self.state)

    def runner(self, transport, max_usd=10.0, gold=None, config=None, directory=None):
        return label.Runner(
            directory or self.dir, config or CONFIG, label.Prompts(), transport,
            gold or FakeGold(), max_usd, sleep=self.slept.append, say=self.said.append,
            warn=self.warned.append,
        )

    def runs_rows(self):
        lines = label.read(os.path.join(self.dir, "runs.tsv")).splitlines()
        return [dict(zip(lines[0].split("\t"), line.split("\t"))) for line in lines[1:]]


class RequestTests(unittest.TestCase):
    def setUp(self):
        saved = os.environ.get("OPENROUTER_API_KEY")
        self.addCleanup(
            lambda: os.environ.pop("OPENROUTER_API_KEY", None) if saved is None
            else os.environ.__setitem__("OPENROUTER_API_KEY", saved)
        )

    def test_the_body_pins_one_provider_and_caps_the_output(self):
        body = openrouter.request_body(CONFIG["models"]["one"], "system text", "user text")
        self.assertEqual(body["model"], "x/one")
        self.assertEqual(body["max_tokens"], 1000)
        self.assertEqual(body["temperature"], 0)
        self.assertEqual(body["reasoning"], {"enabled": False})
        self.assertEqual(body["usage"], {"include": True})
        self.assertEqual(
            body["provider"],
            {"order": ["host/fp8"], "allow_fallbacks": False, "require_parameters": True,
             "data_collection": "deny", "quantizations": ["fp8"]},
        )
        self.assertEqual([m["role"] for m in body["messages"]], ["system", "user"])

    def test_a_null_temperature_or_reasoning_is_left_out_of_the_body(self):
        body = openrouter.request_body(CONFIG["models"]["judge"], "s", "u")
        self.assertNotIn("temperature", body)
        self.assertNotIn("reasoning", body)
        self.assertNotIn("quantizations", body["provider"])

    def test_the_shipped_config_loads_and_pins_every_voter_to_one_endpoint(self):
        config = label.load_config()
        self.assertEqual(config["voters"], ["deepseek", "qwen", "hy3"])
        self.assertIn("mistral", config["models"], "mistral stays defined: its pilot runs are on record")
        self.assertIn("gemma", config["models"], "gemma stays defined: its runs are on record")
        hy3 = config["models"]["hy3"]
        self.assertEqual(
            (hy3["model"], hy3["provider"], hy3["quantizations"], hy3["temperature"], hy3["reasoning"], hy3["max_tokens"]),
            ("tencent/hy3", "tencent/fp8", ["fp8", "bf16"], 0, {"enabled": False}, 6000))
        self.assertEqual((hy3["license"], hy3["license_url"]), ("Apache-2.0", "https://huggingface.co/tencent/Hy3"))
        self.assertRegex(hy3["license_checked"], r"^\d{4}-\d{2}-\d{2}$")
        for name in [*config["voters"], "claude"]:
            model = config["models"][name]
            self.assertIn("/", model["model"])
        claude = config["models"]["claude"]
        body = openrouter.request_body(claude, "s", "u")
        self.assertNotIn("temperature", body, "the Anthropic route lists no temperature")
        self.assertEqual(body["reasoning"], {"effort": "low"}, "the adjudicator thinks, at low effort")
        self.assertEqual(body["max_tokens"], 16000)
        self.assertIn("default of 1", claude["temperature_note"], "the temperature the API requires is recorded")
        # The adjudicator is Opus, handed to Claude Code subagents through files: no OpenRouter route.
        self.assertEqual(config["adjudicator"], "opus")
        opus = config["models"]["opus"]
        self.assertEqual((opus["model"], opus["provider"], opus["transport"]),
                         ("claude-opus-5-5", "claude-code", "handoff"))
        self.assertTrue(label.is_handoff(opus))
        self.assertFalse(label.is_handoff(claude))

    def test_think_blocks_are_stripped_whole_or_left_open(self):
        self.assertEqual(openrouter.strip_think("<think>hmm</think>\nd1: N.s\n"), ("d1: N.s", True))
        self.assertEqual(openrouter.strip_think("d1: N.s\n<think>cut off"), ("d1: N.s", True))
        self.assertEqual(openrouter.strip_think("d1: N.s"), ("d1: N.s", False))

    def test_everything_up_to_the_last_close_tag_is_dropped_even_without_an_open_tag(self):
        self.assertEqual(openrouter.strip_think("I reason here\nd1: N.p\n</think>\nd1: N.s\n"), ("d1: N.s", True))
        self.assertEqual(openrouter.strip_think("<think>a</think>b</think>\nd1: N.s"), ("d1: N.s", True))
        self.assertEqual(openrouter.strip_think("</think>d1: N.s"), ("d1: N.s", True))

    def test_the_listing_must_hold_the_pinned_endpoint_with_its_quantisation_and_parameters(self):
        one = CONFIG["models"]["one"]
        self.assertEqual(openrouter.pinned_endpoint(LISTING, one)["provider_name"], "Host")
        with self.assertRaisesRegex(openrouter.ApiError, "no endpoint tagged `other`"):
            openrouter.pinned_endpoint(LISTING, {**one, "provider": "other"})
        with self.assertRaisesRegex(openrouter.ApiError, "is fp8, and voters.json pins bf16"):
            openrouter.pinned_endpoint(LISTING, {**one, "quantizations": ["bf16"]})
        with self.assertRaisesRegex(openrouter.ApiError, "does not support temperature, reasoning"):
            openrouter.pinned_endpoint(LISTING, {**one, "provider": "bare", "quantizations": None})

    def test_a_reply_from_another_provider_is_an_error(self):
        endpoint = LISTING["data"]["endpoints"][0]
        reply = openrouter.parse_reply(chat("x", provider="Elsewhere"))
        with self.assertRaises(openrouter.ProviderMismatch):
            openrouter.check_provider(reply, endpoint)
        openrouter.check_provider(openrouter.parse_reply(chat("x", provider="host")), endpoint)

    def test_the_model_a_reply_names_must_be_the_pinned_one_or_a_dated_version_of_it(self):
        endpoint = LISTING["data"]["endpoints"][0]

        def named(model):
            response = chat("x", provider="Host")
            response["model"] = model
            return openrouter.parse_reply(response)

        openrouter.check_provider(named("x/one"), endpoint, "x/one")
        openrouter.check_provider(named("x/one-20261001"), endpoint, "x/one")
        openrouter.check_provider(named("x/one:free"), endpoint, "x/one")
        for wrong in ("x/other", "x/one2", None, ""):
            with self.assertRaisesRegex(openrouter.ProviderMismatch, "names another model than the pinned `x/one`"):
                openrouter.check_provider(named(wrong), endpoint, "x/one")

    def test_the_key_is_stripped_and_a_key_with_whitespace_inside_is_refused_without_being_shown(self):
        os.environ["OPENROUTER_API_KEY"] = "  sk-test-abc123\n"
        self.assertEqual(openrouter.key(), "sk-test-abc123")
        for bad in ("sk-test-abc\n123", "sk-test abc123", "sk-test-abc\x07123", "sk-test-\u00e9abc"):
            os.environ["OPENROUTER_API_KEY"] = bad
            with self.assertRaises(openrouter.ApiError) as caught:
                openrouter.key()
            self.assertNotIn("abc", str(caught.exception))
            self.assertIn("not shown", str(caught.exception))
        os.environ["OPENROUTER_API_KEY"] = " \n"
        with self.assertRaisesRegex(openrouter.ApiError, "is not set"):
            openrouter.key()

    def test_a_reply_with_no_usage_has_no_cost_and_the_ledger_keeps_its_worst_case(self):
        response = chat("x")
        del response["usage"]
        self.assertIsNone(openrouter.parse_reply(response).cost)

    def test_a_wait_doubles_with_jitter_up_to_the_longest(self):
        failures = []

        def flaky():
            failures.append(1)
            if len(failures) < 8:
                raise openrouter.Retryable("HTTP 503")
            return "ok"

        waits = []
        result = openrouter.with_retries(flaky, 8, waits.append, base=5.0, longest=40.0, rng=lambda: 1.0)
        self.assertEqual(result, ("ok", 7))
        self.assertEqual(waits, [5.0, 10.0, 20.0, 40.0, 40.0, 40.0, 40.0])
        failures.clear()
        waits.clear()
        openrouter.with_retries(flaky, 8, waits.append, base=5.0, longest=40.0, rng=lambda: 0.0)
        self.assertEqual(waits, [2.5, 5.0, 10.0, 20.0, 20.0, 20.0, 20.0], "half of it at the least")

    def test_what_the_server_asks_for_is_waited_when_it_is_longer(self):
        waits = []
        failures = []

        def limited():
            failures.append(1)
            if len(failures) < 3:
                raise openrouter.Retryable("HTTP 429", after=30.0)
            return "ok"

        openrouter.with_retries(limited, 4, waits.append, base=5.0, rng=lambda: 0.0)
        self.assertEqual(waits, [30.0, 30.0])
        failures.clear()
        waits.clear()
        openrouter.with_retries(limited, 4, waits.append, base=50.0, rng=lambda: 0.0)
        self.assertEqual(waits, [30.0, 50.0], "the backoff stands when it is the longer")

    def test_the_waits_stop_at_the_most_allowed_and_say_so(self):
        waits = []
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, after 2 attempts and 10 s of waiting, the most allowed"):
            openrouter.with_retries(
                lambda: (_ for _ in ()).throw(openrouter.Retryable("HTTP 429")), 8, waits.append,
                base=10.0, max_wait=25.0, rng=lambda: 1.0,
            )
        self.assertEqual(waits, [10.0], "the second wait, of 20, would pass 25 in all")
        with self.assertRaisesRegex(openrouter.ApiError, "timeout, after 2 attempts"):
            openrouter.with_retries(lambda: (_ for _ in ()).throw(openrouter.Retryable("timeout")), 2, lambda s: None)

    def test_each_wait_is_told_to_on_retry_before_it_is_taken(self):
        told = []
        failures = []

        def flaky():
            failures.append(1)
            if len(failures) < 3:
                raise openrouter.Retryable("ConnectionResetError")
            return "ok"

        openrouter.with_retries(flaky, 5, lambda s: told.append(("slept", s)), base=4.0, rng=lambda: 1.0,
                                on_retry=lambda *args: told.append(args))
        self.assertEqual(told, [(1, 5, "ConnectionResetError", 4.0), ("slept", 4.0),
                                (2, 5, "ConnectionResetError", 8.0), ("slept", 8.0)])

    def test_retry_after_reads_seconds_dates_and_a_rate_limit_reset(self):
        now = lambda: 1_800_000_000.0
        self.assertEqual(openrouter.retry_after({"Retry-After": "12"}, now), 12.0)
        self.assertEqual(openrouter.retry_after({"Retry-After": "-3"}, now), 0.0)
        date = email.utils.formatdate(1_800_000_090.0, usegmt=True)
        self.assertEqual(openrouter.retry_after({"Retry-After": date}, now), 90.0)
        self.assertEqual(openrouter.retry_after({"X-RateLimit-Reset": "1800000045"}, now), 45.0)
        self.assertEqual(openrouter.retry_after({"X-RateLimit-Reset": "1800000045000"}, now), 45.0)
        self.assertEqual(openrouter.retry_after({"X-RateLimit-Reset": "20"}, now), 20.0, "seconds from now")
        self.assertIsNone(openrouter.retry_after({"Retry-After": "soon"}, now))
        self.assertIsNone(openrouter.retry_after({}, now))
        self.assertIsNone(openrouter.retry_after(None, now))


class RedirectTests(unittest.TestCase):
    """The real transport against two local servers: the first redirects, the second must never be
    reached, least of all with the key."""

    @staticmethod
    def drain(handler):
        """Read the request body before replying. Closing a socket that still holds unread data
        sends a reset, not a close, and on macOS the client can get the reset before the reply."""
        handler.rfile.read(int(handler.headers.get("Content-Length") or 0))

    def serve(self, handler):
        server = http.server.HTTPServer(("127.0.0.1", 0), handler)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        return server

    def setUp(self):
        self.reached = []
        reached = self.reached
        drain = self.drain

        class Elsewhere(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                drain(self)
                reached.append(("POST", self.headers.get("Authorization")))
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b"{}")

            do_GET = do_POST

            def log_message(self, *args):
                pass

        self.elsewhere = self.serve(Elsewhere)
        target = f"http://127.0.0.1:{self.elsewhere.server_port}/stolen"

        class Redirecting(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                drain(self)
                self.send_response(self.server.code)
                self.send_header("Location", target)
                self.end_headers()

            do_GET = do_POST

            def log_message(self, *args):
                pass

        self.redirecting = self.serve(Redirecting)
        self.url = f"http://127.0.0.1:{self.redirecting.server_port}/chat"

    def test_a_redirect_of_a_post_is_refused_and_the_key_is_not_sent_on(self):
        for code in (301, 302, 303, 307, 308):
            self.redirecting.code = code
            with self.assertRaisesRegex(openrouter.ApiError, f"HTTP {code}, a redirect, which is not followed") as caught:
                openrouter.Urllib().post(self.url, {"model": "x"}, "sk-test-KEYBYTES", 5)
            self.assertNotIn("KEYBYTES", str(caught.exception))
            self.assertNotIn("stolen", str(caught.exception), "not even where it pointed")
        self.assertEqual(self.reached, [], "the other server was never asked")

    def test_a_redirect_of_a_get_is_refused_too(self):
        self.redirecting.code = 302
        with self.assertRaisesRegex(openrouter.ApiError, "not followed"):
            openrouter.Urllib().get(self.url, 5)
        self.assertEqual(self.reached, [])

    def test_a_plain_reply_still_comes_back(self):
        reply = openrouter.Urllib().post(f"http://127.0.0.1:{self.elsewhere.server_port}/x", {}, "sk-test-KEYBYTES", 5)
        self.assertEqual(reply, {})
        self.assertEqual(self.reached, [("POST", "Bearer sk-test-KEYBYTES")])


class PromptTests(unittest.TestCase):
    def test_a_template_is_filled_once_so_braced_sentences_are_left_alone(self):
        prompts = label.Prompts()
        text = prompts.fill("voter-task.md", batch="g1: 1 {batch} 2 foo{symbol} {problems}")
        self.assertIn("g1: 1 {batch} 2 foo{symbol} {problems}", text)

    def test_the_system_prompt_is_the_guide_then_the_notes_and_its_hash_covers_both(self):
        prompts = label.Prompts()
        self.assertTrue(prompts.system.startswith(prompts.guide.rstrip()))
        self.assertIn("{symbol}", prompts.system)
        self.assertEqual(len(prompts.sha256), 64)

    def test_only_lines_that_begin_with_an_id_are_kept(self):
        reply = "Here you go:\n```\ng0001: V.fi _\n`g0002: N.s`\n```\nthanks\ng0007.5: N.p | because: x\n"
        self.assertEqual(label.id_lines(reply), "g0001: V.fi _\ng0002: N.s\ng0007.5: N.p | because: x\n")

    def test_bullets_numbers_bold_and_backticks_around_an_id_line_are_stripped(self):
        reply = (
            "- g0001: V.fi _\n* g0002: N.s _\n1. g0003: N.s\n2) g0004: N.p\n"
            "**g0005**: N.s\n**g0006:** N.s _\n- `g0007`: N.s\n`g0008: N.s _`\n"
            "1. **g0009.5**: N.p | a reason: with a colon\n**g0010: V.fi _**\n"
            "1. Not an id line\n- also not: this has no id\n"
        )
        self.assertEqual(label.id_lines(reply), (
            "g0001: V.fi _\ng0002: N.s _\ng0003: N.s\ng0004: N.p\ng0005: N.s\ng0006: N.s _\n"
            "g0007: N.s\ng0008: N.s _\ng0009.5: N.p | a reason: with a colon\ng0010: V.fi _\n"
        ))


DRAW_HEAD = "# draw = for labelling, 3 sentences\nsent_id\tsplit\ttier\tcontext\tfile\trepo\tlicense\tbytes\n"
DRAW_ROWS = "".join(f"{sent_id}\tunlabelled\thuman\tprose\tf.md\to/r\tMIT\t0-1\n" for sent_id, _ in SENTENCES)


def make_part(label_root, number, of, tag_version="0.0.1", folder=None, sample_says=None, manifest_says=None):
    """A part of a draw by hand, as `deslag-gold draw --parts` writes one: `<label_root>/silver/part-NN`
    (or `folder`) with a sample and a manifest whose headers add `part = k of N` and `tag_version`.
    `sample_says` and `manifest_says` replace those two lines in one file; an empty string drops them."""
    directory = folder or os.path.join(label_root, "silver", f"part-{number:02d}")
    lines = f"# part = {number} of {of}\n# tag_version = {tag_version}\n"
    sample = skeleton().replace("# exam.from = dev\n", lines if sample_says is None else sample_says)
    label.write(os.path.join(directory, "sample.conllu"), sample)
    label.write(os.path.join(directory, "manifest.tsv"),
                (lines if manifest_says is None else manifest_says) + DRAW_HEAD + DRAW_ROWS)
    return directory


class GuardTests(Base):
    def test_a_directory_outside_label_is_refused(self):
        other = os.path.join(self.root, "dev")
        label.write(os.path.join(other, "sample.conllu"), skeleton())
        with self.assertRaisesRegex(guard.Refused, "a labelling directory is under"):
            guard.check_dir(other)

    def test_a_holdout_or_ewt_path_is_refused_before_anything_is_read(self):
        for name in ("holdout", "Holdout-copy", "en_ewt-test", "en-ewt", ".ewt"):
            with self.assertRaisesRegex(guard.Refused, "never read"):
                guard.check_dir(os.path.join(self.label_root, name))

    def test_a_skeleton_that_says_holdout_is_refused(self):
        label.write(os.path.join(self.dir, "sample.conllu"),
                    skeleton().replace("# exam.from = dev\n", "# exam.from = dev\n# exam.split = holdout\n"))
        with self.assertRaisesRegex(guard.Refused, "holdout gold"):
            guard.check_dir(self.dir)

    def test_only_a_skeleton_that_says_dev_or_owner_is_accepted(self):
        self.assertEqual(guard.check_dir(self.dir), self.dir)
        label.write(os.path.join(self.dir, "sample.conllu"), skeleton().replace("= dev", "= owner"))
        guard.check_dir(self.dir)
        for says in ("holdout", "en-ewt", "silver", ""):
            label.write(os.path.join(self.dir, "sample.conllu"), skeleton().replace("= dev", f"= {says}"))
            with self.assertRaisesRegex(guard.Refused, "does not say it was made from"):
                guard.check_dir(self.dir)
        label.write(os.path.join(self.dir, "sample.conllu"), skeleton().replace("# exam.from = dev\n", ""))
        with self.assertRaisesRegex(guard.Refused, "does not say it was made from"):
            guard.check_dir(self.dir)

    def test_a_header_on_text_the_target_did_not_write_is_refused(self):
        sample = os.path.join(self.dir, "sample.conllu")
        # The header says dev; the sentences are somebody else's.
        label.write(sample, skeleton().replace("Run it now", "Held it back"))
        with self.assertRaisesRegex(guard.Refused, "not what `deslag-exam tokens --gold tests/gold/dev.conllu` writes now"):
            guard.check_dir(self.dir)
        # The split moved off the first block, where a check of the first block would miss it.
        label.write(sample, skeleton().replace("# sent_id = d2\n", "# sent_id = d2\n# exam.split = holdout\n"))
        with self.assertRaises(guard.Refused):
            guard.check_dir(self.dir)
        label.write(sample, skeleton() + "# sent_id = extra\n")
        with self.assertRaises(guard.Refused):
            guard.check_dir(self.dir)
        label.write(sample, skeleton())
        guard.check_dir(self.dir)

    def test_a_hard_link_is_refused_even_to_right_text(self):
        other = os.path.join(self.label_root, "linked")
        os.makedirs(other)
        label.write(os.path.join(self.root, "elsewhere.conllu"), skeleton())
        os.link(os.path.join(self.root, "elsewhere.conllu"), os.path.join(other, "sample.conllu"))
        with self.assertRaisesRegex(guard.Refused, "hard link"):
            guard.check_dir(other)
        # And one made inside `.label`, from the sample of an accepted directory.
        twin = os.path.join(self.label_root, "twin")
        os.makedirs(twin)
        os.link(os.path.join(self.dir, "sample.conllu"), os.path.join(twin, "sample.conllu"))
        with self.assertRaisesRegex(guard.Refused, "hard link"):
            guard.check_dir(twin)

    def test_the_default_generator_needs_a_built_deslag_exam_and_says_so(self):
        guard.GENERATOR = self.saved_generator
        saved = os.environ.get("CARGO_TARGET_DIR")
        os.environ["CARGO_TARGET_DIR"] = os.path.join(self.root, "no-target")
        self.addCleanup(lambda: os.environ.pop("CARGO_TARGET_DIR", None) if saved is None else os.environ.__setitem__("CARGO_TARGET_DIR", saved))
        with self.assertRaisesRegex(guard.Refused, "deslag-exam is not built"):
            guard.check_dir(self.dir)

    def test_a_draw_for_labelling_is_accepted_and_nothing_else_with_a_manifest_is(self):
        rows = "d1\tunlabelled\ttier\tprose\tf\to/r\tMIT\t0-1\n"
        label.write(os.path.join(self.dir, "sample.conllu"), skeleton().replace("# exam.from = dev\n", ""))
        label.write(os.path.join(self.dir, "manifest.tsv"), DRAW_HEAD + rows)
        guard.check_dir(self.dir)
        for manifest, why in (
            (DRAW_HEAD + rows.replace("unlabelled", "dev"), "only a draw for labelling"),
            (DRAW_HEAD + rows.replace("unlabelled", "holdout"), "1 holdout rows"),
            (DRAW_HEAD.replace("for labelling", "for gold") + rows, "only a draw for labelling"),
            ("# split = holdout\n" + DRAW_HEAD + rows, "holdout rows"),
            (DRAW_HEAD.replace("# draw = for labelling, 3 sentences\n", "") + rows, "only a draw for labelling"),
        ):
            label.write(os.path.join(self.dir, "manifest.tsv"), manifest)
            with self.assertRaisesRegex(guard.Refused, why):
                guard.check_dir(self.dir)

    def test_a_part_of_a_draw_is_a_draw_for_labelling_and_its_header_must_be_whole(self):
        part = make_part(self.label_root, 3, 12)
        self.assertEqual(guard.check_dir(part), part)
        # The keys may be in the manifest alone, or the sample alone.
        make_part(self.label_root, 3, 12, sample_says="")
        guard.check_dir(part)
        make_part(self.label_root, 3, 12, manifest_says="")
        guard.check_dir(part)
        # A draw not dealt into parts, in a directory of another name, needs neither.
        plain = make_part(self.label_root, 1, 1, folder=os.path.join(self.label_root, "draw"), sample_says="", manifest_says="")
        guard.check_dir(plain)
        for says, why in (
            ("", "does not say `# part = k of N`"),
            ("# part = 2 of 12\n# tag_version = 0.0.1\n", "the directory is part 3"),
            ("# part = 13 of 12\n# tag_version = 0.0.1\n", "is not `k of N`"),
            ("# part = 0 of 12\n# tag_version = 0.0.1\n", "is not `k of N`"),
            ("# part = third\n# tag_version = 0.0.1\n", "is not `k of N`"),
            ("# part = 3 of 12\n", "tag VERSION"),
            ("# part = 3 of 12\n# tag_version =\n", "tag VERSION"),
        ):
            make_part(self.label_root, 3, 12, sample_says="", manifest_says=says)
            with self.assertRaisesRegex(guard.Refused, re.escape(why)):
                guard.check_dir(part)
        make_part(self.label_root, 3, 12, sample_says="# part = 3 of 12\n# tag_version = 0.0.2\n")
        with self.assertRaisesRegex(guard.Refused, "different values of `tag_version`"):
            guard.check_dir(part)
        # A part is still a draw for labelling: a row that is not unlabelled is refused as before.
        make_part(self.label_root, 3, 12)
        label.write(os.path.join(part, "manifest.tsv"),
                    "# part = 3 of 12\n# tag_version = 0.0.1\n" + DRAW_HEAD + DRAW_ROWS.replace("unlabelled", "dev", 1))
        with self.assertRaisesRegex(guard.Refused, "only a draw for labelling"):
            guard.check_dir(part)

    def test_a_part_is_a_plain_dir_for_tag_judge_and_handoff(self):
        part = make_part(self.label_root, 2, 4)
        gold = FakeGold()
        for name in ("one", "two"):
            run, left = self.runner(FakeTransport(answer_all), gold=gold, directory=part).tag(name)
            self.assertEqual(left, [])
        self.assertTrue(os.path.isfile(os.path.join(part, "tags", "one.conllu")))
        settles = FakeTransport(lambda body, count: chat("d1.2: J | a word\nd2.3: J | a word", provider="Bare"))
        judged = self.runner(settles, gold=gold, directory=part)
        self.assertEqual(judged.judge("merge", [("one", False), ("two", False)]), {})
        self.assertTrue(os.path.isfile(os.path.join(part, "merge", "labelled.conllu")))
        config = copy.deepcopy(HANDOFF_CONFIG)
        # Another adjudicator is another labelling of the parts, which starts without the lock.
        os.remove(os.path.join(self.label_root, "silver", label.PARTS_LOCK))
        with self.assertRaises(label.HandoffWait):
            self.runner(None, gold=gold, config=config, directory=part).judge("merge-opus", [("one", False), ("two", False)])
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            label.command_handoff(label.parser().parse_args(["handoff", "--dir", part, "--into", "merge-opus"]), config)
        self.assertEqual(len(out.getvalue().splitlines()), 1)
        self.assertTrue(out.getvalue().startswith(os.path.join(part, "merge-opus", "handoff")))

    def test_a_symlinked_directory_or_file_is_judged_by_where_it_really_is(self):
        outside = os.path.join(self.root, "outside")
        label.write(os.path.join(outside, "sample.conllu"), skeleton())
        os.symlink(outside, os.path.join(self.label_root, "linked"))
        with self.assertRaisesRegex(guard.Refused, "a labelling directory is under"):
            guard.check_dir(os.path.join(self.label_root, "linked"))
        held = os.path.join(self.label_root, "holdout-copy")
        label.write(os.path.join(held, "sample.conllu"), skeleton())
        os.symlink(held, os.path.join(self.label_root, "innocent"))
        with self.assertRaisesRegex(guard.Refused, "never read"):
            guard.check_dir(os.path.join(self.label_root, "innocent"))
        # A directory in `.label` whose sample is a link to a file elsewhere.
        linked = os.path.join(self.label_root, "file-link")
        os.makedirs(linked)
        os.symlink(os.path.join(outside, "sample.conllu"), os.path.join(linked, "sample.conllu"))
        with self.assertRaisesRegex(guard.Refused, "link to a file outside"):
            guard.check_dir(linked)
        # And a link to a file that is itself named for holdout.
        os.makedirs(os.path.join(self.root, "stash"))
        label.write(os.path.join(self.root, "stash", "holdout.conllu"), skeleton())
        os.remove(os.path.join(linked, "sample.conllu"))
        os.symlink(os.path.join(self.root, "stash", "holdout.conllu"), os.path.join(linked, "sample.conllu"))
        with self.assertRaisesRegex(guard.Refused, "never read"):
            guard.check_dir(linked)

    def test_dot_dot_is_resolved_before_the_check(self):
        label.write(os.path.join(self.root, "sample.conllu"), skeleton())
        with self.assertRaisesRegex(guard.Refused, "a labelling directory is under"):
            guard.check_dir(os.path.join(self.dir, "..", ".."))
        with self.assertRaisesRegex(guard.Refused, "never read"):
            guard.check_dir(os.path.join(self.dir, "..", "holdout"))

    def test_a_copy_of_a_holdout_skeleton_is_refused_wherever_it_is_put(self):
        # Made by `deslag-exam tokens --gold` from a holdout gold, the skeleton says so twice.
        copied = os.path.join(self.label_root, "dev2")
        label.write(os.path.join(copied, "sample.conllu"),
                    skeleton().replace("# exam.from = dev\n", "# exam.from = holdout\n# exam.split = holdout\n"))
        with self.assertRaises(guard.Refused):
            guard.check_dir(copied)

    def test_an_import_file_must_be_a_real_file_inside_the_checked_directory(self):
        inside = os.path.join(self.dir, "spacy.conllu")
        label.write(inside, "x")
        self.assertEqual(guard.check_file(inside, self.dir), inside)
        outside = os.path.join(self.root, "elsewhere.conllu")
        label.write(outside, "x")
        with self.assertRaisesRegex(guard.Refused, "inside the sample directory"):
            guard.check_file(outside, self.dir)
        os.symlink(outside, os.path.join(self.dir, "link.conllu"))
        with self.assertRaisesRegex(guard.Refused, "inside the sample directory"):
            guard.check_file(os.path.join(self.dir, "link.conllu"), self.dir)
        with self.assertRaises(guard.Refused):
            guard.check_file(os.path.join(self.dir, "..", "elsewhere.conllu"), self.dir)

    def test_a_refused_directory_makes_no_call_and_a_runner_cannot_be_made_for_it(self):
        other = os.path.join(self.root, "elsewhere")
        label.write(os.path.join(other, "sample.conllu"), skeleton())
        transport = FakeTransport(answer_all)
        with self.assertRaises(guard.Refused):
            self.runner(transport, directory=other)
        self.assertEqual((transport.posts, transport.gets), ([], []))

    def test_main_exits_2_for_a_refused_directory_and_names_it(self):
        other = os.path.join(self.root, "holdout")
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.main(["tag", "--dir", other, "--max-usd", "1"], transport=FakeTransport(answer_all), gold=FakeGold())
        self.assertEqual(code, 2)
        self.assertIn("holdout", err.getvalue())


class PartsLockTests(Base):
    """The lock of a draw dealt into parts, `.label/silver/lock.json`: the first run of the first part
    writes it, each step adds what it is the first to know, and a step of any part whose commit, draw,
    voters, `min_voters` or hashes differ from it is refused before anything is asked."""

    def setUp(self):
        super().setUp()
        self.gold = FakeGold()
        self.lock_path = os.path.join(self.label_root, "silver", label.PARTS_LOCK)

    def lock(self):
        return json.loads(label.read(self.lock_path))

    def part(self, number, **more):
        return make_part(self.label_root, number, 3, **more)

    def tag(self, directory, name, transport=None, **patch):
        runner = self.runner(transport or FakeTransport(answer_all), gold=self.gold, directory=directory)
        for key, value in patch.items():
            setattr(runner, key, value)
        return runner, runner.tag(name)

    def test_the_first_tag_of_a_part_writes_the_lock_and_later_steps_add_to_it(self):
        part = self.part(1)
        runner, _ = self.tag(part, "one")
        hashes = {"prompt_sha256": runner.prompts.sha256, "guide_sha256": runner.prompts.guide_sha256}
        self.assertEqual(self.lock(), {
            "deslag_commit": runner.commit,
            "draw": {"tag_version": "0.0.1", "draw": "for labelling, 3 sentences"},
            "voters": ["one", "two"], "adjudicator": "judge", "models": {"one": hashes},
        })
        self.assertTrue(label.read(self.lock_path).startswith('{\n  "adjudicator": "judge",'), "sorted keys")
        self.tag(part, "two")
        source = os.path.join(part, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word\n\n")
        label.register(self.runner(None, directory=part), "spacy", source, "en-core-web-trf", None, None)
        settles = FakeTransport(lambda body, count: chat("d1.2: J | a word\nd2.3: J | a word", provider="Bare"))
        self.assertEqual(self.runner(settles, gold=self.gold, directory=part).judge("merge", [("one", False), ("two", False)]), {})
        lock = self.lock()
        self.assertEqual(lock["models"], {"one": hashes, "two": hashes, "judge": hashes})
        self.assertEqual(lock["min_voters"], 3)
        self.assertNotIn("agent", lock, "only handoff-run knows the Claude Code")

    def test_a_part_tagged_at_another_commit_is_refused_naming_the_field_and_both_values(self):
        runner, _ = self.tag(self.part(1), "one")
        transport = FakeTransport(answer_all)
        later = self.part(2)
        with self.assertRaisesRegex(
            label.GoldError, rf"`deslag_commit` is {runner.commit} in the lock and {'f' * 40} here.*`git checkout` of the locked commit.*lock --dir PART --reset --reason TEXT"
        ):
            self.tag(later, "one", transport, commit="f" * 40)
        self.assertEqual(transport.posts, [], "nothing is asked")
        self.assertFalse(os.path.exists(os.path.join(later, "raw")), "no run is started")
        source = os.path.join(later, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word\n\n")
        moved = self.runner(None, directory=later)
        moved.commit = "f" * 40
        with self.assertRaisesRegex(label.GoldError, "register --name spacy differs .*`deslag_commit`"):
            label.register(moved, "spacy", source, "en-core-web-trf", None, None)

    def test_a_changed_prompt_or_guide_is_refused_for_a_voter_of_another_part(self):
        self.tag(self.part(1), "one")
        later = self.part(2)
        for key, field in (("sha256", "models.one.prompt_sha256"), ("guide_sha256", "models.one.guide_sha256")):
            prompts = label.Prompts()
            setattr(prompts, key, "0" * 64)
            with self.assertRaisesRegex(label.GoldError, rf"`{re.escape(field)}` is [0-9a-f]{{64}} in the lock and {'0' * 64} here"):
                self.tag(later, "one", prompts=prompts)
        # Another voter is not a difference: the lock learns its hashes.
        self.tag(later, "two")
        self.assertEqual(sorted(self.lock()["models"]), ["one", "two"])

    def test_a_part_of_another_draw_is_refused(self):
        self.tag(self.part(1), "one")
        with self.assertRaisesRegex(label.GoldError, "`draw.tag_version` is 0.0.1 in the lock and 0.0.2 here"):
            self.tag(self.part(2, tag_version="0.0.2"), "one")

    def test_a_judge_with_another_min_voters_or_adjudicator_is_refused_before_the_merge(self):
        settles = FakeTransport(lambda body, count: chat("d1.2: J | a word\nd2.3: J | a word", provider="Bare"))
        voters = [("one", False), ("two", False)]
        for number in (1, 2):
            for name in ("one", "two"):
                self.tag(self.part(number), name)
        self.runner(settles, gold=self.gold, directory=self.part(1)).judge("merge", voters)
        merges = len([call for call in self.gold.calls if call[0] == "merge"])
        with self.assertRaisesRegex(label.GoldError, "`min_voters` is 3 in the lock and 2 here"):
            self.runner(settles, gold=self.gold, directory=self.part(2)).judge("merge", voters, min_voters=2)
        config = copy.deepcopy(BOTH_CONFIG)
        config["adjudicator"] = "opus"
        with self.assertRaisesRegex(label.GoldError, "`adjudicator` is judge in the lock and opus here"):
            self.runner(None, gold=self.gold, config=config, directory=self.part(2)).judge("merge", voters)
        self.assertEqual(len([call for call in self.gold.calls if call[0] == "merge"]), merges, "nothing is merged")

    def test_a_lock_that_is_not_json_is_refused(self):
        label.write(self.lock_path, "not json\n")
        with self.assertRaisesRegex(label.GoldError, "is not a JSON object"):
            self.tag(self.part(1), "one")

    def test_a_sample_that_is_not_a_part_has_no_lock(self):
        self.tag(self.dir, "one")
        found = [name for _, _, names in os.walk(self.label_root) for name in names if name == label.PARTS_LOCK]
        self.assertEqual(found, [])

    def test_a_part_is_labelled_only_at_a_clean_commit(self):
        part = self.part(1)
        source = os.path.join(part, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word\n\n")
        for commit in (COMMIT + "-dirty", "unknown"):
            transport = FakeTransport(answer_all)
            with self.assertRaisesRegex(label.GoldError, rf"this checkout is at {commit}, and a part of a draw is labelled only"):
                self.tag(part, "one", transport, commit=commit)
            self.assertEqual(transport.posts, [], "nothing is asked")
            runner = self.runner(None, directory=part)
            runner.commit = commit
            with self.assertRaisesRegex(label.GoldError, "register --name spacy: this checkout is at"):
                label.register(runner, "spacy", source, "en-core-web-trf", None, None)
        self.assertFalse(os.path.exists(os.path.join(part, "raw")), "no run is started")
        self.assertFalse(os.path.exists(self.lock_path))
        # A sample that is not a part is not held to it.
        self.tag(self.dir, "one", commit=COMMIT + "-dirty")

    def test_a_smoke_run_or_a_refused_or_stopped_one_never_writes_the_lock(self):
        part = self.part(1)
        # A smoke run, with a limit.
        runner = self.runner(FakeTransport(answer_all), gold=self.gold, directory=part)
        runner.tag("one", limit=1)
        self.assertFalse(os.path.exists(self.lock_path), "a smoke run writes no lock")
        # A run refused for a model with no licence date.
        config = copy.deepcopy(CONFIG)
        del config["models"]["one"]["license_checked"]
        with self.assertRaises(label.ConfigError):
            self.runner(FakeTransport(answer_all), gold=self.gold, config=config, directory=part).tag("one")
        # A run stopped by the cap.
        with self.assertRaises(ledger.CapExceeded):
            self.runner(FakeTransport(answer_all), max_usd=0.0001, gold=self.gold, directory=part).tag("two")
        self.assertFalse(os.path.exists(self.lock_path), "a refused or stopped run writes no lock")
        # So a full run with another guide is not refused by what they ran with.
        prompts = label.Prompts()
        prompts.guide_sha256 = "0" * 64
        self.tag(part, "one", prompts=prompts)
        self.assertEqual(self.lock()["models"]["one"]["guide_sha256"], "0" * 64)

    def test_a_reset_keeps_the_old_lock_and_its_reason_and_names_the_parts_labelled_under_it(self):
        first, second = self.part(1), self.part(2)
        self.tag(first, "one")
        old = self.lock()
        said = []
        reset = label.parser().parse_args(["lock", "--dir", second, "--reset", "--reason", "the guide was fixed"])
        self.assertEqual(label.command_lock(reset, CONFIG, say=said.append), 0)
        self.assertFalse(os.path.exists(self.lock_path))
        log = os.path.join(os.path.dirname(self.lock_path), label.LOCK_RESETS)
        entry, = [json.loads(line) for line in label.read(log).splitlines()]
        self.assertEqual(entry["lock"], old)
        self.assertEqual(entry["reason"], "the guide was fixed")
        self.assertEqual(entry["parts"], {"part-01": ["one r1"], "part-02": []})
        self.assertRegex(entry["date"], r"^\d{4}-\d{2}-\d{2}T")
        self.assertIn("  part-01: one r1", said)
        self.assertTrue(any("held to the new one at its preflight" in line for line in said), said)
        # The next step that counts writes a new lock from its own values.
        prompts = label.Prompts()
        prompts.guide_sha256 = "0" * 64
        self.tag(second, "one", prompts=prompts)
        self.assertEqual(self.lock()["models"]["one"]["guide_sha256"], "0" * 64)
        # Printed, with how many resets the log holds.
        said.clear()
        shown = label.parser().parse_args(["lock", "--dir", first])
        self.assertEqual(label.command_lock(shown, CONFIG, say=said.append), 0)
        self.assertIn("0" * 64, said[0])
        self.assertTrue(said[1].startswith("reset 1 times"), said)
        # A reset needs a reason and a lock; a reason needs a reset.
        for argv, error, needle in (
            (["--reset"], label.ConfigError, "--reset needs --reason TEXT"),
            (["--reset", "--reason", "  "], label.ConfigError, "--reset needs --reason TEXT"),
            (["--reason", "x"], label.ConfigError, "goes with --reset"),
        ):
            with self.assertRaisesRegex(error, needle):
                label.command_lock(label.parser().parse_args(["lock", "--dir", first, *argv]), CONFIG, say=said.append)
        label.command_lock(reset, CONFIG, say=said.append)
        with self.assertRaisesRegex(label.GoldError, "there is no .*lock.json to reset"):
            label.command_lock(reset, CONFIG, say=said.append)
        self.assertEqual(len(label.read(log).splitlines()), 2, "a refused reset adds no line")
        with self.assertRaisesRegex(label.GoldError, "is not a part of a draw"):
            label.command_lock(label.parser().parse_args(["lock", "--dir", self.dir]), CONFIG, say=said.append)


class MoneyTests(Base):
    def test_the_cap_holds_with_no_history(self):
        transport = FakeTransport(answer_all)
        runner = self.runner(transport, max_usd=0.0001)
        with self.assertRaises(ledger.CapExceeded):
            runner.tag("one")
        self.assertEqual(transport.posts, [], "refused before any call")
        self.assertEqual(runner.ledger.total(), 0.0)

    def test_the_worst_case_is_the_input_and_the_whole_output_at_the_endpoint_price(self):
        # 400 characters at 2 per token, 1000 output tokens, at $1 and $2 per million.
        self.assertAlmostEqual(ledger.worst_case(400, 1000, 1e-6, 2e-6), 200 * 1e-6 + 1000 * 2e-6)

    def test_the_cap_is_against_the_ledger_across_invocations(self):
        first = FakeTransport(priced(1.0))
        runner = self.runner(first, max_usd=3.0)
        runner.tag("one")
        spent = runner.ledger.total()
        self.assertEqual(spent, 2.0, "three sentences in batches of two, $1 a call")
        # A new runner, a new invocation, the same ledger: $2 is spent, and the cap is just over.
        second = FakeTransport(answer_all)
        again = self.runner(second, max_usd=2.0 + 0.0001)
        with self.assertRaises(ledger.CapExceeded):
            again.tag("two")
        self.assertEqual(second.posts, [])
        calls = [row for row in self.ledger().booked().values() if row["state"] == "settled"]
        self.assertEqual(len(calls), 2)
        self.assertEqual({row["run"] for row in calls}, {"r1"})
        self.assertEqual(calls[0]["dir"], "dev")

    def test_a_reply_from_the_wrong_provider_is_an_error_after_its_cost_is_recorded(self):
        transport = FakeTransport(lambda body, count: chat("d1: N.s N.s N.s _", provider="Elsewhere", cost=0.5))
        runner = self.runner(transport)
        with self.assertRaises(label.EndpointExhausted) as caught:
            runner.tag("one")
        self.assertEqual(caught.exception.reason, "reply from another provider")
        self.assertAlmostEqual(runner.ledger.total(), 0.5)


class TagTests(Base):
    def test_every_batch_is_one_call_with_the_pins_and_the_runs_are_recorded(self):
        transport = FakeTransport(lambda body, count: chat(
            "<think>hm</think>\n" + answer_all(body)["choices"][0]["message"]["content"],
            provider="Host", cost=0.01, reasoning=7))
        config = copy.deepcopy(CONFIG)
        config["models"]["one"]["reasoning"] = None
        runner = self.runner(transport, config=config)
        run, left = runner.tag("one")
        self.assertEqual((run, left), ("r1", []))
        self.assertEqual(len(transport.posts), 2, "three sentences in batches of two")
        for body in transport.posts:
            self.assertEqual(body["provider"]["order"], ["host/fp8"])
            self.assertEqual(body["temperature"], 0)
            self.assertEqual(body["max_tokens"], 1000)
            self.assertEqual(body["provider"]["data_collection"], "deny")
            self.assertIn("{symbol}", body["messages"][0]["content"])
        self.assertEqual(set(transport.keys), {"sk-test-SECRETVALUE"})
        saved = label.read(os.path.join(self.dir, "raw", "one", "r1", "batch-01.reply.txt"))
        self.assertNotIn("think", saved, "the think block is stripped from the saved reply")
        rows = self.runs_rows()
        self.assertEqual(len(rows), 1)
        row = rows[0]
        self.assertEqual((row["run"], row["role"], row["name"], row["model"]), ("r1", "voter", "one", "x/one"))
        self.assertEqual((row["provider"], row["endpoint"], row["quantization"]), ("Host", "host/fp8", "fp8"))
        self.assertEqual((row["calls"], row["reasoning_tokens"], row["sentences"]), ("2", "14", "3"))
        self.assertEqual(row["price_in_per_m"], "1.0000")
        self.assertEqual(row["price_out_per_m"], "2.0000")
        self.assertAlmostEqual(float(row["cost_usd"]), 0.02)
        self.assertEqual(len(row["prompt_sha256"]), 64)
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "listings", "r1.json")))

    def test_the_key_is_in_no_file(self):
        transport = FakeTransport(answer_all)
        self.runner(transport).tag("two")
        for folder, _, names in os.walk(self.root):
            for name in names:
                with open(os.path.join(folder, name), encoding="utf-8") as handle:
                    self.assertNotIn("SECRETVALUE", handle.read(), os.path.join(folder, name))
        self.assertNotIn("SECRETVALUE", "\n".join(self.said))

    def test_no_key_is_an_error_that_names_the_variable_only(self):
        del os.environ["OPENROUTER_API_KEY"]
        transport = FakeTransport(answer_all)
        with self.assertRaisesRegex(openrouter.ApiError, "OPENROUTER_API_KEY is not set"):
            self.runner(transport).tag("one")
        self.assertEqual(transport.posts, [])

    def test_a_miscounted_line_is_asked_again_alone_with_the_validator_s_message(self):
        def respond(body, count):
            if count == 1:
                # d1 is one code short; d2 is right.
                return chat("d1: N.s N.s N.s\nd2: N.s N.s N.s _", provider="Bare")
            return answer_all(body)

        transport = FakeTransport(respond)
        gold = FakeGold()
        runner = self.runner(transport, gold=gold)
        run, left = runner.tag("two")
        self.assertEqual(left, [])
        self.assertEqual(len(transport.posts), 3, "two batches and one retry")
        retry = transport.posts[2]["messages"][1]["content"]
        self.assertEqual(asked_ids(transport.posts[2]), ["d1"], "only the failed sentence")
        self.assertIn("d1: 3 codes for 4 tokens", retry)
        self.assertNotIn("d2:", retry)
        self.assertIn("Rejected:", retry)

    def test_at_most_two_rounds_of_retries_and_then_the_sentences_are_reported(self):
        transport = FakeTransport(lambda body, count: chat("d1: N.s\nd2: N.s N.s N.s _\nd3: N.s N.s _"))
        runner = self.runner(transport, config=tolerant())
        run, left = runner.tag("two")
        self.assertEqual([line.split(":")[0] for line in left], ["d1"])
        # Two batches, then d1 asked again twice.
        self.assertEqual(len(transport.posts), 4)

    def test_a_timeout_is_a_retry_and_is_counted(self):
        state = {"failures": 0}

        class Flaky(FakeTransport):
            def post(self, url, body, key, timeout):
                if state["failures"] < 2:
                    state["failures"] += 1
                    raise openrouter.Retryable("the call timed out")
                return super().post(url, body, key, timeout)

        transport = Flaky(answer_all)
        runner = self.runner(transport)
        runner.tag("two", limit=1)
        calls = [json.loads(l) for l in label.read(os.path.join(self.dir, "raw", "two", "r1", "calls.jsonl")).splitlines()]
        self.assertEqual(calls[0]["retries"], 2)

    def test_resume_keeps_the_saved_replies_and_asks_for_the_rest(self):
        # A call costs $1, and the cap lets one through: the second is refused.
        transport = FakeTransport(priced(1.0))
        runner = self.runner(transport, max_usd=1.005)
        with self.assertRaises(ledger.CapExceeded):
            runner.tag("two")
        self.assertEqual(len(transport.posts), 1)
        # The cap was lifted: the same run goes on from the batch it had not asked.
        more = FakeTransport(answer_all)
        again = self.runner(more, max_usd=10.0)
        run, left = again.tag("two", resume="r1")
        self.assertEqual((run, left), ("r1", []))
        self.assertEqual(len(transport.posts) + len(more.posts), 2, "no batch is asked twice")

    def test_the_run_ids_count_up_across_voters(self):
        transport = FakeTransport(answer_all)
        runner = self.runner(transport)
        self.assertEqual(runner.tag("one")[0], "r1")
        self.assertEqual(runner.tag("two")[0], "r2")
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1", "r2"])


class JudgeTests(Base):
    def test_the_adjudicator_gets_the_worklist_without_a_temperature_and_only_open_items_are_asked_again(self):
        def respond(body, count):
            if "Rejected:" in body["messages"][1]["content"]:
                return chat("d2.3: N.s | ready is an adjective", provider="Bare")
            if "Slots:" in body["messages"][1]["content"]:
                return chat("d1.2: N.p | plural\nnonsense", provider="Bare")
            return answer_all(body)

        transport = FakeTransport(respond)
        gold = FakeGold()
        runner = self.runner(transport, gold=gold)
        runner.tag("one")
        runner.tag("two")
        before = len(transport.posts)
        left = runner.judge("merge", [("one", False), ("two", False), ("spacy", True)])
        self.assertEqual(left, {})
        adjudication = transport.posts[before:]
        self.assertEqual(len(adjudication), 2, "the worklist part, then one retry")
        self.assertNotIn("temperature", adjudication[0])
        self.assertEqual(adjudication[0]["provider"]["order"], ["bare"])
        self.assertIn("Slots:", adjudication[0]["messages"][1]["content"])
        retry = adjudication[1]["messages"][1]["content"]
        self.assertIn("d2.3: no answer", retry)
        self.assertNotIn("d1.2: no answer", retry)
        merge_call = [call for call in gold.calls if call[0] == "merge"][0]
        self.assertEqual(merge_call[2], [("one", False), ("two", False), ("spacy", True)])
        self.assertEqual(gold.calls[-1], ("finish", "merge"))
        rows = self.runs_rows()
        self.assertEqual([(row["run"], row["role"], row["name"]) for row in rows],
                         [("r1", "voter", "one"), ("r2", "voter", "two"), ("r3", "adjudicator", "judge")])
        answers = [call for call in gold.calls if call[0] == "read_answers"]
        self.assertTrue(all(call[2] == "r3" for call in answers))

    def test_no_disputes_means_no_adjudicator_call(self):
        gold = FakeGold()
        gold.dispute = []
        transport = FakeTransport(answer_all)
        runner = self.runner(transport, gold=gold)
        runner.tag("one")
        runner.tag("two")
        before = len(transport.posts)
        self.assertEqual(runner.judge("merge", [("one", False), ("two", False)]), {})
        self.assertEqual(len(transport.posts), before)
        self.assertEqual(gold.calls[-1], ("finish", "merge"))


def _reserve_once(root, cap, worst, barrier, results):
    """A process of the race: wait for the others, then try to book `worst` against `cap`."""
    barrier.wait()
    try:
        ledger.Ledger(root).reserve(cap, worst, dir="d", run="r1", role="voter", name="n")
        results.put("booked")
    except ledger.CapExceeded:
        results.put("refused")


def _new_run_once(root, barrier, results):
    barrier.wait()
    results.put(ledger.Ledger(root).new_run())


class LedgerTests(Base):
    def worst_of(self, transport_posts_prompt_chars, runner, name="two"):
        config = CONFIG["models"][name]
        return ledger.worst_case(transport_posts_prompt_chars, config["max_tokens"], 1e-6, 2e-6)

    def test_a_reservation_at_the_worst_case_is_in_the_ledger_before_the_post_is_sent(self):
        seen = []

        def respond(body, count):
            booked = [row for row in self.ledger().booked().values() if row["state"] == "reserved"]
            chars = len(body["messages"][0]["content"]) + len(body["messages"][1]["content"])
            seen.append((len(booked), float(booked[0]["cost_usd"]), self.worst_of(chars, None)))
            return answer_all(body)

        runner = self.runner(FakeTransport(respond))
        runner.tag("two", limit=1)
        (count, booked, worst), = seen
        self.assertEqual(count, 1)
        self.assertAlmostEqual(booked, worst, places=7, msg="input tokens plus max_tokens, at the endpoint price")
        settled = [row for row in self.ledger().booked().values() if row["state"] == "settled"]
        self.assertEqual([float(row["cost_usd"]) for row in settled], [0.001], "settled at the reported cost")

    def test_every_retry_books_its_own_worst_case_and_a_failed_attempt_stays_booked(self):
        state = {"failures": 0}

        class Flaky(FakeTransport):
            def post(self, url, body, key, timeout):
                if state["failures"] < 2:
                    state["failures"] += 1
                    raise openrouter.Retryable("the call timed out")
                return super().post(url, body, key, timeout)

        runner = self.runner(Flaky(answer_all))
        runner.tag("two", limit=1)
        booked = [row for row in self.ledger().booked().values() if row["state"] != "run"]
        self.assertEqual(sorted(row["state"] for row in booked), ["reserved", "reserved", "settled"])
        worst = [float(row["cost_usd"]) for row in booked if row["state"] == "reserved"]
        self.assertEqual(worst[0], worst[1])
        self.assertGreater(worst[0], 0.005)
        self.assertAlmostEqual(self.ledger().total(), 2 * worst[0] + 0.001, places=7)

    def test_a_call_that_never_succeeds_is_booked_at_its_worst_case_for_every_attempt(self):
        def always(body, count):
            raise openrouter.Retryable("HTTP 503")

        runner = self.runner(FakeTransport(always))
        with self.assertRaisesRegex(openrouter.ApiError, "after 3 attempts"):
            runner.tag("two", limit=1)
        reserved = [float(row["cost_usd"]) for row in self.ledger().booked().values() if row["state"] == "reserved"]
        self.assertEqual(len(reserved), 3)
        self.assertAlmostEqual(self.ledger().total(), sum(reserved))

    def test_a_reply_without_usage_stays_booked_at_its_worst_case(self):
        def respond(body, count):
            response = answer_all(body)
            del response["usage"]
            return response

        runner = self.runner(FakeTransport(respond))
        runner.tag("two", limit=1)
        row, = [row for row in self.ledger().booked().values() if row["state"] == "settled"]
        self.assertGreater(float(row["cost_usd"]), 0.005)
        self.assertIn("no usable cost", row["note"])
        self.assertAlmostEqual(runner.ledger.run_cost("r1"), float(row["cost_usd"]))

    def test_a_negative_or_missing_cost_never_lowers_the_ledger(self):
        for cost in (-5.0, None, float("nan")):
            def respond(body, count, cost=cost):
                response = answer_all(body)
                response["usage"]["cost"] = cost
                response["usage"]["prompt_tokens"] = 0 if cost is None else 100
                return response

            runner = self.runner(FakeTransport(respond))
            before = self.ledger().total()
            runner.tag("two", limit=1, again=True)
            row = [r for r in self.ledger().booked().values() if r["state"] == "settled"][-1]
            self.assertGreater(float(row["cost_usd"]), 0.005, f"cost {cost}")
            self.assertGreater(self.ledger().total(), before)

    def test_a_crash_between_the_reservation_and_the_settlement_leaves_the_ledger_over_counting(self):
        def crash(body, count):
            raise KeyboardInterrupt

        runner = self.runner(FakeTransport(crash))
        with self.assertRaises(KeyboardInterrupt):
            runner.tag("two", limit=1)
        self.assertGreater(self.ledger().total(), 0.005, "the call that may have been billed stays booked")
        again = self.runner(FakeTransport(answer_all), max_usd=self.ledger().total() + 0.001)
        with self.assertRaises(ledger.CapExceeded):
            again.tag("two", limit=1)

    def test_a_torn_last_line_is_skipped_and_not_counted_as_a_booking(self):
        runner = self.runner(FakeTransport(answer_all))
        runner.tag("two", limit=1)
        total = self.ledger().total()
        with open(self.ledger().path, "a", encoding="utf-8") as handle:
            handle.write("2026-01-01T00:00:00Z\\tc-torn\\treserved\\td")
        self.assertEqual(self.ledger().total(), total)

    def test_the_cap_is_checked_against_settled_and_reserved_together(self):
        book = self.ledger()
        book.reserve(1.0, 0.6, dir="d", run="r1", role="voter", name="n")
        with self.assertRaises(ledger.CapExceeded):
            book.reserve(1.0, 0.6, dir="d", run="r1", role="voter", name="n")
        book.reserve(1.0, 0.4, dir="d", run="r1", role="voter", name="n")
        self.assertAlmostEqual(book.total(), 1.0)

    def test_two_processes_racing_for_the_last_of_the_cap_cannot_both_have_it(self):
        context = multiprocessing.get_context("fork")
        for round_ in range(6):
            root = os.path.join(self.root, f"race-{round_}")
            barrier, results = context.Barrier(2), context.Queue()
            workers = [context.Process(target=_reserve_once, args=(root, 1.0, 0.6, barrier, results)) for _ in range(2)]
            for worker in workers:
                worker.start()
            for worker in workers:
                worker.join(30)
            outcome = sorted(results.get(timeout=5) for _ in range(2))
            self.assertEqual(outcome, ["booked", "refused"], f"round {round_}")
            self.assertAlmostEqual(ledger.Ledger(root).total(), 0.6)

    def test_run_ids_are_unique_across_directories_and_across_processes(self):
        owner = os.path.join(self.label_root, "owner")
        label.write(os.path.join(owner, "sample.conllu"), skeleton())
        transport = FakeTransport(answer_all)
        first = self.runner(transport).tag("one")[0]
        second = self.runner(transport, directory=owner).tag("one")[0]
        third = self.runner(transport).tag("two", again=None) if False else self.runner(transport).tag("two")[0]
        self.assertEqual([first, second, third], ["r1", "r2", "r3"])
        context = multiprocessing.get_context("fork")
        barrier, results = context.Barrier(4), context.Queue()
        workers = [context.Process(target=_new_run_once, args=(self.state, barrier, results)) for _ in range(4)]
        for worker in workers:
            worker.start()
        for worker in workers:
            worker.join(30)
        ids = [results.get(timeout=5) for _ in range(4)]
        self.assertEqual(len(set(ids)), 4)
        self.assertTrue(set(ids).isdisjoint({"r1", "r2", "r3"}))


class SlowGold(FakeGold):
    """FakeGold whose `batches` works as deslag-gold's does, slowly: it removes every batch file there,
    failing on one another process removed first, then writes each batch after a pause. It also fails
    when another process is inside it at the same time, which the sample's lock is there to prevent."""

    def batches(self, directory, size):
        self.calls.append("batches")
        busy = os.path.join(directory, "batches.busy")
        try:
            os.close(os.open(busy, os.O_CREAT | os.O_EXCL | os.O_WRONLY))
        except FileExistsError:
            raise label.GoldError("another process is writing the batches") from None
        try:
            folder = os.path.join(directory, "batches")
            for name in os.listdir(folder) if os.path.isdir(folder) else []:
                if re.fullmatch(r"batch-\d+\.txt", name):
                    os.remove(os.path.join(folder, name))
            for number in range(0, len(SENTENCES), size):
                time.sleep(0.05)
                text = "".join(batch_line(*sent) + "\n" for sent in SENTENCES[number : number + size])
                label.write(os.path.join(folder, f"batch-{number // size + 1:02d}.txt"), text)
        finally:
            os.remove(busy)


def _tag_once(directory, name, config, barrier, results):
    """A process of the concurrent tagging: wait for the others, then `tag --voter name`, as a make
    target running the voters at once would."""

    def respond(body, count):
        time.sleep(0.02)
        return answer_all(body)

    barrier.wait()
    arguments = label.parser().parse_args(["tag", "--dir", directory, "--max-usd", "10", "--voter", name, "--again"])
    try:
        with open(os.devnull, "w", encoding="utf-8") as quiet, contextlib.redirect_stdout(quiet):
            code = label.command_tag(arguments, config, FakeTransport(respond), SlowGold())
        results.put((name, code, ""))
    except Exception as error:  # noqa: BLE001 - the parent reports it
        results.put((name, None, f"{type(error).__name__}: {error}"))


class ConcurrentTagTests(Base):
    """Three voters tagged at once on one sample, each in a process of its own: the run ids and the
    ledger are locked in the state directory, each voter writes its own files, and the files they share,
    the batches and `runs.tsv`, are written under the sample's lock."""

    def test_three_voters_tagged_at_once_on_one_sample_each_finish_one_run(self):
        config = copy.deepcopy(CONFIG)
        config["models"]["three"] = {**config["models"]["one"], "model": "x/three"}
        config["voters"] = ["one", "two", "three"]
        config["settings"].update(pause_s=0, backoff_s=0)
        context = multiprocessing.get_context("fork")
        # Each round runs every voter afresh (`--again`), and three rounds give a race three chances.
        for round_ in range(3):
            barrier, results = context.Barrier(3), context.Queue()
            workers = [
                context.Process(target=_tag_once, args=(self.dir, name, config, barrier, results))
                for name in config["voters"]
            ]
            for worker in workers:
                worker.start()
            outcome = sorted(results.get(timeout=60) for _ in workers)
            for worker in workers:
                worker.join(30)
            self.assertEqual(outcome, [("one", 0, ""), ("three", 0, ""), ("two", 0, "")], f"round {round_}")
            lines = label.read(os.path.join(self.dir, "runs.tsv")).splitlines()
            self.assertEqual(lines[0].split("\t"), list(label.RUN_COLUMNS))
            self.assertTrue(all(len(line.split("\t")) == len(label.RUN_COLUMNS) for line in lines[1:]))
            rows = self.runs_rows()
            self.assertEqual(len(rows), 3 * (round_ + 1), "every run of every round is a row")
            latest = rows[-3:]
            self.assertEqual(sorted(row["name"] for row in latest), ["one", "three", "two"])
            self.assertEqual(len({row["run"] for row in rows}), len(rows), "no two runs share an id")
            self.assertEqual({row["status"] for row in latest}, {"complete"})
            for row in latest:
                # Two batches of the three sentences, each one call at $0.001.
                self.assertEqual((row["calls"], row["cost_usd"]), ("2", "0.00200000"), row["name"])
                self.assertEqual(json.loads(label.read(self.run_json(row["name"], row["run"])))["batches"], 2)
                tags = label.read(os.path.join(self.dir, "tags", f"{row['name']}.conllu"))
                self.assertEqual(re.findall(r"sent_id = (\S+)", tags), ["d1", "d2", "d3"])
            calls = [row for row in self.ledger().booked().values() if row["state"] != "run"]
            self.assertEqual(len(calls), 6 * (round_ + 1))
            self.assertEqual({row["state"] for row in calls}, {"settled"}, "every call booked was settled")
            self.assertAlmostEqual(self.ledger().total(), 0.006 * (round_ + 1))

    def test_a_calls_file_another_process_is_appending_to_is_read_without_its_last_part_line(self):
        self.runner(FakeTransport(answer_all)).tag("one")
        path = os.path.join(self.dir, "raw", "one", "r1", "calls.jsonl")
        whole = label.read(path)
        with open(path, "a", encoding="utf-8") as handle:
            handle.write('{"kind": "batch-03", "retr')
        rows = self.runner(None).write_runs()
        self.assertEqual(rows[0]["calls"], 2, "the line still being written is not a call yet")
        label.write(path, '{"kind": "batch-01", "retr\n' + whole)
        with self.assertRaises(ValueError, msg="a bad line that is not the last is an error"):
            self.runner(None).write_runs()

    def run_json(self, name, run):
        return os.path.join(self.dir, "raw", name, run, "run.json")


class KeySafetyTests(Base):
    SECRET = "SECRETBYTES"

    def run_main(self, key, transport, *extra):
        os.environ["OPENROUTER_API_KEY"] = key
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.main(["tag", "--dir", self.dir, "--max-usd", "1", "--voter", "qwen", *extra],
                              transport=transport, gold=FakeGold())
        return code, out.getvalue(), err.getvalue()

    def assert_nowhere(self, *outputs):
        for text in outputs:
            self.assertNotIn(self.SECRET, text)
            self.assertNotIn("Traceback", text)
        for folder, _, names in os.walk(self.root):
            for name in names:
                with open(os.path.join(folder, name), "rb") as handle:
                    self.assertNotIn(self.SECRET.encode(), handle.read(), os.path.join(folder, name))

    def with_config(self):
        """`main` loads the shipped config, which pins real endpoints; these tests fake its listing."""
        shipped = label.load_config()
        listing = {"data": {"endpoints": [
            {"tag": model["provider"], "provider_name": "P", "quantization": (model.get("quantizations") or ["x"])[0],
             "pricing": {"prompt": "0.000001", "completion": "0.000002"},
             "supported_parameters": ["max_tokens", "temperature", "reasoning"]}
            for model in shipped["models"].values()]}}
        return listing

    def test_a_key_with_a_newline_inside_is_refused_and_no_byte_of_it_appears_anywhere(self):
        transport = FakeTransport(answer_all, self.with_config())
        code, out, err = self.run_main(f"sk-{self.SECRET}\nmore-key-bytes", transport)
        self.assertEqual(code, 2)
        self.assertIn("not shown", err)
        self.assertEqual(transport.posts, [])
        self.assert_nowhere(out, err)
        self.assertNotIn("more-key-bytes", out + err)

    def test_a_trailing_newline_is_stripped_and_the_key_sent_is_clean(self):
        transport = FakeTransport(answer_all)
        os.environ["OPENROUTER_API_KEY"] = f"sk-{self.SECRET}\n"
        self.runner(transport).tag("two", limit=1)
        self.assertEqual(set(transport.keys), {f"sk-{self.SECRET}"})

    def test_an_exception_that_holds_the_key_is_never_printed_with_its_message_or_a_traceback(self):
        class Leaky(FakeTransport):
            def post(self, url, body, key, timeout):
                raise ValueError(f"Invalid header value b'Bearer {key}'")

        transport = Leaky(answer_all, self.with_config())
        code, out, err = self.run_main(f"sk-{self.SECRET}", transport)
        self.assertEqual(code, 1)
        self.assertIn("internal error (ValueError)", err)
        self.assert_nowhere(out, err)

    def test_an_error_message_that_holds_the_key_is_redacted(self):
        class Echo(FakeTransport):
            def post(self, url, body, key, timeout):
                raise openrouter.ApiError(f"HTTP 401: bad key {key}")

        transport = Echo(answer_all, self.with_config())
        code, out, err = self.run_main(f"sk-{self.SECRET}", transport)
        self.assertEqual(code, 2)
        self.assertIn("<key>", err)
        self.assert_nowhere(out, err)

    def test_the_rust_stages_are_run_without_the_key_in_their_environment(self):
        tool = os.path.join(self.root, "fake-gold")
        dump = os.path.join(self.root, "env.txt")
        label.write(tool, f"#!/bin/sh\nenv > {dump}\n")
        os.chmod(tool, os.stat(tool).st_mode | stat.S_IXUSR)
        label.GoldCli(tool).batches(self.dir, 5)
        env = label.read(dump)
        self.assertIn("PATH=", env)
        self.assertNotIn("OPENROUTER_API_KEY", env)
        self.assertNotIn("SECRETVALUE", env)


class ProviderTests(Base):
    def test_a_reply_that_names_another_model_is_refused_before_it_is_saved(self):
        def respond(body, count):
            response = answer_all(body)
            response["model"] = "y/another"
            return response

        runner = self.runner(FakeTransport(respond))
        with self.assertRaisesRegex(label.EndpointExhausted, "names another model than the pinned `x/two`"):
            runner.tag("two", limit=1)
        folder = os.path.join(self.dir, "raw", "two", "r1")
        self.assertEqual([f for f in os.listdir(folder) if f.endswith((".reply.txt", ".lines.txt"))], [])
        self.assertTrue(os.path.isfile(os.path.join(folder, "batch-01.rejected.json")))
        self.assertGreater(self.ledger().total(), 0, "it was billed, and it is booked")

    def test_a_reply_from_the_wrong_provider_is_not_saved_either(self):
        runner = self.runner(FakeTransport(lambda body, count: chat("d1: N.s", provider="Elsewhere")))
        with self.assertRaises(label.EndpointExhausted):
            runner.tag("two", limit=1)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "two", "r1", "batch-01.reply.txt")))

    def test_a_reply_that_names_no_model_is_refused(self):
        def respond(body, count):
            response = answer_all(body)
            response["model"] = None
            return response

        with self.assertRaisesRegex(label.EndpointExhausted, "names another model than the pinned `x/two`"):
            self.runner(FakeTransport(respond)).tag("two", limit=1)

    def test_a_dated_version_of_the_pinned_model_is_accepted_and_recorded(self):
        def respond(body, count):
            response = answer_all(body)
            response["model"] = body["model"] + "-20261001"
            return response

        self.runner(FakeTransport(respond)).tag("two", limit=1)
        self.assertEqual(self.runs_rows()[0]["reply_model"], "x/two-20261001")

    def test_provider_and_model_are_saved_beside_every_reply(self):
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        saved = json.loads(label.read(os.path.join(self.dir, "raw", "two", "r1", "batch-01.meta.json")))
        self.assertEqual((saved["provider"], saved["model"], saved["endpoint"]), ("Bare", "x/two", "bare"))

    def test_a_resume_checks_the_saved_provider_and_model_again(self):
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        path = os.path.join(self.dir, "raw", "two", "r1", "batch-01.meta.json")
        saved = json.loads(label.read(path))
        later = FakeTransport(answer_all)
        # Unchanged: the saved reply is used and nothing is asked for it.
        self.runner(later).tag("two", limit=1, resume="r1")
        self.assertEqual(len(later.posts), 0)
        for field, value, why in (("provider", "Elsewhere", "came from another provider than the pinned `Bare`"), ("model", "y/other", "names another model than the pinned `x/two`")):
            label.write(path, json.dumps({**saved, field: value}))
            with self.assertRaisesRegex(openrouter.ProviderMismatch, why):
                self.runner(later).tag("two", limit=1, resume="r1")
        os.remove(path)
        self.runner(later).tag("two", limit=1, resume="r1")
        self.assertEqual(len(later.posts), 1, "a reply with no record beside it is asked again")
        self.assertTrue(any("no record beside it" in line for line in self.warned))

    def test_reasoning_tokens_when_reasoning_was_switched_off_is_an_error(self):
        transport = FakeTransport(lambda body, count: chat("d1: N.s", provider="Host", reasoning=40))
        with self.assertRaisesRegex(openrouter.ApiError, "40 reasoning tokens with reasoning off"):
            self.runner(transport).tag("one", limit=1)


class ResumeTests(Base):
    def args(self, *more):
        return label.parser().parse_args(["tag", "--dir", self.dir, "--max-usd", "10", *more])

    def command(self, transport, *more, config=CONFIG):
        config = copy.deepcopy(config)
        config["settings"].update(pause_s=0, backoff_s=0)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            code = label.command_tag(self.args(*more), config, transport, FakeGold())
        return code, out.getvalue()

    def test_resume_takes_exactly_one_voter_and_a_run_that_exists(self):
        with self.assertRaisesRegex(label.ConfigError, "exactly one --voter"):
            self.command(FakeTransport(answer_all), "--resume", "r1")
        with self.assertRaisesRegex(label.ConfigError, "exactly one --voter"):
            self.command(FakeTransport(answer_all), "--voter", "one", "--voter", "two", "--resume", "r1")
        with self.assertRaisesRegex(openrouter.ApiError, "r7 is not a run of two"):
            self.command(FakeTransport(answer_all), "--voter", "two", "--resume", "r7")

    def test_each_voter_of_a_resume_has_its_own_run_id(self):
        transport = FakeTransport(answer_all)
        self.command(transport)
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1", "r2"])
        self.assertEqual([row["name"] for row in self.runs_rows()], ["one", "two"])
        self.command(transport, "--voter", "two", "--resume", "r2")
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1", "r2"], "a resume adds no run")

    def test_a_voter_with_a_complete_run_is_skipped_unless_again_is_given(self):
        transport = FakeTransport(answer_all)
        self.command(transport)
        calls = len(transport.posts)
        code, out = self.command(transport)
        self.assertEqual(code, 0)
        self.assertIn("already complete, skipped", out)
        self.assertEqual(len(transport.posts), calls)
        self.command(transport, "--voter", "two", "--again")
        self.assertGreater(len(transport.posts), calls)
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1", "r2", "r3"])

    def test_a_smoke_test_does_not_make_a_run_complete_and_is_not_continued_as_a_full_run(self):
        transport = FakeTransport(answer_all)
        self.command(transport, "--voter", "two", "--limit", "1")
        self.assertEqual(len(transport.posts), 1)
        self.command(transport, "--voter", "two")
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1", "r2"], "the full run is a run of its own")
        self.assertEqual(len(transport.posts), 3, "and asks both of its batches")
        code, out = self.command(transport, "--voter", "two")
        self.assertIn("already complete", out)

    def test_a_voter_with_no_good_line_for_a_sentence_abstains_and_the_run_exits_0(self):
        transport = FakeTransport(lambda body, count: chat("d1: N.s\nd2: N.s N.s N.s _\nd3: N.s N.s _"))
        code, out = self.command(transport, "--voter", "two", config=tolerant())
        self.assertEqual(code, 0)
        self.assertIn("abstains on 1 sentences", out)
        self.assertEqual(len(transport.posts), 4, "two batches, then the failed sentence twice more")

    def test_batches_are_written_afresh_every_time(self):
        gold = FakeGold()
        runner = self.runner(FakeTransport(answer_all), gold=gold)
        runner.batch_files()
        stale = os.path.join(self.dir, "batches", "batch-09.txt")
        label.write(stale, "d9: 1 stale\n")
        runner.batch_files()
        self.assertFalse(os.path.exists(stale))
        self.assertEqual(gold.calls.count("batches"), 2)


class PatienceTests(Base):
    """Rate limits and other transient failures: waits, a log of them, and no paying twice."""

    def runner(self, transport, **more):
        config = copy.deepcopy(more.pop("config", None) or CONFIG)
        config["settings"]["http_attempts"] = 8
        return super().runner(transport, config=config, **more)

    def refusing(self, failures, reason="HTTP 429", after=None, then=answer_all):
        state = {"left": failures}

        def respond(body, count):
            if state["left"]:
                state["left"] -= 1
                raise openrouter.Retryable(reason, after)
            return then(body)

        return FakeTransport(respond)

    def test_a_busy_server_is_asked_again_with_backoff_until_it_is_answered(self):
        transport = self.refusing(7, "HTTP 503")
        runner = self.runner(transport)
        runner.tag("two", limit=1)
        self.assertEqual(len(transport.posts), 8, "seven refusals and the answer")
        waits = [seconds for seconds in self.slept if seconds != 1.0]
        self.assertEqual(len(waits), 7)
        self.assertTrue(all(second >= first * 0.5 for first, second in zip(waits, waits[1:])))
        self.assertLessEqual(max(waits), 120)
        self.assertLessEqual(sum(waits), 600)
        booked = [row for row in self.ledger().booked().values() if row["state"] in ("reserved", "settled")]
        self.assertEqual(sorted(row["state"] for row in booked), ["reserved"] * 7 + ["settled"])

    def test_every_failed_attempt_stays_booked_and_the_call_gives_up_after_eight(self):
        runner = self.runner(self.refusing(99, "HTTP 503"))
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 503, after 8 attempts"):
            runner.tag("two", limit=1)
        reserved = [row for row in self.ledger().booked().values() if row["state"] == "reserved"]
        self.assertEqual(len(reserved), 8)

    def test_a_rate_limited_call_is_asked_four_times_with_backoff_and_then_given_up(self):
        transport = self.refusing(99)
        runner = self.runner(transport)
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, after 4 attempts .*the most a rate limit is asked"):
            runner.tag("two", limit=1)
        self.assertEqual(len(transport.posts), 4)
        waits = [seconds for seconds in self.slept if seconds != 1.0]
        self.assertEqual(len(waits), 3, "no wait after the fourth")
        self.assertLessEqual(sum(waits), 35.0)
        reserved = [row for row in self.ledger().booked().values() if row["state"] == "reserved"]
        self.assertEqual(len(reserved), 4)

    def test_a_rate_limit_after_a_server_error_counts_only_the_rate_limits(self):
        seen = []

        def respond(body, count):
            seen.append(count)
            if count <= 3:
                raise openrouter.Retryable("HTTP 503")
            if count <= 6:
                raise openrouter.Retryable("HTTP 429")
            return answer_all(body)

        transport = FakeTransport(respond)
        self.runner(transport).tag("two", limit=1)
        self.assertEqual(len(transport.posts), 7, "three 503 and three 429 are within 8 and 4")

    def test_a_rate_limit_that_asks_for_more_than_the_longest_wait_is_given_up_at_once(self):
        transport = self.refusing(99, after=300.0)
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, with a wait of 300 s asked for"):
            self.runner(transport).tag("two", limit=1)
        self.assertEqual(len(transport.posts), 1)
        self.assertEqual([seconds for seconds in self.slept if seconds != 1.0], [], "no wait")

    def test_the_endpoint_listing_waits_out_a_rate_limit_it_has_nowhere_else_to_go_with(self):
        class Limited(FakeTransport):
            limited = 6

            def get(self, url, timeout):
                if self.limited:
                    self.limited -= 1
                    raise openrouter.Retryable("HTTP 429", after=45.0 if self.limited == 3 else None)
                return super().get(url, timeout)

        transport = Limited(answer_all)
        self.runner(transport).tag("two", limit=1)
        self.assertEqual(len(transport.posts), 1)
        waits = [seconds for seconds in self.slept if seconds != 1.0]
        self.assertEqual(len(waits), 6, "six rate limits, past the four a call to an endpoint is given")
        self.assertTrue(any(wait >= 45.0 for wait in waits), "a Retry-After is honoured")

    def test_the_endpoint_listing_gives_up_after_http_attempts_of_rate_limits(self):
        class Limited(FakeTransport):
            def get(self, url, timeout):
                self.gets.append(url)
                raise openrouter.Retryable("HTTP 429")

        transport = Limited(answer_all)
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, after 8 attempts"):
            self.runner(transport).tag("two", limit=1)
        self.assertEqual((len(transport.gets), transport.posts), (8, []))

    def test_a_server_error_that_asks_for_a_long_wait_still_waits_for_it(self):
        transport = self.refusing(1, "HTTP 503", after=300.0)
        self.runner(transport).tag("two", limit=1)
        self.assertEqual(len(transport.posts), 2)
        self.assertEqual([seconds for seconds in self.slept if seconds != 1.0][0] >= 300.0, True)

    def test_retry_after_is_honoured(self):
        runner = self.runner(self.refusing(2, after=45.0))
        runner.tag("two", limit=1)
        waits = [seconds for seconds in self.slept if seconds != 1.0]
        self.assertTrue(all(45.0 <= wait <= 46.0 for wait in waits), waits)

    def test_a_timeout_or_a_reset_connection_is_asked_again_like_a_rate_limit(self):
        for reason in ("timeout", "ConnectionResetError", "HTTP 503"):
            self.slept.clear()
            transport = self.refusing(2, reason)
            self.runner(transport).tag("two", limit=1, again=True)
            self.assertEqual(len(transport.posts), 3, reason)

    def test_each_wait_is_logged_in_one_line_with_no_secret(self):
        runner = self.runner(self.refusing(2))
        runner.tag("two", limit=1)
        self.assertEqual(len(self.warned), 2)
        for number, line in enumerate(self.warned, 1):
            self.assertRegex(line, rf"^label: two r1 batch-01: attempt {number}/4 failed \(HTTP 429\); waiting \d+ s$")
        text = "\n".join(self.warned + self.said)
        for secret in ("SECRETVALUE", "Bearer", "Authorization", "messages", "d1:"):
            self.assertNotIn(secret, text)

    def test_the_log_goes_to_stderr_by_default_and_names_an_exception_by_its_type_only(self):
        class Leaky(FakeTransport):
            def post(self, url, body, key, timeout):
                raise openrouter.Retryable("ConnectionResetError")

        out, err = io.StringIO(), io.StringIO()
        config = copy.deepcopy(CONFIG)
        config["settings"]["http_attempts"] = 8
        runner = label.Runner(self.dir, config, label.Prompts(), Leaky(answer_all), FakeGold(), 10.0,
                              sleep=lambda seconds: None, say=lambda text: None)
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            with self.assertRaises(openrouter.ApiError):
                runner.tag("two", limit=1)
        self.assertIn("attempt 1/8 failed (ConnectionResetError)", err.getvalue())
        self.assertEqual(out.getvalue(), "")
        self.assertNotIn("SECRETVALUE", err.getvalue())

    def test_a_pause_follows_each_call_made_and_none_a_saved_reply(self):
        transport = FakeTransport(answer_all)
        runner = self.runner(transport)
        runner.tag("two", limit=1)
        self.assertEqual(self.slept, [1.0])
        self.slept.clear()
        self.runner(transport).tag("two", limit=1, resume="r1")
        self.assertEqual(self.slept, [], "a saved reply is not asked and not waited for")
        config = copy.deepcopy(CONFIG)
        config["settings"]["pause_s"] = 2.5
        self.slept.clear()
        self.runner(FakeTransport(answer_all), config=config).tag("two", limit=1, again=True)
        self.assertEqual(self.slept, [2.5])

    def test_the_shipped_settings_are_the_ones_the_pilot_needs(self):
        settings = label.load_config()["settings"]
        self.assertEqual(settings["http_attempts"], 8)
        self.assertLessEqual(settings["max_wait_s"], 600)
        self.assertEqual(settings["pause_s"], 1.0)

    def test_a_setting_that_is_not_a_number_of_seconds_is_refused(self):
        for bad in (-1, "5", True):
            config = copy.deepcopy(label.load_config())
            config["settings"]["pause_s"] = bad
            path = os.path.join(self.root, "voters.json")
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "settings.pause_s"):
                label.load_config(path)


class AutoResumeTests(Base):
    """A rerun continues what stopped, and never pays twice."""

    def runner(self, transport, **more):
        config = copy.deepcopy(more.pop("config", None) or CONFIG)
        config["settings"]["http_attempts"] = 8
        return super().runner(transport, config=config, **more)

    def stopping_at(self, batch):
        """A transport that answers, but refuses outright from the batch with this many sentences asked."""

        def respond(body, count):
            if count >= batch:
                raise openrouter.ApiError("HTTP 400: stop here")
            return answer_all(body)

        return FakeTransport(respond)

    def test_a_rerun_after_a_stop_continues_the_run_and_asks_only_what_is_missing(self):
        first = self.stopping_at(2)
        with self.assertRaisesRegex(openrouter.ApiError, "stop here"):
            self.runner(first).tag("two")
        self.assertEqual(len(first.posts), 2, "one batch answered, one refused")
        before = self.ledger().total()
        saved = {row["id"]: row for row in self.ledger().booked().values() if row["state"] == "settled"}
        second = FakeTransport(answer_all)
        runner = self.runner(second)
        run, left = runner.tag("two")
        self.assertEqual((run, left), ("r1", []))
        self.assertEqual(len(second.posts), 1, "the second batch only; the first is not asked twice")
        self.assertEqual(asked_ids(second.posts[0]), ["d3"])
        self.assertTrue(any("continuing r1" in line for line in self.said))
        after = {row["id"]: row for row in self.ledger().booked().values() if row["state"] == "settled"}
        for ident, row in saved.items():
            self.assertEqual(after[ident], row, "what was saved is booked as it was")
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1"])
        self.assertGreaterEqual(self.ledger().total(), before)

    def test_a_rate_limit_that_gave_up_on_every_endpoint_is_asked_afresh_by_the_next_invocation(self):
        state = {"left": 99}

        def respond(body, count):
            if count > 1 and state["left"]:
                raise openrouter.Retryable("HTTP 429")
            return answer_all(body)

        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, after 4 attempts"):
            self.runner(FakeTransport(respond)).tag("two")
        second = FakeTransport(answer_all)
        run, _ = self.runner(second).tag("two")
        self.assertEqual((run, len(second.posts)), ("r2", 2), "a new run at the first endpoint asks both batches")

    def test_again_makes_a_new_run_and_asks_everything(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        second = FakeTransport(answer_all)
        run, _ = self.runner(second).tag("two", again=True)
        self.assertEqual(run, "r2")
        self.assertEqual(len(second.posts), 2)

    def test_the_saved_replies_provider_and_model_are_checked_again_on_the_way(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        path = os.path.join(self.dir, "raw", "two", "r1", "batch-01.meta.json")
        label.write(path, json.dumps({**json.loads(label.read(path)), "model": "y/other"}))
        second = FakeTransport(answer_all)
        with self.assertRaisesRegex(openrouter.ProviderMismatch, "names another model than the pinned `x/two`"):
            self.runner(second).tag("two")
        self.assertEqual(second.posts, [])

    def test_a_saved_reply_for_another_request_or_with_no_hash_is_asked_again(self):
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        path = os.path.join(self.dir, "raw", "two", "r1", "batch-01.meta.json")
        meta = json.loads(label.read(path))
        self.assertEqual(len(meta["request_sha256"]), 64)
        # Made by a version that did not save a hash: not known to be for this request, so asked
        # again.
        del meta["request_sha256"]
        label.write(path, json.dumps(meta))
        again = FakeTransport(answer_all)
        self.runner(again).tag("two", limit=1, resume="r1")
        self.assertEqual(len(again.posts), 1)
        self.assertTrue(any("no record of its request" in line for line in self.warned))
        meta = json.loads(label.read(path))
        # A hash of another request: a different call, and asked.
        label.write(path, json.dumps({**meta, "request_sha256": "0" * 64}))
        other = FakeTransport(answer_all)
        runner = self.runner(other)
        runner.tag("two", limit=1, resume="r1")
        self.assertEqual(len(other.posts), 1)
        self.assertTrue(any("another request" in line for line in self.warned))

    def test_judge_continues_the_adjudicator_run_that_stopped(self):
        gold = FakeGold()

        def respond(body, count):
            if "Slots:" in body["messages"][1]["content"]:
                raise openrouter.ApiError("HTTP 400: stop here")
            return answer_all(body)

        runner = self.runner(FakeTransport(respond), gold=gold)
        runner.tag("one")
        runner.tag("two")
        with self.assertRaises(openrouter.ApiError):
            runner.judge("merge", [("one", False), ("two", False)])
        second = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"))
        self.assertEqual(self.runner(second, gold=gold).judge("merge", [("one", False), ("two", False)]), {})
        self.assertEqual([row["run"] for row in self.runs_rows() if row["role"] == "adjudicator"], ["r3"])
        self.assertTrue(any("continuing r3" in line for line in self.said))

    def test_judge_again_makes_a_new_adjudicator_run(self):
        gold = FakeGold()
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare")
                                  if "Slots:" in body["messages"][1]["content"] else answer_all(body))
        runner = self.runner(transport, gold=gold)
        runner.tag("one")
        runner.tag("two")
        runner.judge("merge", [("one", False), ("two", False)])
        runner.judge("merge", [("one", False), ("two", False)], again=True)
        self.assertEqual([row["run"] for row in self.runs_rows() if row["role"] == "adjudicator"], ["r3", "r4"])


class RoundThreeTests(Base):
    """Smoke runs, a run's record, the adjudicator's scope, crashes between files, refused
    replies that are not paid for twice, and the endpoints a model may fall back to."""

    def runner(self, transport, **more):
        config = copy.deepcopy(more.pop("config", None) or CONFIG)
        config["settings"]["http_attempts"] = 8
        return super().runner(transport, config=config, **more)

    def stopping_at(self, batch):
        def respond(body, count):
            if count >= batch:
                raise openrouter.ApiError("HTTP 400: stop here")
            return answer_all(body)

        return FakeTransport(respond)

    def run_json(self, name, run):
        return os.path.join(self.dir, "raw", name, run, "run.json")

    # -- 1. smoke runs

    def test_a_smoke_run_never_continues_a_full_run_that_stopped(self):
        with self.assertRaisesRegex(openrouter.ApiError, "stop here"):
            self.runner(self.stopping_at(2)).tag("two")
        smoke = FakeTransport(answer_all)
        run, _ = self.runner(smoke).tag("two", limit=1)
        self.assertEqual(run, "r2")
        self.assertEqual(len(smoke.posts), 1)
        self.assertEqual(json.loads(label.read(self.run_json("two", "r2")))["limit"], 1)
        rest = FakeTransport(answer_all)
        run, _ = self.runner(rest).tag("two")
        self.assertEqual(run, "r1", "the full run is the one a rerun continues, not the newer smoke run")
        self.assertEqual(len(rest.posts), 1)

    def test_a_smoke_run_after_a_complete_run_does_not_hide_it(self):
        self.runner(FakeTransport(answer_all)).tag("two")
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        runner = self.runner(None)
        self.assertEqual(runner.complete_run("two"), "r1")
        self.assertIsNone(runner.incomplete_run("two"))

    def test_a_smoke_run_cannot_be_resumed_as_a_full_run_nor_the_reverse(self):
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        with self.assertRaisesRegex(openrouter.ApiError, "other limit"):
            self.runner(FakeTransport(answer_all)).tag("two", resume="r1")
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        with self.assertRaisesRegex(openrouter.ApiError, "other limit"):
            self.runner(FakeTransport(answer_all)).tag("two", limit=1, resume="r2")

    # -- 2. a run's record

    def test_continuing_a_run_keeps_its_record_as_it_was_written(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        before = label.read(self.run_json("two", "r1"))
        self.runner(FakeTransport(answer_all)).tag("two")
        saved = json.loads(label.read(self.run_json("two", "r1")))
        self.assertEqual({key: value for key, value in saved.items() if key not in ("complete", "abstaining")},
                         {key: value for key, value in json.loads(before).items()})
        self.assertTrue(saved["complete"])
        self.assertEqual(saved["abstaining"], 0, "the end of a run adds how many sentences abstain")

    def test_a_run_is_refused_when_continuing_would_change_its_prompt_or_settings(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        before = label.read(self.run_json("two", "r1"))
        booked = len(self.ledger().booked())
        other_prompt = self.runner(FakeTransport(answer_all))
        other_prompt.prompts.sha256 = "0" * 64
        with self.assertRaisesRegex(openrouter.ApiError, "other prompt_sha256 than it would have now"):
            other_prompt.tag("two")
        config = copy.deepcopy(CONFIG)
        config["models"]["two"]["max_tokens"] = 999
        transport = FakeTransport(answer_all)
        with self.assertRaisesRegex(openrouter.ApiError, "other request than it would have now"):
            self.runner(transport, config=config).tag("two")
        self.assertEqual(transport.posts, [])
        self.assertEqual(label.read(self.run_json("two", "r1")), before, "its record is not rewritten")
        self.assertEqual(len(self.ledger().booked()), booked, "and nothing was booked for either refusal")

    def test_a_saved_reply_with_no_hash_is_asked_again_when_the_run_is_continued(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(self.stopping_at(2)).tag("two")
        path = os.path.join(self.dir, "raw", "two", "r1", "batch-01.meta.json")
        meta = json.loads(label.read(path))
        del meta["request_sha256"]
        label.write(path, json.dumps(meta))
        second = FakeTransport(answer_all)
        self.runner(second).tag("two")
        self.assertEqual(len(second.posts), 2, "both batches: the one with no hash is asked again")

    # -- 3. the adjudicator's scope

    def tagged(self, gold):
        runner = self.runner(None, gold=gold)
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all), gold=gold).tag(name)
        return runner

    def stopped_judge(self, gold, into, voters, settle_from=None):
        def respond(body, count):
            raise openrouter.ApiError("HTTP 400: stop here")

        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(respond), gold=gold).judge(into, voters, settle_from=settle_from)

    def test_the_adjudicator_continues_only_a_run_for_the_same_merge_directory(self):
        gold = FakeGold()
        self.tagged(gold)
        voters = [("one", False), ("two", False)]
        self.stopped_judge(gold, "merge-spacy", voters)
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"))
        self.assertEqual(self.runner(transport, gold=gold).judge("merge", voters), {})
        adjudicator = [row["run"] for row in self.runs_rows() if row["role"] == "adjudicator"]
        self.assertEqual(adjudicator, ["r3", "r4"], "a run for `merge`, not the stopped one for `merge-spacy`")
        self.assertEqual(json.loads(label.read(self.run_json("judge", "r3")))["scope"]["into"], "merge-spacy")
        later = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"))
        self.runner(later, gold=gold).judge("merge-spacy", voters)
        self.assertTrue(any("continuing r3" in line for line in self.said))
        self.assertEqual(len(later.posts), 1)

    def test_the_adjudicator_continues_a_spacy_run_only_in_spacy_mode_and_with_resume(self):
        gold = FakeGold()
        runner = self.tagged(gold)
        plain = [("one", False), ("two", False)]
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"))
        self.runner(transport, gold=gold).judge("merge", plain)
        gold.dispute = ["d1.2", "d2.3", "d3.2"]
        spacy = plain + [("spacy", True)]
        self.stopped_judge(gold, "merge-spacy", spacy, settle_from="merge")
        spacy_run = [row["run"] for row in self.runs_rows() if row["role"] == "adjudicator"][-1]
        args = label.parser().parse_args(
            ["judge", "--dir", self.dir, "--max-usd", "10", "--into", "merge-spacy", "--spacy"])
        second = FakeTransport(lambda body, count: chat("d3.2: N.s | z", provider="Bare"))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(label.command_judge(args, self.fast(CONFIG), second, gold), 0)
        self.assertEqual(len(second.posts), 1)
        record = json.loads(label.read(self.run_json("judge", spacy_run)))
        self.assertEqual(record["scope"], {"into": "merge-spacy", "voters": ["one", "two", "spacy"],
                                           "spacy": True, "settle_from": "merge", "same_votes": False,
                                        "voter_runs": [["one", "r1"], ["two", "r2"], ["spacy", "-"]],
                                        "min_voters": 3, "adjudicator": "judge"})
        self.assertTrue(record["complete"], "the spaCy run was the one continued")
        self.assertEqual([row["run"] for row in self.runs_rows() if row["role"] == "adjudicator"].count(spacy_run), 1)

    def test_an_adjudicator_run_resumed_by_name_for_another_scope_is_refused(self):
        gold = FakeGold()
        self.tagged(gold)
        voters = [("one", False), ("two", False)]
        self.stopped_judge(gold, "merge-spacy", voters)
        with self.assertRaisesRegex(openrouter.ApiError, "other scope"):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge", voters, resume="r3")

    def fast(self, config):
        config = copy.deepcopy(config)
        config["settings"].update(pause_s=0, backoff_s=0, http_attempts=8)
        return config

    # -- 4. crashes between files

    def test_a_crash_between_the_reply_and_its_record_leaves_a_reply_that_is_not_reused(self):
        real = label.write_atomic

        def crash_on_record(path, text):
            if path.endswith("batch-01.meta.json"):
                raise RuntimeError("killed")
            real(path, text)

        label.write_atomic = crash_on_record
        try:
            with self.assertRaises(RuntimeError):
                self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        finally:
            label.write_atomic = real
        folder = os.path.join(self.dir, "raw", "two", "r1")
        self.assertTrue(os.path.isfile(os.path.join(folder, "batch-01.reply.txt")))
        self.assertFalse(os.path.exists(os.path.join(folder, "batch-01.meta.json")))
        second = FakeTransport(answer_all)
        self.runner(second).tag("two", limit=1, resume="r1")
        self.assertEqual(len(second.posts), 1, "the reply with no record is asked again")
        self.assertTrue(os.path.isfile(os.path.join(folder, "batch-01.meta.json")))
        self.assertEqual([name for name in os.listdir(folder) if ".tmp" in name], [])

    def test_the_old_reply_is_gone_before_the_new_call_and_stays_gone_if_it_fails(self):
        runner = self.runner(FakeTransport(answer_all))
        meta, endpoint, config = runner.start_run("two", "voter")
        runner.ask(meta, endpoint, config, "system", "first", "batch-01")
        folder = os.path.join(self.dir, "raw", "two", "r1")
        reply = os.path.join(folder, "batch-01.reply.txt")
        label.write(reply, "d1: N.s\n")
        record = os.path.join(folder, "batch-01.meta.json")
        label.write(record, json.dumps({**json.loads(label.read(record)), "request_sha256": "0" * 64}))

        def refuse(body, count):
            raise openrouter.ApiError("HTTP 400: nope")

        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(refuse)).ask(meta, endpoint, config, "system", "second", "batch-01")
        self.assertFalse(os.path.exists(reply), "no old reply under a new request")
        self.assertFalse(os.path.exists(record))

    def test_files_are_written_whole(self):
        path = os.path.join(self.root, "a", "b.txt")
        label.write_atomic(path, "one\n")
        label.write_atomic(path, "two\n")
        self.assertEqual(label.read(path), "two\n")
        self.assertEqual(os.listdir(os.path.dirname(path)), ["b.txt"])

    # -- 5. statuses

    def test_the_gateway_statuses_are_asked_again(self):
        for status in (408, 425, 429, 500, 502, 503, 504, 520, 521, 522, 523, 524, 529):
            self.assertIn(status, openrouter.RETRYABLE)
        for status in (400, 401, 402, 403, 404, 413, 501):
            self.assertNotIn(status, openrouter.RETRYABLE)
        import urllib.error

        class Opener:
            def open(self, request, timeout):
                raise urllib.error.HTTPError("http://x", 529, "overloaded", {}, io.BytesIO(b"busy"))

        saved = openrouter._OPENER
        openrouter._OPENER = Opener()
        try:
            with self.assertRaises(openrouter.Retryable) as caught:
                openrouter.Urllib._send(object(), 1)
        finally:
            openrouter._OPENER = saved
        self.assertEqual((str(caught.exception), caught.exception.status), ("HTTP 529", 529))

    def send_error(self, status, body):
        import urllib.error

        class Opener:
            def open(self, request, timeout):
                raise urllib.error.HTTPError("http://x", status, "no", {}, io.BytesIO(body))

        saved = openrouter._OPENER
        openrouter._OPENER = Opener()
        try:
            return openrouter.Urllib._send(object(), 1)
        finally:
            openrouter._OPENER = saved

    def test_a_429_names_the_limit_source_the_error_body_gives_and_nothing_else_of_it(self):
        body = json.dumps({"error": {"code": 429, "message": "SECRETWORDS rate limited",
                                     "metadata": {"limit_source": "upstream_provider_shared_pool", "raw": "SECRETRAW"}}})
        with self.assertRaises(openrouter.Retryable) as caught:
            self.send_error(429, body.encode("utf-8"))
        error = caught.exception
        self.assertEqual(str(error), "HTTP 429 (upstream_provider_shared_pool)")
        self.assertEqual((error.status, error.owned), (429, True))
        self.assertNotIn("SECRET", str(error))

    def test_a_429_without_a_usable_limit_source_is_plain(self):
        for body in (b"", b"<html>busy</html>", b"[]", b'{"error": "x"}', b'{"error": {"metadata": {}}}',
                     b'{"error": {"metadata": {"limit_source": "Bad Source"}}}',
                     b'{"error": {"metadata": {"limit_source": 7}}}',
                     b'{"error": {"metadata": {"limit_source": "' + b"a" * 41 + b'"}}}',
                     b'{"error": {"metadata": {"limit_source": "bad\nline"}}}'):
            with self.assertRaises(openrouter.Retryable) as caught:
                self.send_error(429, body)
            self.assertEqual(str(caught.exception), "HTTP 429", body)

    def test_a_429_body_nested_too_deep_to_parse_is_plain_and_not_a_traceback(self):
        for body in (b"[" * 70000, b'{"error":' * 3000):
            with self.assertRaises(openrouter.Retryable) as caught:
                self.send_error(429, body)
            self.assertEqual(str(caught.exception), "HTTP 429")
        # Inside the bound, where how deep a parser goes depends on the interpreter: whatever it raises.
        body = b'{"error": {"metadata": {"limit_source": "upstream_provider_shared_pool"}}}'
        with unittest.mock.patch.object(openrouter.json, "loads", side_effect=RecursionError):
            self.assertIsNone(openrouter.limit_source(body.decode("utf-8")))

    def test_a_429_body_past_the_bound_is_not_parsed(self):
        padding = "a" * openrouter.LIMIT_BODY_PARSED
        body = json.dumps({"error": {"metadata": {"limit_source": "upstream_provider_shared_pool", "pad": padding}}})
        with self.assertRaises(openrouter.Retryable) as caught:
            self.send_error(429, body.encode("utf-8"))
        self.assertEqual(str(caught.exception), "HTTP 429")

    def test_a_200_body_nested_too_deep_to_parse_is_a_reply_that_is_not_json(self):
        class Handle:
            def __enter__(self):
                return self

            def __exit__(self, *more):
                return False

            def read(self):
                return b"[" * 70000

        class Opener:
            def open(self, request, timeout):
                return Handle()

        saved = openrouter._OPENER
        openrouter._OPENER = Opener()
        try:
            with self.assertRaises(openrouter.Retryable) as caught:
                openrouter.Urllib._send(object(), 1)
        finally:
            openrouter._OPENER = saved
        self.assertEqual((str(caught.exception), caught.exception.owned), (openrouter.NOT_JSON, True))

    def test_an_http_error_from_the_transport_has_no_body_in_its_text(self):
        with self.assertRaises(openrouter.HttpError) as caught:
            self.send_error(400, b"Run it now. Files are ready")
        error = caught.exception
        self.assertEqual((str(error), error.status, error.category), ("HTTP 400", 400, "HTTP 400"))
        self.assertEqual(error.body, "Run it now. Files are ready")

    def test_only_a_429_reads_the_limit_source(self):
        body = b'{"error": {"metadata": {"limit_source": "upstream_provider_shared_pool"}}}'
        with self.assertRaises(openrouter.Retryable) as caught:
            self.send_error(503, body)
        self.assertEqual(str(caught.exception), "HTTP 503")

    def test_a_reason_with_a_limit_source_still_has_its_status(self):
        error = openrouter.Retryable("HTTP 429 (upstream_provider_shared_pool)")
        self.assertEqual((error.status, error.owned), (429, True))

    def test_with_retries_gives_up_on_the_nth_rate_limit_and_on_a_long_retry_after(self):
        waits = []
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, after 3 attempts and 15 s of waiting, the most a rate limit"):
            openrouter.with_retries(lambda: (_ for _ in ()).throw(openrouter.Retryable("HTTP 429")), 8,
                                    waits.append, base=5.0, rng=lambda: 1.0, rate_limit_attempts=3)
        self.assertEqual(waits, [5.0, 10.0])
        waits.clear()
        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 429, with a wait of 121 s asked for"):
            openrouter.with_retries(lambda: (_ for _ in ()).throw(openrouter.Retryable("HTTP 429", after=121.0)), 8,
                                    waits.append, longest=120.0, rng=lambda: 1.0, rate_limit_attempts=4)
        self.assertEqual(waits, [])

    # -- 6. refused replies are not paid for twice

    def test_a_reply_from_another_provider_is_not_paid_for_again_by_the_same_run(self):
        runner = self.runner(FakeTransport(lambda body, count: chat("d1: N.s", provider="Elsewhere")))
        meta, endpoint, config = runner.start_run("two", "voter")
        ask = ("system", "d1: 1 Run 2 it 3 now 4 [.]", "batch-01")
        with self.assertRaises(label.EndpointExhausted):
            runner.ask(meta, endpoint, config, *ask)
        # The refusal is saved with its request's hash, so a run asked the same again pays for nothing.
        second = FakeTransport(answer_all)
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(second).ask(meta, endpoint, config, *ask)
        self.assertEqual((second.posts, caught.exception.reason), ([], "reply from another provider"))
        self.assertIn("refused when it was paid for", str(caught.exception))

    def test_a_refused_reply_is_asked_again_once_the_request_changes_and_the_refusal_goes(self):
        cut = FakeTransport(lambda body, count: chat("d1: N.s", provider="Bare", finish="length"))
        runner = self.runner(cut)
        meta, endpoint, config = runner.start_run("two", "voter")
        with self.assertRaises(openrouter.ApiError):
            runner.ask(meta, endpoint, config, "system", "first", "batch-01")
        rejected = os.path.join(self.dir, "raw", "two", "r1", "batch-01.rejected.json")
        self.assertTrue(os.path.isfile(rejected))
        good = FakeTransport(answer_all)
        self.runner(good).ask(meta, endpoint, config, "system", "d1: 1 Run 2 it 3 now 4 [.]", "batch-01")
        self.assertEqual(len(good.posts), 1)
        self.assertFalse(os.path.exists(rejected))

    # -- 7. a judge with items open

    def test_a_judge_run_with_items_open_is_not_complete_and_its_rerun_pays_nothing(self):
        gold = FakeGold()
        self.tagged(gold)
        voters = [("one", False), ("two", False)]
        partial = FakeTransport(lambda body, count: chat("d1.2: N.p | x", provider="Bare"))
        left = self.runner(partial, gold=gold).judge("merge", voters)
        self.assertEqual(sorted(left), ["d2.3"])
        self.assertEqual(len(partial.posts), 3, "the part and two rounds of asking again")
        self.assertFalse(json.loads(label.read(self.run_json("judge", "r3"))).get("complete"))
        again = FakeTransport(lambda body, count: chat("d1.2: N.p | x", provider="Bare"))
        left = self.runner(again, gold=gold).judge("merge", voters)
        self.assertEqual(sorted(left), ["d2.3"])
        self.assertEqual(again.posts, [], "every saved reply is used again")
        self.assertTrue(any("continuing r3" in line for line in self.said))
        full = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"))
        self.assertEqual(self.runner(full, gold=gold).judge("merge", voters, again=True), {})
        self.assertTrue(json.loads(label.read(self.run_json("judge", "r4")))["complete"])

    # -- Retry-After above the most a call waits

    def test_a_server_error_with_a_retry_after_above_max_wait_stops_without_waiting_and_a_rerun_asks_afresh(self):
        state = {"calls": 0}

        def respond(body, count):
            state["calls"] += 1
            if count > 1:
                raise openrouter.Retryable("HTTP 503", after=700.0)
            return answer_all(body)

        with self.assertRaisesRegex(openrouter.ApiError, "HTTP 503, after 1 attempts and 0 s of waiting, the most allowed"):
            self.runner(FakeTransport(respond)).tag("two")
        self.assertEqual([seconds for seconds in self.slept if seconds not in (1.0,)], [])
        second = FakeTransport(answer_all)
        run, _ = self.runner(second).tag("two")
        self.assertEqual((run, len(second.posts)), ("r2", 2), "a new run at the first endpoint")

    # -- provider_fallback and --endpoint

    def args(self, *more):
        return label.parser().parse_args(["tag", "--dir", self.dir, "--max-usd", "10", *more])

    def command(self, transport, *more, config=None, gold=None):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.command_tag(self.args(*more), self.fast(config or CONFIG), transport, gold or FakeGold())
        return code, out.getvalue(), err.getvalue()

    def busy(self, reason="HTTP 429"):
        def respond(body, count):
            raise openrouter.Retryable(reason)

        return FakeTransport(respond, WIDE_LISTING)

    def test_the_shipped_config_lists_the_alternative_endpoints(self):
        models = label.load_config()["models"]
        self.assertEqual(models["deepseek"]["provider"], "gmicloud/fp8")
        self.assertNotIn("deepinfra/fp8", models["deepseek"]["provider_fallback"], "it loops until max_tokens")
        self.assertIn("streamlake/fp8", models["deepseek"]["provider_fallback"])
        self.assertEqual(models["qwen"]["quantizations"], ["fp8", "bf16"], "no other qwen endpoint lists bf16")
        self.assertEqual(models["qwen"]["provider"], "deepinfra/bf16", "calibration measures what nearly every part uses")
        self.assertEqual(models["mistral"]["provider_fallback"], ["mistral/eu"])

    def test_every_voters_endpoints_are_at_a_quantization_it_lists_and_none_is_fireworks(self):
        models = label.load_config()["models"]
        for name in label.load_config()["voters"]:
            model = models[name]
            tags = [model["provider"], *model["provider_fallback"]]
            self.assertGreaterEqual(len(tags), 2, f"{name} has a second endpoint")
            self.assertEqual(len(set(tags)), len(tags), name)
            for tag in tags:
                provider, _, quantization = tag.partition("/")
                self.assertIn(quantization, model["quantizations"], f"{name}: {tag} is not at a listed quantization")
                self.assertNotIn("fireworks", provider.lower(), name)
            self.assertEqual(model["provider"], tags[0], "the pin is first")
        self.assertNotIn("deepinfra/fp8", models["deepseek"]["provider_fallback"])

    def test_provider_fallback_must_be_a_list_of_tags_that_does_not_repeat_the_pin(self):
        for bad in ("alt/fp8", [3], ["alt/fp8", "alt/fp8"], ["host/fp8"]):
            config = copy.deepcopy(CONFIG)
            config["models"]["one"]["provider_fallback"] = bad
            path = os.path.join(self.root, "voters.json")
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "provider_fallback"):
                label.load_config(path)

    def test_the_command_for_a_new_run_starts_one_at_the_alternative_and_records_it(self):
        config = with_fallbacks(one=["alt/fp8"])
        transport = FakeTransport(answer_all, WIDE_LISTING)
        code, out, _ = self.command(transport, "--voter", "one", "--again", "--endpoint", "alt/fp8", config=config)
        self.assertEqual(code, 0)
        self.assertTrue(all(post["provider"]["order"] == ["alt/fp8"] for post in transport.posts))
        self.assertTrue(all(post["provider"]["quantizations"] == ["fp8"] for post in transport.posts))
        self.assertTrue(all(post["provider"]["allow_fallbacks"] is False for post in transport.posts))
        record = json.loads(label.read(self.run_json("one", "r1")))
        self.assertEqual((record["endpoint"], record["provider"]), ("alt/fp8", "Alt"))
        row = [row for row in self.runs_rows() if row["run"] == "r1"][0]
        self.assertEqual(row["endpoint"], "alt/fp8")

    def test_a_run_at_an_alternative_is_continued_there(self):
        config = with_fallbacks(one=["alt/fp8"])
        first = self.stopping_at_alt()
        with self.assertRaises(openrouter.ApiError):
            self.command(first, "--voter", "one", "--again", "--endpoint", "alt/fp8", config=config)
        second = FakeTransport(answer_all, WIDE_LISTING)
        self.command(second, "--voter", "one", config=config)
        self.assertEqual(len(second.posts), 1)
        self.assertEqual(second.posts[0]["provider"]["order"], ["alt/fp8"])
        self.assertEqual([row["run"] for row in self.runs_rows()], ["r1"])

    def stopping_at_alt(self):
        def respond(body, count):
            if count >= 2:
                raise openrouter.ApiError("HTTP 400: stop here")
            return answer_all(body)

        return FakeTransport(respond, WIDE_LISTING)

    def test_endpoint_must_be_one_the_model_lists_and_needs_one_voter(self):
        config = with_fallbacks(one=["alt/fp8"])
        with self.assertRaisesRegex(label.ConfigError, "`alt2/bf16` is not an endpoint of one"):
            self.command(FakeTransport(answer_all, WIDE_LISTING), "--voter", "one", "--endpoint", "alt2/bf16", config=config)
        with self.assertRaisesRegex(label.ConfigError, "exactly one --voter"):
            self.command(FakeTransport(answer_all, WIDE_LISTING), "--endpoint", "alt/fp8", config=config)
        # The model's pin is accepted by name.
        code, _, _ = self.command(FakeTransport(answer_all, WIDE_LISTING), "--voter", "one", "--endpoint", "host/fp8", config=config)
        self.assertEqual(code, 0)

    def test_a_run_may_not_be_resumed_at_another_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])
        with self.assertRaises(openrouter.ApiError):
            self.command(self.stopping_at_alt(), "--voter", "one", config=config)
        with self.assertRaisesRegex(openrouter.ApiError, "other endpoint than it would have now"):
            self.command(FakeTransport(answer_all, WIDE_LISTING), "--voter", "one", "--resume", "r1",
                         "--endpoint", "alt/fp8", config=config)

    def test_an_endpoint_flag_does_not_continue_a_run_at_another_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])
        with self.assertRaises(openrouter.ApiError):
            self.command(self.stopping_at_alt(), "--voter", "one", config=config)
        transport = FakeTransport(answer_all, WIDE_LISTING)
        self.command(transport, "--voter", "one", "--endpoint", "alt/fp8", config=config)
        self.assertEqual([row["endpoint"] for row in self.runs_rows()], ["host/fp8", "alt/fp8"])

    # -- cut-off replies

    def cut_when(self, test):
        """A responder that cuts a reply off when `test(asked ids)` holds, and answers otherwise."""

        def respond(body, count):
            ids = asked_ids(body)
            if test(ids):
                return chat("d1: N.s N.s", provider="Bare", finish="length")
            return answer_all(body)

        return FakeTransport(respond)

    def test_a_cut_off_reply_is_a_bad_reply_and_its_sentences_are_asked_again_in_halves(self):
        transport = self.cut_when(lambda ids: len(ids) > 1)
        run, left = self.runner(transport).tag("two")
        self.assertEqual((run, left), ("r1", []))
        # batch-01 (d1, d2) cut off, then d1 and d2 alone; batch-02 (d3) alone.
        self.assertEqual([asked_ids(body) for body in transport.posts], [["d1", "d2"], ["d1"], ["d2"], ["d3"]])
        folder = os.path.join(self.dir, "raw", "two", "r1")
        self.assertFalse(os.path.exists(os.path.join(folder, "batch-01.lines.txt")))
        for kind in ("batch-01-a", "batch-01-b", "batch-02"):
            self.assertTrue(os.path.isfile(os.path.join(folder, f"{kind}.lines.txt")), kind)
        settled = [row for row in self.ledger().booked().values() if row["state"] == "settled"]
        self.assertEqual(len(settled), 4, "each ask, the cut-off one too, is booked and settled")
        record = json.loads(label.read(self.run_json("two", "r1")))
        self.assertEqual(record["cut_off"], {"calls": 1, "alone": []})
        self.assertTrue(record["complete"])
        self.assertTrue(any("1 replies were cut off at max_tokens (1000)" in line and "0 sentences" in line
                            for line in self.said))

    def test_a_sentence_cut_off_alone_abstains_and_is_not_asked_again(self):
        transport = self.cut_when(lambda ids: "d2" in ids)
        run, left = self.runner(transport, config=tolerant()).tag("two")
        self.assertEqual(len(left), 1)
        self.assertTrue(left[0].startswith("d2"))
        self.assertEqual([asked_ids(body) for body in transport.posts], [["d1", "d2"], ["d1"], ["d2"], ["d3"]],
                         "no retry round asks for d2 again")
        record = json.loads(label.read(self.run_json("two", "r1")))
        self.assertEqual(record["cut_off"], {"calls": 2, "alone": ["d2"]})
        self.assertTrue(any("1 sentences were cut off even alone and abstain" in line for line in self.said))
        # A rerun of the complete run pays for nothing; naming it does not ask anything either.
        again = FakeTransport(answer_all)
        self.runner(again, config=tolerant()).tag("two", resume="r1")
        self.assertEqual(again.posts, [])

    def test_a_retry_that_is_cut_off_is_asked_again_in_halves_too(self):
        def respond(body, count):
            ids = asked_ids(body)
            user = body["messages"][1]["content"]
            if "codes for" in user or "no line for it" in user:
                if len(set(ids)) > 1:
                    return chat("d1: N.s", provider="Bare", finish="length")
                return answer_all(body)
            # The first ask: both sentences of batch-01 come back with the wrong number of codes.
            if ids == ["d1", "d2"]:
                return chat("d1: N.s\nd2: N.s", provider="Bare")
            return answer_all(body)

        transport = FakeTransport(respond)
        run, left = self.runner(transport).tag("two")
        self.assertEqual(left, [])
        kinds = sorted(name[:-len(".lines.txt")] for name in os.listdir(os.path.join(self.dir, "raw", "two", "r1"))
                       if name.startswith("retry") and name.endswith(".lines.txt"))
        self.assertEqual(kinds, ["retry-1-01-a", "retry-1-01-b"])

    def test_a_reply_cut_off_at_max_tokens_is_not_saved_and_is_not_paid_for_again_on_a_rerun(self):
        cut = FakeTransport(lambda body, count: chat("d1: N.s", provider="Bare", finish="length"))
        run, left = self.runner(cut, config=tolerant(1.0)).tag("two")
        self.assertEqual(len(left), 3, "every sentence abstains")
        folder = os.path.join(self.dir, "raw", "two", "r1")
        self.assertEqual([f for f in os.listdir(folder) if f.endswith(".reply.txt")], [])
        self.assertEqual([f for f in os.listdir(folder) if f.endswith(".lines.txt")], ["empty.lines.txt"])
        self.assertEqual(len(cut.posts), 4)
        second = FakeTransport(answer_all)
        self.runner(second, config=tolerant(1.0)).tag("two", resume="r1")
        self.assertEqual(second.posts, [], "the cut-off asks are refused again without a call")

    def test_a_cut_off_refusal_saved_before_the_flag_existed_is_still_a_cut_off(self):
        cut = FakeTransport(lambda body, count: chat("d1: N.s", provider="Bare", finish="length"))
        self.runner(cut, config=tolerant(1.0)).tag("two")
        folder = os.path.join(self.dir, "raw", "two", "r1")
        for name in os.listdir(folder):
            if name.endswith(".rejected.json"):
                path = os.path.join(folder, name)
                saved = json.loads(label.read(path))
                del saved["cutoff"]
                label.write(path, json.dumps(saved))
        second = FakeTransport(answer_all)
        run, left = self.runner(second, config=tolerant(1.0)).tag("two", resume="r1")
        self.assertEqual((run, second.posts, len(left)), ("r1", [], 3), "r1 goes on and asks for nothing")

    def test_a_cut_off_adjudicator_part_leaves_its_items_open_and_they_are_asked_again(self):
        gold = FakeGold()
        self.tagged(gold)
        state = {"cut": 1}

        def respond(body, count):
            if state["cut"]:
                state["cut"] -= 1
                return chat("d1.2: N.p | x", provider="Bare", finish="length")
            return chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare")

        runner = self.runner(FakeTransport(respond), gold=gold)
        left = runner.judge("merge", [("one", False), ("two", False)])
        self.assertEqual(left, {})
        self.assertTrue(any("1 replies were cut off" in line for line in self.said))

    # -- automatic fallback to the next endpoint

    def failing(self, tags, reason="HTTP 429"):
        """A transport at which every call to an endpoint in `tags` fails as a rate limit does."""

        def respond(body, count):
            if body["provider"]["order"][0] in tags:
                raise openrouter.Retryable(reason)
            return answer_all(body)

        return FakeTransport(respond, WIDE_LISTING)

    def test_an_endpoint_that_keeps_failing_is_abandoned_and_the_next_one_gets_a_new_run(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        transport = self.failing({"host/fp8"})
        runner = self.runner(transport, config=config)
        run, left = runner.tag("one")
        self.assertEqual((run, left), ("r2", []))
        orders = [post["provider"]["order"] for post in transport.posts]
        self.assertEqual(orders[:4], [["host/fp8"]] * 4, "four asks at the pinned endpoint first")
        self.assertTrue(all(order == ["alt/fp8"] for order in orders[4:]), "then one run, one provider")
        first, second = (json.loads(label.read(self.run_json("one", r))) for r in ("r1", "r2"))
        self.assertTrue(first["abandoned"])
        self.assertIn("host/fp8 kept failing: HTTP 429", first["abandoned_because"])
        self.assertNotIn("abandoned", second)
        self.assertEqual((first["endpoint"], second["endpoint"], second["complete"]), ("host/fp8", "alt/fp8", True))
        said = [line for line in self.warned if "abandoned" in line]
        self.assertEqual(len(said), 1, "one line says it")
        self.assertIn("one r1: host/fp8 kept failing (HTTP 429); the run is abandoned and a new run starts at alt/fp8", said[0])
        reserved = [row for row in self.ledger().booked().values() if row["state"] == "reserved"]
        self.assertEqual(len(reserved), 4, "the failed attempts stay booked")
        # Nothing continues the abandoned run, and a merge would not take tags from it.
        self.assertIsNone(self.runner(None, config=config).incomplete_run("one"))
        with self.assertRaisesRegex(openrouter.ApiError, "r1 was abandoned"):
            self.runner(FakeTransport(answer_all, WIDE_LISTING), config=config).tag("one", resume="r1")
        self.assertIn("Runs=r2", label.read(os.path.join(self.dir, "tags", "one.conllu")).replace(" = ", "="))

    def test_four_rate_limits_at_the_pin_abandon_its_run_and_name_the_limit_source(self):
        config = with_fallbacks(one=["alt/fp8"])
        transport = self.failing({"host/fp8"}, "HTTP 429 (upstream_provider_shared_pool)")
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r2", []))
        orders = [post["provider"]["order"] for post in transport.posts]
        self.assertEqual(orders.count(["host/fp8"]), 4, "four POSTs at the pin")
        first, second = (json.loads(label.read(self.run_json("one", r))) for r in ("r1", "r2"))
        self.assertTrue(first["abandoned"])
        self.assertIn("host/fp8 kept failing: HTTP 429 (upstream_provider_shared_pool)", first["abandoned_because"])
        self.assertTrue(second["complete"])
        self.assertEqual([row["status"] for row in self.runs_rows()], ["abandoned", "complete"])

    def test_a_server_error_still_gets_eight_asks_at_an_endpoint_before_the_next(self):
        config = with_fallbacks(one=["alt/fp8"])
        transport = self.failing({"host/fp8"}, "HTTP 503")
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r2")
        orders = [post["provider"]["order"] for post in transport.posts]
        self.assertEqual(orders.count(["host/fp8"]), 8)

    def test_a_rate_limit_that_asks_for_a_long_wait_moves_on_without_waiting(self):
        config = with_fallbacks(one=["alt/fp8"])

        def respond(body, count):
            if body["provider"]["order"][0] == "host/fp8":
                raise openrouter.Retryable("HTTP 429", after=300.0)
            return answer_all(body)

        transport = FakeTransport(respond, WIDE_LISTING)
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r2")
        self.assertEqual(len([p for p in transport.posts if p["provider"]["order"] == ["host/fp8"]]), 1)
        self.assertEqual([seconds for seconds in self.slept if seconds != 1.0], [])

    def test_an_alternative_more_precise_than_the_pin_but_outside_quantizations_is_skipped(self):
        config = with_fallbacks(one=["alt2/bf16", "alt/fp8"])
        config["models"]["one"]["quantizations"] = ["fp8"]
        transport = self.failing({"host/fp8"})
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r2")
        orders = [post["provider"]["order"] for post in transport.posts]
        self.assertNotIn(["alt2/bf16"], orders)
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt/fp8"])

    def test_an_alternative_less_precise_than_the_pin_is_allowed_when_quantizations_lists_it(self):
        config = with_fallbacks(one=["alt/fp8"])
        config["models"]["one"].update(provider="alt2/bf16", quantizations=["fp8", "bf16"])
        transport = self.failing({"alt2/bf16"})
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r2")
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt/fp8"])
        self.assertEqual(transport.posts[-1]["provider"]["quantizations"], ["fp8"])

    def test_a_model_without_quantizations_keeps_the_floor_of_its_primary(self):
        config = with_fallbacks(two=["low/int4", "alt2/bf16"])
        config["models"]["two"]["provider"] = "alt/fp8"
        transport = self.failing({"alt/fp8"})
        run, _ = self.runner(transport, config=config).tag("two")
        self.assertEqual(run, "r2")
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt2/bf16"])
        self.assertFalse([post for post in transport.posts if post["provider"]["order"] == ["low/int4"]])

    def test_a_server_error_falls_back_too_and_the_next_that_fails_is_abandoned_in_turn(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        transport = self.failing({"host/fp8", "alt/fp8"}, "HTTP 503")
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r3")
        flags = [json.loads(label.read(self.run_json("one", r))).get("abandoned") for r in ("r1", "r2", "r3")]
        self.assertEqual(flags, [True, True, None])
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt2/bf16"])

    def test_an_alternative_less_precise_than_the_pin_is_skipped(self):
        config = with_fallbacks(one=["low/int4", "alt2/bf16"])
        transport = self.failing({"host/fp8"})
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(run, "r2")
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt2/bf16"])
        self.assertFalse([post for post in transport.posts if post["provider"]["order"] == ["low/int4"]])

    def test_the_fallback_starts_after_the_endpoint_that_failed_not_before_it(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        transport = self.failing({"alt/fp8"})
        run, _ = self.runner(transport, config=config).tag("one", endpoint="alt/fp8")
        self.assertEqual(transport.posts[-1]["provider"]["order"], ["alt2/bf16"])
        self.assertEqual(run, "r2")

    def test_when_every_endpoint_fails_it_stops_with_exit_2_and_a_rerun_starts_at_the_first_endpoint(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        transport = self.failing({"host/fp8", "alt/fp8", "alt2/bf16"})
        code, out, err = self.command(transport, "--voter", "one", config=config)
        self.assertEqual(code, 2)
        self.assertEqual(len(transport.posts), 12, "four asks at each of three endpoints")
        self.assertIn("every endpoint of one failed (host/fp8: HTTP 429; alt/fp8: HTTP 429; alt2/bf16: HTTP 429)", err)
        self.assertIn("starts a new run at the first endpoint", err)
        flags = [json.loads(label.read(self.run_json("one", r))).get("abandoned") for r in ("r1", "r2", "r3")]
        self.assertEqual(flags, [True, True, True], "the last run is given up too, and nothing replays it")
        last = json.loads(label.read(self.run_json("one", "r3")))["abandoned_because"]
        self.assertEqual(last, "every endpoint failed: host/fp8: HTTP 429; alt/fp8: HTTP 429; alt2/bf16: HTTP 429")
        self.assertNotIn(self.KEY, out + err)
        self.assertIsNone(self.runner(None, config=config).incomplete_run("one"))
        # The same command, with no flag, starts again at the first endpoint.
        later = self.failing(set())
        code, _, _ = self.command(later, "--voter", "one", config=config)
        self.assertEqual(code, 0)
        self.assertTrue(all(post["provider"]["order"] == ["host/fp8"] for post in later.posts))
        self.assertEqual(self.runs_rows()[-1]["run"], "r4")

    def test_a_model_with_no_alternative_stops_at_once(self):
        code, _, err = self.command(self.failing({"bare"}), "--voter", "two")
        self.assertEqual(code, 2)
        self.assertIn("every endpoint of two failed (bare: HTTP 429)", err)
        self.assertEqual(self.runs_rows()[0]["run"], "r1")
        first = json.loads(label.read(self.run_json("two", "r1")))
        self.assertEqual((first["abandoned"], first["abandoned_because"]), (True, "every endpoint failed: bare: HTTP 429"))

    def test_the_adjudicator_falls_back_too(self):
        config = with_fallbacks(judge=["alt/fp8"])
        gold = FakeGold()
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all, WIDE_LISTING), gold=gold, config=config).tag(name)

        def respond(body, count):
            if body["provider"]["order"] == ["bare"]:
                raise openrouter.Retryable("HTTP 503")
            return chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Alt")

        transport = FakeTransport(respond, WIDE_LISTING)
        left = self.runner(transport, gold=gold, config=config).judge("merge", [("one", False), ("two", False)])
        self.assertEqual(left, {})
        rows = [row for row in self.runs_rows() if row["role"] == "adjudicator"]
        self.assertEqual([row["endpoint"] for row in rows], ["bare", "alt/fp8"])
        self.assertTrue(json.loads(label.read(self.run_json("judge", rows[0]["run"])))["abandoned"])
        self.assertIn(("finish", "merge"), gold.calls)

    # -- a failure tied to one endpoint moves the voter on, in the same run

    def faulty(self, tags, fault):
        """A transport at which the endpoints in `tags` fail by `fault(body)`, which returns a reply or
        raises, and the others answer rightly."""

        def respond(body, count):
            if body["provider"]["order"][0] in tags:
                return fault(body)
            return answer_all(body)

        return FakeTransport(respond, WIDE_LISTING)

    def moved_on(self, transport, config, because):
        """The run that completed at the second endpoint, after one at the first that was given up
        with the category `because`; returns their records."""
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r2", []))
        first, second = (json.loads(label.read(self.run_json("one", r))) for r in ("r1", "r2"))
        self.assertTrue(first["abandoned"])
        self.assertIn(f"host/fp8 kept failing: {because}", first["abandoned_because"])
        self.assertEqual((second["endpoint"], second["quantization"], second["complete"]), ("alt/fp8", "fp8", True))
        self.assertEqual([row["status"] for row in self.runs_rows()], ["abandoned", "complete"])
        self.assertEqual([row["endpoint"] for row in self.runs_rows()], ["host/fp8", "alt/fp8"])
        return first, second

    def test_a_4xx_that_is_not_about_the_key_moves_to_the_next_endpoint(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        for status in (400, 403, 404, 422):
            with self.subTest(status):
                self.setUp()
                body = "No endpoints found matching your data policy. Run it now."

                def fault(sent):
                    raise openrouter.HttpError(status, body)

                transport = self.faulty({"host/fp8"}, fault)
                self.moved_on(transport, config, f"HTTP {status}")
                self.assertEqual(len([p for p in transport.posts if p["provider"]["order"] == ["host/fp8"]]), 1,
                                 "a 4xx is not asked again")
                saved = json.loads(label.read(os.path.join(self.dir, "raw", "one", "r1", "batch-01.http-error.json")))
                self.assertEqual((saved["status"], saved["body"]), (status, body))
                self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "one", "r2", "batch-01.http-error.json")))
                said = [line for line in self.warned if "abandoned" in line]
                self.assertEqual(len(said), 1)
                self.assertIn(f"host/fp8 kept failing (HTTP {status}); the run is abandoned and a new run starts at alt/fp8", said[0])
                self.assertNotIn("Run it now", "\n".join(self.warned + self.said))

    def test_a_4xx_about_the_key_the_credit_or_the_size_of_the_request_stops_the_run(self):
        config = with_fallbacks(one=["alt/fp8"])
        for status in (401, 402, 413):
            with self.subTest(status):
                self.setUp()

                def fault(sent):
                    raise openrouter.HttpError(status, "no")

                transport = self.faulty({"host/fp8"}, fault)
                with self.assertRaises(openrouter.HttpError):
                    self.runner(transport, config=config).tag("one")
                self.assertEqual([p["provider"]["order"] for p in transport.posts], [["host/fp8"]], "no other endpoint")
                self.assertEqual([row["status"] for row in self.runs_rows()], ["stopped"])

    def test_the_saved_body_of_an_http_error_does_not_hold_the_key(self):
        def fault(sent):
            raise openrouter.HttpError(401, f"Invalid key {self.KEY} for this request")

        transport = self.faulty({"host/fp8"}, fault)
        with self.assertRaises(openrouter.HttpError):
            self.runner(transport, config=with_fallbacks(one=["alt/fp8"])).tag("one")
        text = label.read(os.path.join(self.dir, "raw", "one", "r1", "batch-01.http-error.json"))
        self.assertNotIn(self.KEY, text)
        self.assertIn("<key>", text)

    def test_a_reply_from_another_provider_moves_to_the_next_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])
        transport = self.faulty({"host/fp8"}, lambda body: chat("d1: N.s", provider="Elsewhere"))
        self.moved_on(transport, config, "reply from another provider")

    def test_reasoning_tokens_with_reasoning_off_move_to_the_next_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])

        def fault(body):
            response = answer_all(body)
            response["usage"]["completion_tokens_details"]["reasoning_tokens"] = 40
            return response

        self.moved_on(self.faulty({"host/fp8"}, fault), config, "reasoning used with reasoning off")

    def test_the_replies_that_moved_the_voter_on_are_booked_and_kept_beside_the_run(self):
        config = with_fallbacks(one=["alt/fp8"])
        transport = self.faulty({"host/fp8"}, lambda body: chat("d1: N.s", provider="Elsewhere", cost=0.25))
        self.runner(transport, config=config).tag("one")
        self.assertGreaterEqual(self.ledger().total(), 0.25, "the call was billed, and is booked")
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "raw", "one", "r1", "batch-01.rejected.json")))

    def test_a_timeout_through_every_wait_is_the_endpoints_and_the_voter_moves_on(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])

        def fault(body):
            raise openrouter.Retryable(openrouter.TIMEOUT)

        transport = self.faulty({"host/fp8"}, fault)
        self.moved_on(transport, config, "timeout")
        self.assertEqual(len([p for p in transport.posts if p["provider"]["order"] == ["host/fp8"]]), 8,
                         "http_attempts, as for any retryable failure")

    def test_a_timeout_with_the_listing_unreachable_is_our_network_and_stops_the_run_in_place(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])

        class Blackhole(FakeTransport):
            def get(self, url, timeout):
                if self.posts:
                    self.gets.append(url)
                    raise openrouter.Retryable(openrouter.TIMEOUT)
                return super().get(url, timeout)

        def respond(body, count):
            if count == 1:
                return answer_all(body)
            raise openrouter.Retryable(openrouter.TIMEOUT)

        transport = Blackhole(respond, WIDE_LISTING)
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(transport, config=config).tag("one")
        self.assertTrue(caught.exception.local)
        self.assertEqual({p["provider"]["order"][0] for p in transport.posts}, {"host/fp8"}, "no walk")
        self.assertEqual(len(transport.posts), 1 + 8, "one batch answered, then http_attempts timeouts")
        self.assertEqual(len(transport.gets), 2, "the listing once for the pin, once after the timeouts")
        meta = json.loads(label.read(self.run_json("one", "r1")))
        self.assertFalse(meta.get("abandoned"), "the run is kept for a rerun to continue")
        self.assertFalse(os.path.exists(self.run_json("one", "r2")))

    def test_a_timeout_with_the_listing_answering_is_the_endpoints_even_when_the_listing_is_an_error(self):
        config = with_fallbacks(one=["alt/fp8"])

        class Answering(FakeTransport):
            def get(self, url, timeout):
                super().get(url, timeout)
                if self.posts:
                    raise openrouter.Retryable("HTTP 503")
                return copy.deepcopy(self.listing)

        transport = Answering(
            lambda body, count: (_ for _ in ()).throw(openrouter.Retryable(openrouter.TIMEOUT))
            if body["provider"]["order"][0] == "host/fp8" else answer_all(body), WIDE_LISTING)
        self.moved_on(transport, config, "timeout")
        self.assertEqual(len(transport.gets), 2, "asked once after the timeouts, not again at the next endpoint")

    def test_a_timeout_everywhere_stops_the_voter_after_the_last_endpoint_and_says_it_may_be_the_network(self):
        config = with_fallbacks(one=["alt/fp8"])
        down = FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.Retryable(openrouter.TIMEOUT)), WIDE_LISTING)
        code, _, err = self.command(down, "--voter", "one", config=config)
        self.assertEqual(code, 2)
        self.assertEqual([p["provider"]["order"][0] for p in down.posts], ["host/fp8"] * 8 + ["alt/fp8"] * 8)
        self.assertIn("every endpoint of one failed (host/fp8: timeout; alt/fp8: timeout)", err)
        self.assertIn("the network here", err)

    def test_other_network_errors_still_stop_the_voter_at_the_endpoint_they_met(self):
        config = with_fallbacks(one=["alt/fp8"])
        down = self.faulty({"host/fp8"}, lambda body: (_ for _ in ()).throw(openrouter.Retryable("ConnectionResetError")))
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(down, config=config).tag("one")
        self.assertTrue(caught.exception.local)
        self.assertEqual({p["provider"]["order"][0] for p in down.posts}, {"host/fp8"})

    def test_a_pin_the_listing_lacks_starts_the_voter_at_the_next_endpoint(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        config["models"]["one"]["provider"] = "gone/fp8"
        transport = FakeTransport(answer_all, WIDE_LISTING)
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r1", []), "no run was made for the endpoint that cannot be asked")
        self.assertEqual({p["provider"]["order"][0] for p in transport.posts}, {"alt/fp8"})
        self.assertEqual([row["endpoint"] for row in self.runs_rows()], ["alt/fp8"])
        self.assertTrue(any("gone/fp8 cannot be asked (missing from the listing); a run starts at alt/fp8" in w for w in self.warned))

    def test_a_fallback_the_listing_lacks_or_has_changed_is_skipped_and_the_next_asked(self):
        config = with_fallbacks(one=["gone/fp8", "alt/fp16", "low/int4", "alt2/bf16"])
        config["models"]["one"]["quantizations"] = ["fp8", "bf16"]
        listing = copy.deepcopy(WIDE_LISTING)
        listing["data"]["endpoints"].append({
            "tag": "alt/fp16", "provider_name": "Alt16", "quantization": "fp16", "pricing": {"prompt": "1", "completion": "2"},
            "supported_parameters": ["max_tokens", "temperature", "reasoning"],
        })
        listing["data"]["endpoints"][-1]["quantization"] = "fp4"  # the tag still says fp16; the listing changed
        transport = FakeTransport(
            lambda body, count: answer_all(body) if body["provider"]["order"][0] == "alt2/bf16" else (_ for _ in ()).throw(openrouter.Retryable("HTTP 503")),
            listing,
        )
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r2", []))
        orders = [p["provider"]["order"][0] for p in transport.posts]
        self.assertEqual(sorted(set(orders)), ["alt2/bf16", "host/fp8"], "the skipped endpoints are never asked")
        first = json.loads(label.read(self.run_json("one", "r1")))
        for skipped in ("gone/fp8 was not tried, missing from the listing", "alt/fp16 was not tried, quantization changed",
                        "low/int4 was not tried, quantization changed"):
            self.assertIn(skipped, first["abandoned_because"])
        self.assertEqual(json.loads(label.read(self.run_json("one", "r2")))["quantization"], "bf16")

    def test_an_endpoint_that_lost_a_parameter_is_skipped(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        listing = copy.deepcopy(WIDE_LISTING)
        for endpoint in listing["data"]["endpoints"]:
            if endpoint["tag"] == "alt/fp8":
                endpoint["supported_parameters"] = ["max_tokens", "temperature"]
        transport = FakeTransport(
            lambda body, count: answer_all(body) if body["provider"]["order"][0] != "host/fp8" else (_ for _ in ()).throw(openrouter.Retryable("HTTP 503")),
            listing,
        )
        run, _ = self.runner(transport, config=config).tag("one")
        self.assertEqual(self.runs_rows()[-1]["endpoint"], "alt2/bf16")
        self.assertIn("alt/fp8 was not tried, parameter not supported", json.loads(label.read(self.run_json("one", "r1")))["abandoned_because"])

    def test_when_the_listing_has_none_of_the_endpoints_the_voter_stops_naming_why(self):
        config = with_fallbacks(one=["alt/fp8"])
        config["models"]["one"]["provider"] = "gone/fp8"
        config["models"]["one"]["provider_fallback"] = ["gone2/fp8"]
        code, _, err = self.command(FakeTransport(answer_all, WIDE_LISTING), "--voter", "one", config=config)
        self.assertEqual(code, 2)
        self.assertIn("every endpoint of one failed (gone/fp8: missing from the listing; gone2/fp8: not tried, missing from the listing)", err)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "one")), "no run was made, so none was booked")
        self.assertEqual(self.ledger().total(), 0)

    def test_a_stopped_run_whose_endpoint_the_listing_no_longer_has_is_given_up_and_the_voter_moves_on(self):
        config = with_fallbacks(one=["alt/fp8"])
        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.HttpError(401, "x"))
                                      if count > 1 else answer_all(body), WIDE_LISTING), config=config).tag("one")
        listing = copy.deepcopy(WIDE_LISTING)
        listing["data"]["endpoints"] = [e for e in listing["data"]["endpoints"] if e["tag"] != "host/fp8"]
        later = FakeTransport(answer_all, listing)
        run, _ = self.runner(later, config=config).tag("one")
        self.assertEqual(run, "r2")
        first = json.loads(label.read(self.run_json("one", "r1")))
        self.assertIn("host/fp8 kept failing: missing from the listing", first["abandoned_because"])

    def test_the_adjudicator_moves_on_from_a_4xx_too(self):
        config = with_fallbacks(judge=["alt/fp8"])
        gold = FakeGold()
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all, WIDE_LISTING), gold=gold, config=config).tag(name)

        def respond(body, count):
            if body["provider"]["order"] == ["bare"]:
                raise openrouter.HttpError(404, "No endpoints found matching your data policy")
            return chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Alt")

        left = self.runner(FakeTransport(respond, WIDE_LISTING), gold=gold, config=config).judge(
            "merge", [("one", False), ("two", False)])
        self.assertEqual(left, {})
        rows = [row for row in self.runs_rows() if row["role"] == "adjudicator"]
        self.assertEqual([(row["endpoint"], row["status"]) for row in rows], [("bare", "abandoned"), ("alt/fp8", "complete")])

    def test_a_walk_that_began_after_the_first_endpoint_says_from_where(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        transport = self.failing({"alt/fp8", "alt2/bf16"})
        code, _, err = self.command(transport, "--voter", "one", "--endpoint", "alt/fp8", config=config)
        self.assertEqual(code, 2)
        last = [json.loads(label.read(self.run_json("one", r)))["abandoned_because"] for r in ("r1", "r2")][-1]
        self.assertEqual(last, "every endpoint from alt/fp8 on failed: alt/fp8: HTTP 429; alt2/bf16: HTTP 429")

    def test_the_quantization_floor_holds_whichever_endpoint_failed_first(self):
        config = with_fallbacks(one=["low/int4", "alt2/bf16"])
        config["models"]["one"]["quantizations"] = ["fp8"]
        down = self.faulty({"host/fp8"}, lambda body: (_ for _ in ()).throw(openrouter.HttpError(404, "x")))
        with self.assertRaises(label.EndpointExhausted):
            self.runner(down, config=config).tag("one")
        self.assertEqual({p["provider"]["order"][0] for p in down.posts}, {"host/fp8"}, "int4 is below, bf16 outside")

    # -- an item the adjudicator never settled

    def partial_judge(self, *more, config=None):
        gold = FakeGold()
        self.tagged(gold)
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x", provider="Bare"))
        args = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", *more])
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.command_judge(args, self.fast(config or CONFIG), transport, gold)
        return code, out.getvalue(), err.getvalue(), gold

    def test_an_item_left_open_does_not_stop_the_judge_and_its_sentence_is_left_out(self):
        code, out, err, gold = self.partial_judge()
        self.assertEqual(code, 0)
        self.assertIn(("finish", "merge"), gold.calls)
        self.assertTrue(gold.left_open, "finish is told to leave the open words out")
        self.assertIn("1 items were never settled by the adjudicator", out)
        self.assertIn("merge/unsettled.tsv lists the words", out)
        self.assertIn("grades them as wrong", out)
        self.assertEqual(err, "")

    def test_strict_exits_3_and_finishes_nothing(self):
        code, out, err, gold = self.partial_judge("--strict")
        self.assertEqual(code, 3)
        self.assertNotIn(("finish", "merge"), gold.calls)
        self.assertIn("1 items are still open: d2.3", err)

    def test_judge_returns_the_open_items_and_finishes_unless_strict(self):
        gold = FakeGold()
        self.tagged(gold)
        voters = [("one", False), ("two", False)]
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x", provider="Bare"))
        left = self.runner(transport, gold=gold).judge("merge", voters, strict=True)
        self.assertEqual(sorted(left), ["d2.3"])
        self.assertNotIn(("finish", "merge"), gold.calls)
        left = self.runner(transport, gold=gold).judge("merge", voters)
        self.assertEqual(sorted(left), ["d2.3"])
        self.assertIn(("finish", "merge"), gold.calls)

    def test_the_key_is_not_in_what_the_stop_prints(self):
        config = with_fallbacks(one=["alt/fp8"])
        _, out, err = self.command(self.busy(), "--voter", "one", config=config)
        self.assertNotIn(self.KEY, out + err)


class SwappedVoterTests(Base):
    """A voter swapped out: its stray runs are never taken up, and a merge of other voters is its own."""

    def test_a_model_that_is_no_longer_a_voter_has_no_run_to_continue(self):
        config = copy.deepcopy(CONFIG)
        config["voters"] = ["one"]
        stopped = FakeTransport(lambda body, count: answer_all(body) if count < 2 else (_ for _ in ()).throw(
            openrouter.ApiError("HTTP 400: stop here")))
        with self.assertRaises(openrouter.ApiError):
            self.runner(stopped).tag("two")
        runner = self.runner(None, config=config)
        self.assertIsNone(runner.incomplete_run("two"), "two is not a voter of this config")
        again = FakeTransport(answer_all)
        run, _ = self.runner(again, config=config).tag("two")
        self.assertEqual(run, "r2", "a new run, not the stray one")
        # By name it can still be continued.
        second = FakeTransport(answer_all)
        run, _ = self.runner(second, config=config).tag("two", resume="r1")
        self.assertEqual(run, "r1")

    def test_a_merge_refuses_the_tags_of_a_run_that_did_not_finish(self):
        gold = FakeGold()
        self.runner(FakeTransport(answer_all), gold=gold).tag("one")
        def respond(body, count):
            if count > 2:
                raise openrouter.ApiError("HTTP 400: stop here")
            response = answer_all(body)
            # d2 comes back with the wrong number of codes, so the run goes on to ask again, and stops there.
            response["choices"][0]["message"]["content"] = response["choices"][0]["message"]["content"].replace(
                "d2: N.s N.s N.s _", "d2: N.s")
            return response

        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(respond), gold=gold).tag("two")
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "tags", "two.conllu")))
        with self.assertRaisesRegex(label.GoldError, "tags/two.conllu was made by r2, which did not finish"):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False), ("two", False)])
        self.assertFalse([call for call in gold.calls if call[0] == "merge"], "nothing was merged")
        # A smoke run writes the tags file too, and is refused the same way.
        self.runner(FakeTransport(answer_all), gold=gold).tag("one", limit=1)
        with self.assertRaisesRegex(label.GoldError, "tags/one.conllu was made by r3"):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False)])
        # Once the voter has a finished run, its tags are fine.
        self.runner(FakeTransport(answer_all), gold=gold).tag("one", again=True)
        gold.dispute = []
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False)])

    def judged_args(self, *more):
        return label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", "--into", "merge-two", *more])

    def test_a_merge_of_other_voters_settles_only_what_was_shown_the_same(self):
        gold = FakeGold()
        gold.dispute = []
        with contextlib.redirect_stdout(io.StringIO()):
            self.runner(FakeTransport(answer_all), gold=gold).tag("one")
            self.runner(FakeTransport(answer_all), gold=gold).tag("two")
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False)])
            label.command_judge(self.judged_args("--settle-from", "merge"), CONFIG, FakeTransport(answer_all), gold)
        self.assertEqual((gold.settled_path, gold.same_votes),
                         (os.path.join(self.dir, "merge", "adjudicated.tsv"), True))
        with contextlib.redirect_stdout(io.StringIO()):
            label.command_judge(self.judged_args("--spacy"), CONFIG, FakeTransport(answer_all), gold)
        self.assertEqual(gold.same_votes, False, "spaCy as a voter more settles by item alone")
        with contextlib.redirect_stdout(io.StringIO()):
            label.command_judge(self.judged_args(), CONFIG, FakeTransport(answer_all), gold)
        self.assertIsNone(gold.settled_path)
        self.assertEqual(gold.same_votes, False)

    def test_the_spacy_variant_of_a_gemma_merge_settles_by_item_from_that_merge(self):
        gold = FakeGold()
        gold.dispute = []
        self.runner(FakeTransport(answer_all), gold=gold).tag("one")
        self.runner(FakeTransport(answer_all), gold=gold).tag("two")
        with contextlib.redirect_stdout(io.StringIO()):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge-gemma", [("one", False), ("two", False)])
            args = label.parser().parse_args([
                "judge", "--dir", self.dir, "--max-usd", "10", "--into", "merge-gemma-spacy",
                "--spacy", "--settle-from", "merge-gemma"])
            self.assertEqual(label.command_judge(args, CONFIG, FakeTransport(answer_all), gold), 0)
        self.assertEqual(gold.settled_path, os.path.join(self.dir, "merge-gemma", "adjudicated.tsv"))
        self.assertFalse(gold.same_votes)
        merged = [call for call in gold.calls if call[0] == "merge"][-1]
        self.assertEqual((merged[1], merged[2]), ("merge-gemma-spacy", [("one", False), ("two", False), ("spacy", True)]))

    def test_the_merge_of_other_voters_writes_to_its_own_directory_and_leaves_the_first_alone(self):
        gold = FakeGold()
        gold.dispute = []
        self.runner(FakeTransport(answer_all), gold=gold).tag("one")
        runner = self.runner(FakeTransport(answer_all), gold=gold)
        runner.judge("merge", [("one", False)])
        before = label.read(os.path.join(self.dir, "merge", "labelled.conllu"))
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge-other", [("one", False)])
        self.assertEqual(label.read(os.path.join(self.dir, "merge", "labelled.conllu")), before)
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "merge-other", "labelled.conllu")))


class ProvenanceTests(Base):
    def test_a_run_records_the_reply_model_the_listing_version_the_commit_and_the_settings(self):
        self.runner(FakeTransport(lambda body, count: chat("d1: N.s", provider="Host")))  # no call
        def respond(body, count):
            response = answer_all(body)
            response["model"] = "x/one-20261001"
            response["provider"] = "Host"
            return response

        self.runner(FakeTransport(respond)).tag("one", limit=1)
        row = self.runs_rows()[0]
        self.assertEqual(row["reply_model"], "x/one-20261001")
        self.assertEqual(row["model_version"], "2026-09-30")
        self.assertRegex(row["deslag_commit"], r"^([0-9a-f]{40}(-dirty)?|unknown)$")
        settings = json.loads(row["settings"])
        self.assertEqual(settings["temperature"], 0)
        self.assertEqual(settings["reasoning"], {"enabled": False})
        self.assertEqual(settings["max_tokens"], 1000)

    def test_the_adjudicator_s_settings_include_its_thinking_and_the_temperature_note(self):
        config = copy.deepcopy(CONFIG)
        config["models"]["judge"].update(
            reasoning={"max_tokens": 200}, max_tokens=800, temperature_note="the API's default of 1")
        listing = copy.deepcopy(LISTING)
        listing["data"]["endpoints"][1]["supported_parameters"] = ["max_tokens", "reasoning"]
        gold = FakeGold()
        runner = self.runner(FakeTransport(answer_all, listing), gold=gold, config=config)
        runner.tag("one")
        runner.tag("two")
        transport = FakeTransport(lambda body, count: chat("d1.2: N.p | x\nd2.3: N.s | y", provider="Bare"), listing)
        self.runner(transport, gold=gold, config=config).judge("merge", [("one", False), ("two", False)])
        body = transport.posts[0]
        self.assertEqual(body["reasoning"], {"max_tokens": 200})
        self.assertNotIn("temperature", body)
        row = [row for row in self.runs_rows() if row["role"] == "adjudicator"][0]
        self.assertIn("the API's default of 1", row["settings"])

    def test_register_records_the_commit_too(self):
        source = os.path.join(self.dir, "spacy.conllu")
        label.write(source, "# sent_id = d1\n")
        label.register(self.runner(None), "spacy", source, "en-core-web-trf", "3.8.0", None)
        self.assertRegex(self.runs_rows()[0]["deslag_commit"], r"^([0-9a-f]{40}(-dirty)?|unknown)$")

    def test_register_refuses_a_file_outside_the_sample_directory(self):
        outside = os.path.join(self.root, "spacy.conllu")
        label.write(outside, "# sent_id = d1\n")
        with self.assertRaises(guard.Refused):
            label.register(self.runner(None), "spacy", outside, "en-core-web-trf", None, None)


class SettledTests(Base):
    """The paired comparison: the adjudicator answers each shared item once."""

    def judged(self):
        gold = FakeGold()
        transport = FakeTransport(lambda body, count: (
            chat("d1.2: N.p | plural\nd2.3: N.s | adjective", provider="Bare")
            if "Slots:" in body["messages"][1]["content"] and "d3.2" not in body["messages"][1]["content"]
            else chat("d3.2: N.s | only here", provider="Bare") if "Slots:" in body["messages"][1]["content"]
            else answer_all(body)))
        runner = self.runner(transport, gold=gold)
        runner.tag("one")
        runner.tag("two")
        runner.judge("merge", [("one", False), ("two", False)])
        return gold, transport, runner

    def test_the_spacy_merge_reuses_the_answers_and_asks_only_for_what_is_new(self):
        gold, transport, runner = self.judged()
        before = len(transport.posts)
        gold.dispute = ["d1.2", "d2.3", "d3.2"]
        left = runner.judge("merge-spacy", [("one", False), ("two", False), ("spacy", True)],
                            settle_from="merge")
        self.assertEqual(left, {})
        self.assertEqual(gold.settled_path, os.path.join(self.dir, "merge", "adjudicated.tsv"))
        asked = transport.posts[before:]
        self.assertEqual(len(asked), 1, "one part, for the one item the plain merge never had")
        sent = asked[0]["messages"][1]["content"]
        self.assertIn("d3.2:", sent)
        self.assertNotIn("d1.2:", sent)
        self.assertNotIn("d2.3:", sent)

    def other_adjudicator(self):
        """CONFIG with a second adjudicator model, `other`, as the adjudicator."""
        config = copy.deepcopy(CONFIG)
        config["models"]["other"] = {**config["models"]["judge"], "model": "x/other"}
        config["adjudicator"] = "other"
        return config

    def test_the_merge_records_its_adjudicator_and_a_settle_from_another_one_is_refused(self):
        gold, transport, runner = self.judged()
        record = json.loads(label.read(os.path.join(self.dir, "merge", "adjudicator.json")))
        self.assertEqual(record, {"name": "judge", "model": "x/judge"})
        calls, posts = len(gold.calls), len(transport.posts)
        other = self.runner(FakeTransport(answer_all), gold=gold, config=self.other_adjudicator())
        for settle_same in (False, True):
            spacy = [("one", False), ("two", False)] + ([] if settle_same else [("spacy", True)])
            with self.assertRaisesRegex(
                label.GoldError, r"answers were given by the adjudicator judge \(x/judge\), and this merge's "
                                 r"adjudicator is other \(x/other\)"):
                other.judge("merge-b", spacy, settle_from="merge")
        self.assertEqual(len(gold.calls), calls, "refused before anything was merged")
        self.assertEqual(len(transport.posts), posts)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "merge-b")))
        # The same adjudicator is let through, and records itself for the merge after.
        gold.dispute = ["d1.2", "d2.3", "d3.2"]
        runner.judge("merge-b", [("one", False), ("two", False), ("spacy", True)], settle_from="merge")
        self.assertEqual(json.loads(label.read(os.path.join(self.dir, "merge-b", "adjudicator.json")))["name"], "judge")

    def test_a_merge_with_no_record_is_read_by_the_runs_of_its_answers(self):
        gold, transport, runner = self.judged()
        os.remove(os.path.join(self.dir, "merge", "adjudicator.json"))
        self.assertEqual(runner.judge("merge-b", [("one", False), ("two", False), ("spacy", True)],
                                      settle_from="merge"), {})
        other = self.runner(FakeTransport(answer_all), gold=gold, config=self.other_adjudicator())
        with self.assertRaisesRegex(label.GoldError, "answers were given by the adjudicator judge"):
            other.judge("merge-c", [("one", False), ("two", False), ("spacy", True)], settle_from="merge")
        # A log that does not name a run says nothing about who answered, and is not settled from.
        label.write(os.path.join(self.dir, "merge", "adjudicated.tsv"), "item\tanswer\nd1.2\tN.p\n")
        with self.assertRaisesRegex(label.GoldError, "none that it records"):
            runner.judge("merge-d", [("one", False), ("two", False), ("spacy", True)], settle_from="merge")

    def test_when_every_item_is_shared_the_adjudicator_is_not_called_at_all(self):
        gold, transport, runner = self.judged()
        before = len(transport.posts)
        self.assertEqual(runner.judge("merge-spacy", [("one", False), ("spacy", True)], settle_from="merge"), {})
        self.assertEqual(len(transport.posts), before)
        self.assertEqual(gold.calls[-2:], [("read_answers", "merge-spacy", None), ("finish", "merge-spacy")])
        self.assertEqual([row["role"] for row in self.runs_rows()].count("adjudicator"), 1)

    def test_the_spacy_flag_reuses_the_plain_merge_and_needs_it_to_exist(self):
        gold = FakeGold()
        transport = FakeTransport(answer_all)
        args = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", "--into", "merge-spacy", "--spacy"])
        with self.assertRaisesRegex(label.GoldError, "judge the plain merge first"):
            label.command_judge(args, CONFIG, transport, gold)
        self.assertEqual((transport.posts, gold.calls), ([], []))

    def test_trains_is_no_unless_asked_and_is_passed_to_finish(self):
        gold = FakeGold()
        gold.dispute = []
        runner = self.runner(FakeTransport(answer_all), gold=gold)
        runner.tag("one")
        runner.judge("merge", [("one", False)])
        self.assertEqual(gold.trains, "no")
        runner.judge("merge", [("one", False)], trains="yes")
        self.assertEqual(gold.trains, "yes")
        args = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "1"])
        self.assertEqual(args.trains, "no")


FAKE_GOLD_BIN = """#!/bin/sh
# Stands in for deslag-gold's preflight: records its arguments, then passes or refuses as told.
printf '%s\\n' "$@" > "$0.args"
pwd > "$0.cwd"
if [ -f "$0.refuse" ]; then
    echo "first problem" >&2
    echo "second problem" >&2
    exit 2
fi
exit 0
"""


class StatusTests(Base):
    """`status`: where one sample stands, in counts and run ids only."""

    def status(self, *more, config=CONFIG):
        said = []
        arguments = label.parser().parse_args(["status", "--dir", self.dir, *more])
        self.assertEqual(label.command_status(arguments, config, say=said.append), 0)
        return said

    def assert_no_word(self, said):
        """Nothing printed is a word of the sample, or a tag."""
        words = {form for _, forms in SENTENCES for form in forms if form.isalpha()}
        for line in said:
            self.assertFalse(words & set(re.findall(r"[A-Za-z]+", line)), line)
            self.assertNotIn("N.s", line)

    def test_a_sample_with_nothing_run_says_so(self):
        said = self.status()
        self.assertEqual(said[1:], [
            "voter one: no run",
            "voter two: no run",
            "spacy: not registered",
            "adjudicator judge (merge): no run",
            "ledger: $0.0000 booked",
            "preflight (merge): not run (no merge in merge yet)",
        ])
        self.assertEqual(said[0], f"sample: 3 sentences, {self.dir}")

    def test_each_voter_shows_its_latest_run_its_batches_its_abstaining_and_its_dollars(self):
        self.runner(FakeTransport(answer_all)).tag("one")

        def respond(body, count):
            if count >= 2:
                raise openrouter.HttpError(401, "Run it now. Files are ready")
            return answer_all(body)

        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(respond)).tag("two")
        source = os.path.join(self.dir, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word\n\n")
        label.register(self.runner(None), "spacy", source, "en-core-web-trf", "3.8.0", None)
        cost = self.ledger().run_cost("r2")
        total = self.ledger().total()
        said = self.status("--max-usd", "1")
        self.assertEqual(said[1:5], [
            "voter one: r1 complete, 2 of 2 batches, 0 abstaining, $0.0020",
            f"voter two: r2 stopped (HTTP 401), 1 of 2 batches, - abstaining, ${cost:.4f}",
            "spacy: r3 complete",
            "adjudicator judge (merge): no run",
        ])
        self.assertEqual(said[5], f"ledger: ${total:.4f} booked, ${1 - total:.4f} left under --max-usd 1")
        self.assert_no_word(said)
        # A later run of a voter is the one shown, whatever became of it.
        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(respond)).tag("one", again=True)
        self.assertEqual(
            self.status()[1],
            f"voter one: r4 stopped (HTTP 401), 1 of 2 batches, - abstaining, ${self.ledger().run_cost('r4'):.4f}",
        )

    def test_an_http_error_stops_a_run_with_its_status_alone_and_keeps_the_body_beside_the_run(self):
        body = "Run it now. Files are ready. Build first."

        def respond(body_sent, count):
            raise openrouter.HttpError(402, body)

        with self.assertRaises(openrouter.HttpError):
            self.runner(FakeTransport(respond)).tag("one")
        said = self.status()
        self.assertRegex(said[1], r"^voter one: r1 stopped \(HTTP 402\), 0 of 2 batches")
        self.assert_no_word(said)
        self.assert_no_word([label.read(os.path.join(self.dir, "runs.tsv"))])
        saved = json.loads(label.read(os.path.join(self.dir, "raw", "one", "r1", "batch-01.http-error.json")))
        self.assertEqual((saved["status"], saved["body"]), (402, body))

    def test_a_provider_refusal_stops_a_run_with_a_fixed_category_not_the_providers_message(self):
        refusal = FakeTransport(lambda body, count: {"error": {"message": "Run it now. Files are ready"}})
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(refusal).tag("one")
        self.assertNotIn("Files", str(caught.exception))
        said = self.status()
        self.assertRegex(said[1], r"^voter one: r1 abandoned \(every endpoint failed: host/fp8: provider refusal\)")
        self.assert_no_word(said)
        self.assert_no_word([label.read(os.path.join(self.dir, "runs.tsv"))])
        saved = json.loads(label.read(os.path.join(self.dir, "raw", "one", "r1", "batch-01.rejected.json")))
        self.assertIn("Files are ready", json.dumps(saved["response"]), "the reply itself is kept")

    def test_a_voter_with_no_endpoint_left_shows_why_and_how_many_of_its_runs_were_abandoned(self):
        config = copy.deepcopy(CONFIG)
        config["models"]["one"]["provider_fallback"] = ["alt/fp8"]
        config["models"]["one"]["quantizations"] = ["fp8", "bf16"]
        reason = "HTTP 429 (upstream_provider_shared_pool)"
        down = FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.Retryable(reason)), WIDE_LISTING)
        with self.assertRaises(label.EndpointExhausted):
            self.runner(down, config=config).tag("one")
        said = self.status(config=config)
        cost = self.ledger().run_cost("r2")
        self.assertRegex(
            said[1],
            rf"^voter one: r2 abandoned \(every endpoint failed: host/fp8: {re.escape(reason)}; alt/fp8: {re.escape(reason)}\), "
            rf"0 of 2 batches, - abstaining, \${cost:.4f}; 2 runs abandoned$",
        )
        self.assert_no_word(said)
        self.assertEqual(said[2], "voter two: no run")
        self.assertIn("every endpoint failed: host/fp8: " + reason, label.read(os.path.join(self.dir, "runs.tsv")))

    def test_a_voter_that_completed_after_abandoning_a_run_says_how_many(self):
        config = copy.deepcopy(CONFIG)
        config["models"]["one"]["provider_fallback"] = ["alt/fp8"]
        config["models"]["one"]["quantizations"] = ["fp8", "bf16"]

        def respond(body, count):
            if body["provider"]["order"] == ["host/fp8"]:
                raise openrouter.Retryable("HTTP 429")
            return answer_all(body)

        self.runner(FakeTransport(respond, WIDE_LISTING), config=config).tag("one")
        self.assertEqual(self.status(config=config)[1],
                         f"voter one: r2 complete, 2 of 2 batches, 0 abstaining, ${self.ledger().run_cost('r2'):.4f}; 1 run abandoned")

    def test_a_run_made_before_runs_recorded_their_batches_is_shown_against_the_batches_there(self):
        self.runner(FakeTransport(answer_all)).tag("one")
        path = os.path.join(self.dir, "raw", "one", "r1", "run.json")
        saved = json.loads(label.read(path))
        del saved["batches"], saved["abstaining"]
        label.write(path, json.dumps(saved))
        self.assertEqual(self.status()[1], "voter one: r1 complete, 2 of 2 batches, - abstaining, $0.0020")

    def test_a_batch_asked_again_in_halves_is_answered_only_once_both_halves_are(self):
        folder = os.path.join(self.dir, "raw", "one", "r1")
        os.makedirs(folder)
        saved = ["batch-01", "batch-02-a", "batch-03-a", "batch-03-b-a", "batch-04-a", "retry-1-01"]
        for kind in saved:
            label.write(os.path.join(folder, f"{kind}.lines.txt"), "d1: N.s\n")
        self.assertEqual(label.batches_done(self.dir, "one", "r1"), 1, "batch-01 only")
        for kind in ("batch-02-b", "batch-03-b-b", "batch-04-b-a"):
            label.write(os.path.join(folder, f"{kind}.lines.txt"), "d1: N.s\n")
        self.assertEqual(label.batches_done(self.dir, "one", "r1"), 3, "batch-04-b-b is still to ask")

    def test_the_adjudicator_shown_is_the_one_the_merge_records(self):
        label.write(os.path.join(self.dir, "other", label.ADJUDICATOR_RECORD), json.dumps({"name": "two", "model": "x/two"}))
        self.assertIn("adjudicator two (other): no run", self.status("--into", "other"))

    def fake_gold(self):
        binary = os.path.join(self.root, "fake-gold")
        label.write(binary, FAKE_GOLD_BIN)
        os.chmod(binary, 0o755)
        return binary

    def test_status_of_a_part_reads_merge_spacy_unless_told_otherwise(self):
        self.dir = make_part(self.label_root, 1, 10)
        binary = self.fake_gold()
        for merge in ("merge", "merge-spacy"):
            label.write(os.path.join(self.dir, merge, "voters.tsv"), "sent_id\n")
        said = self.status("--gold-bin", binary)
        self.assertEqual(said[-1], "preflight (merge-spacy): ok")
        self.assertIn("adjudicator judge (merge-spacy): no run", said)
        self.assertEqual(label.read(binary + ".args").splitlines(),
                         ["silver", "build", "--check-part", f"{self.dir}:merge-spacy"])
        said = self.status("--gold-bin", binary, "--into", "merge")
        self.assertEqual(said[-1], "preflight (merge): ok")
        self.assertEqual(label.read(binary + ".args").splitlines(),
                         ["silver", "build", "--check-part", f"{self.dir}:merge"])

    def test_status_of_a_sample_that_is_not_a_part_reads_merge(self):
        binary = self.fake_gold()
        label.write(os.path.join(self.dir, "merge", "voters.tsv"), "sent_id\n")
        self.assertEqual(self.status("--gold-bin", binary)[-1], "preflight (merge): ok")

    def test_the_preflight_is_run_on_the_part_and_prints_its_verdict_and_a_count(self):
        binary = os.path.join(self.root, "fake-gold")
        label.write(binary, FAKE_GOLD_BIN)
        os.chmod(binary, 0o755)
        label.write(os.path.join(self.dir, "merge", "voters.tsv"), "sent_id\n")
        said = self.status("--gold-bin", binary)
        self.assertEqual(said[-1], "preflight (merge): ok")
        self.assertEqual(label.read(binary + ".args").splitlines(),
                         ["silver", "build", "--check-part", f"{self.dir}:merge"])
        self.assertEqual(label.read(binary + ".cwd").strip(), os.path.realpath(label.REPO), "run from the checkout's root")
        label.write(binary + ".refuse", "")
        said = self.status("--gold-bin", binary)
        self.assertEqual(said[-1], (
            f"preflight (merge): refused, 2 lines on stderr (exit 2); `deslag-gold silver build --check-part "
            f"{self.dir}:merge` prints them"
        ))
        self.assertNotIn("problem", said[-1], "the problems themselves are not printed")
        # A relative --gold-bin names a file from where the caller is, though it runs from the checkout's root.
        os.remove(binary + ".refuse")
        here = os.getcwd()
        os.chdir(self.root)
        self.addCleanup(os.chdir, here)
        self.assertEqual(self.status("--gold-bin", os.path.join(".", "fake-gold"))[-1], "preflight (merge): ok")
        os.chdir(here)
        with unittest.mock.patch.object(label, "find_binary", return_value=None):
            self.assertIn("not run (deslag-gold is not built", self.status()[-1])
        missing = os.path.join(self.root, "no-such-gold")
        self.assertEqual(self.status("--gold-bin", missing)[-1],
                         f"preflight (merge): not run ({missing} could not be run: No such file or directory)")

    def test_status_writes_nothing_in_the_sample_directory(self):
        self.runner(FakeTransport(answer_all)).tag("one")
        before = {
            os.path.join(folder, name): os.stat(os.path.join(folder, name)).st_mtime_ns
            for folder, _, names in os.walk(self.dir) for name in names
        }
        self.status()
        after = {
            os.path.join(folder, name): os.stat(os.path.join(folder, name)).st_mtime_ns
            for folder, _, names in os.walk(self.dir) for name in names
        }
        self.assertEqual(after, before)


class OutsideTaggerTests(Base):
    def test_register_stamps_runs_onto_the_word_lines_and_describes_the_run(self):
        source = os.path.join(self.dir, "spacy.conllu")
        text = ("# sent_id = d1\n"
                "1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word|SpaceAfter=No|Conf=Likely\n"
                "2\t.\t_\tPUNCT\t_\t_\t_\t_\t_\tKind=Punctuation\n\n")
        label.write(source, text)
        runner = self.runner(None)
        run = label.register(runner, "spacy", source, "en-core-web-trf", "3.8.0", 12.5)
        self.assertEqual(run, "r1")
        written = label.read(os.path.join(self.dir, "tags", "spacy.conllu"))
        self.assertIn("Kind=Word|Runs=r1|SpaceAfter=No|Conf=Likely", written)
        self.assertIn("Kind=Punctuation\n", written, "a token that is not a word has no run")
        row = self.runs_rows()[0]
        self.assertEqual((row["role"], row["model"], row["provider"], row["cost_usd"]),
                         ("external", "en-core-web-trf", "local", "0.00000000"))
        self.assertEqual(row["seconds"], "12.5")

    def test_cost_is_dollars_and_minutes_per_thousand_sentences(self):
        transport = FakeTransport(priced(0.3))
        runner = self.runner(transport)
        runner.tag("two")
        table = label.cost_table(runner.write_runs(), 3)
        row = table.splitlines()[1].split("\t")
        # Two calls at $0.30 for three sentences: $0.60 per 3, so $200 per 1000.
        self.assertEqual(row[:4], ["r1", "voter", "two", "complete"])
        self.assertEqual(row[6], "200.0000")


class LicenceTests(Base):
    """Each run records the licence of what made it, the date that licence was read, and the sha256 of
    the voters.json it started with; no run starts for a model whose licence does not have a
    date."""

    def setUp(self):
        super().setUp()
        self.voters_file = os.path.join(self.root, "voters.json")
        label.write(self.voters_file, json.dumps(CONFIG))

    def runner(self, transport, config=None, **more):
        made = super().runner(transport, config=config, **more)
        made.config_path = self.voters_file
        return made

    def write_config(self, config):
        path = os.path.join(self.root, "check.json")
        label.write(path, json.dumps(config))
        return path

    def test_the_shipped_config_dates_the_licence_of_every_model_and_of_spacy(self):
        config = label.load_config()
        for name, model in config["models"].items():
            for key in label.LICENSE_KEYS:
                self.assertTrue(model.get(key), f"{name} has no {key}")
            self.assertTrue(model["license_url"].startswith("https://"))
        for name in config["voters"]:
            self.assertIn(config["models"][name]["license"], ("MIT", "Apache-2.0"), name)
        spacy = config["external"]["spacy"]
        self.assertEqual((spacy["model"], spacy["license"]), ("en-core-web-trf", "MIT"))
        self.assertRegex(spacy["license_checked"], r"^\d{4}-\d{2}-\d{2}$")
        self.assertIn("--model en-core-web-trf", label.read(os.path.join(label.HERE, "spacy.sh")),
                      "spacy.sh registers the model that `external` names")

    def test_load_config_refuses_a_licence_field_that_is_not_a_string_or_a_date(self):
        shipped = label.load_config()
        cases = [
            (("models", "qwen", "license_checked"), "2026-13-01", "must be a date"),
            (("models", "qwen", "license_checked"), "last week", "must be a date"),
            (("models", "qwen", "license"), 5, "must be a string"),
            (("models", "qwen", "license"), " ", "must be a string"),
            (("models", "qwen", "license_url"), "http://example.org", "must be an https URL"),
            (("external", "spacy", "license_checked"), "2026-10-7", "must be a date"),
            (("external", "spacy", "model"), "", "must be an object with a `model`"),
        ]
        for (top, name, key), value, message in cases:
            config = copy.deepcopy(shipped)
            config[top][name][key] = value
            with self.assertRaisesRegex(label.ConfigError, message):
                label.load_config(self.write_config(config))
        config = copy.deepcopy(shipped)
        config["external"] = ["spacy"]
        with self.assertRaisesRegex(label.ConfigError, "`external` must be an object"):
            label.load_config(self.write_config(config))
        # A model with no licence loads; a run of it is what is refused.
        config = copy.deepcopy(shipped)
        for key in label.LICENSE_KEYS:
            del config["models"]["mistral"][key]
        label.load_config(self.write_config(config))

    def test_a_run_records_the_licence_and_the_sha256_of_voters_json(self):
        self.runner(FakeTransport(answer_all)).tag("two")
        meta = json.loads(label.read(os.path.join(self.dir, "raw", "two", "r1", "run.json")))
        with open(self.voters_file, "rb") as handle:
            digest = hashlib.sha256(handle.read()).hexdigest()
        self.assertEqual((meta["license"], meta["license_checked"], meta["voters_sha256"]),
                         ("Apache-2.0", "2026-10-01", digest))
        columns = label.read(os.path.join(self.dir, "runs.tsv")).splitlines()[0].split("\t")
        at = columns.index("model_version")
        self.assertEqual(columns[at + 1 : at + 4], ["license", "license_checked", "voters_sha256"])
        row = self.runs_rows()[0]
        self.assertEqual((row["license"], row["license_checked"], row["voters_sha256"]), ("Apache-2.0", "2026-10-01", digest))

    def test_a_model_with_no_license_checked_starts_no_run(self):
        config = copy.deepcopy(CONFIG)
        del config["models"]["two"]["license_checked"]
        transport = FakeTransport(answer_all)
        with self.assertRaisesRegex(label.ConfigError, "two has no `license_checked` in models of .*voters.json"):
            self.runner(transport, config=config).tag("two")
        self.assertEqual((transport.gets, transport.posts), ([], []), "nothing is looked up or asked")
        self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "two")))
        self.assertEqual([row for row in self.ledger().rows() if row["state"] == "run" and row["run"] == "r1"], [],
                         "no run id is taken")
        out, err = io.StringIO(), io.StringIO()
        with unittest.mock.patch.object(label, "load_config", return_value=config), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.main(["tag", "--dir", self.dir, "--max-usd", "1", "--voter", "two"], transport, FakeGold())
        self.assertEqual(code, 2)
        self.assertIn("two has no `license_checked`", err.getvalue())
        # The adjudicator is held to the same.
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all)).tag(name)
        config = copy.deepcopy(CONFIG)
        del config["models"]["judge"]["license_checked"]
        with self.assertRaisesRegex(label.ConfigError, "judge has no `license_checked`"):
            self.runner(FakeTransport(answer_all), config=config).judge("merge", [("one", False), ("two", False)])

    def test_a_model_with_no_licence_or_no_card_starts_no_run(self):
        for key in ("license", "license_url"):
            config = copy.deepcopy(CONFIG)
            del config["models"]["two"][key]
            transport = FakeTransport(answer_all)
            with self.assertRaisesRegex(label.ConfigError, f"two has no `{key}` in models of .*voters.json"):
                self.runner(transport, config=config).tag("two")
            self.assertEqual((transport.gets, transport.posts), ([], []), "nothing is looked up or asked")
            self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "two")))
        config = copy.deepcopy(CONFIG)
        config["external"]["spacy"]["license"] = " "
        source = os.path.join(self.dir, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\tVERB\t_\t_\t_\t_\t_\tKind=Word\n\n")
        with self.assertRaisesRegex(label.ConfigError, "spacy has no `license` in external"):
            label.register(self.runner(None, config=config), "spacy", source, "en-core-web-trf", None, None)

    def test_a_run_is_not_continued_when_voters_json_or_the_licence_changed(self):
        def stop(body, count):
            if count >= 2:
                raise openrouter.ApiError("HTTP 400: stop here")
            return answer_all(body)

        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(stop)).tag("two")
        before = label.read(os.path.join(self.dir, "raw", "two", "r1", "run.json"))
        saved = label.read(self.voters_file)
        label.write(self.voters_file, saved + " ")
        with self.assertRaisesRegex(openrouter.ApiError, "other voters_sha256 than it would have now"):
            self.runner(FakeTransport(answer_all)).tag("two")
        label.write(self.voters_file, saved)
        config = copy.deepcopy(CONFIG)
        config["models"]["two"]["license_checked"] = "2026-10-05"
        with self.assertRaisesRegex(openrouter.ApiError, "other license_checked than it would have now"):
            self.runner(FakeTransport(answer_all), config=config).tag("two")
        config["models"]["two"]["license_checked"] = "2026-10-01"
        config["models"]["two"]["license"] = "MIT"
        with self.assertRaisesRegex(openrouter.ApiError, "other license than it would have now"):
            self.runner(FakeTransport(answer_all), config=config).tag("two")
        self.assertEqual(label.read(os.path.join(self.dir, "raw", "two", "r1", "run.json")), before)
        # As it was, the run goes on and keeps its record.
        self.runner(FakeTransport(answer_all)).tag("two")
        self.assertEqual([row["status"] for row in self.runs_rows()], ["complete"])

    def test_register_records_the_licence_of_its_external_entry_and_refuses_without_one(self):
        source = os.path.join(self.dir, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\t_\t_\t_\t_\t_\t_\tKind=Word\n\n")
        label.register(self.runner(None), "spacy", source, "en-core-web-trf", "3.8.0", None)
        row = self.runs_rows()[0]
        self.assertEqual((row["license"], row["license_checked"]), ("MIT", "2026-10-01"))
        self.assertEqual(len(row["voters_sha256"]), 64)
        with self.assertRaisesRegex(label.ConfigError, "is the model `en-core-web-trf`, not `en_core_web_sm`"):
            label.register(self.runner(None), "spacy", source, "en_core_web_sm", None, None)
        with self.assertRaisesRegex(label.ConfigError, "`stanza` is not in `external`"):
            label.register(self.runner(None), "stanza", source, "en-core-web-trf", None, None)
        config = copy.deepcopy(CONFIG)
        del config["external"]["spacy"]["license_checked"]
        with self.assertRaisesRegex(label.ConfigError, "spacy has no `license_checked` in external"):
            label.register(self.runner(None, config=config), "spacy", source, "en-core-web-trf", None, None)
        self.assertEqual(len(self.runs_rows()), 1, "a refused register records no run")


class RoundFourTests(Base):
    """What the fourth audit asked for: a limit on failure, endpoint switching only for the
    endpoint's failures, three voters, a safe `--settle-from`, statuses, a shared state
    directory."""

    def runner(self, transport, config=None, **more):
        config = copy.deepcopy(config or CONFIG)
        config["settings"].update(pause_s=0, backoff_s=0)
        return super().runner(transport, config=config, **more)

    def args(self, *more):
        return label.parser().parse_args(["tag", "--dir", self.dir, "--max-usd", "10", *more])

    def command(self, transport, *more, config=None, gold=None):
        config = copy.deepcopy(config or CONFIG)
        config["settings"].update(pause_s=0, backoff_s=0)
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.command_tag(self.args(*more), config, transport, gold or FakeGold())
        return code, out.getvalue(), err.getvalue()

    def run_json(self, name, run):
        return json.loads(label.read(os.path.join(self.dir, "raw", name, run, "run.json")))

    def statuses(self):
        return [(row["run"], row["status"]) for row in self.runs_rows()]

    @staticmethod
    def batches_of(size, config=None):
        config = copy.deepcopy(config or CONFIG)
        config["settings"]["batch_size"] = size
        return config

    @staticmethod
    def cut_off(body, count=0):
        return chat("d1: N.s", provider=PROVIDERS[body["provider"]["order"][0]], finish="length")

    @staticmethod
    def wrong_codes(body, count=0):
        return chat("\n".join(f"{i}: N.s" for i in asked_ids(body)), provider=PROVIDERS[body["provider"]["order"][0]])

    def judged(self, gold):
        """`judge` of voters one and two, whose tags are made from right answers."""
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all), gold=gold).tag(name)

    # -- 1. the failure limit

    def test_a_run_that_mostly_abstains_ends_failed_and_tag_exits_non_zero(self):
        code, out, err = self.command(FakeTransport(self.wrong_codes), "--voter", "two")
        self.assertEqual(code, label.EXIT_FAILED)
        self.assertNotEqual(code, 0)
        self.assertIn("failed", err)
        self.assertIn("3 of 3 sentences abstain", err)
        self.assertNotIn("done", out, "it does not say it is done")
        record = self.run_json("two", "r1")
        self.assertTrue(record["failed"])
        self.assertNotIn("complete", record)
        self.assertEqual(self.statuses(), [("r1", "failed")])
        # Nothing continues it, it does not hide a rerun, and a merge does not take tags from it.
        runner = self.runner(None)
        self.assertIsNone(runner.incomplete_run("two"))
        self.assertIsNone(runner.complete_run("two"))
        label.write(os.path.join(self.dir, "tags", "two.conllu"), "# Runs = r1\n")
        with self.assertRaisesRegex(label.GoldError, "did not finish"):
            runner.check_tags_run("two")
        with self.assertRaisesRegex(openrouter.ApiError, "r1 failed"):
            self.runner(FakeTransport(answer_all)).tag("two", resume="r1")
        again = FakeTransport(answer_all)
        code, _, _ = self.command(again, "--voter", "two")
        self.assertEqual(code, 0)
        self.assertEqual(self.statuses(), [("r1", "failed"), ("r2", "complete")])

    def test_rate_limit_attempts_is_a_whole_number_of_asks_defaulting_to_four(self):
        self.assertEqual(label.load_config()["settings"]["rate_limit_attempts"], 4)
        self.assertEqual(label.SETTING_DEFAULTS["rate_limit_attempts"], 4)
        for bad in (0, -1, "4", True, 2.5):
            config = copy.deepcopy(label.load_config())
            config["settings"]["rate_limit_attempts"] = bad
            path = os.path.join(self.root, "voters.json")
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "rate_limit_attempts"):
                label.load_config(path)
        config = copy.deepcopy(label.load_config())
        del config["settings"]["rate_limit_attempts"]
        path = os.path.join(self.root, "voters.json")
        label.write(path, json.dumps(config))
        self.assertEqual(label.load_config(path)["settings"]["rate_limit_attempts"], 4)

    def test_more_than_a_quarter_by_default_and_the_share_is_a_setting(self):
        settings = label.load_config()["settings"]
        self.assertEqual((settings["abstain_limit"], settings["failure_budget"]), (0.25, 40))

        def one_bad(body, count):
            return chat("d1: N.s N.s N.s _\nd2: N.s\nd3: N.s N.s _", provider="Bare")

        with self.assertRaises(label.RunFailed):
            self.runner(FakeTransport(one_bad), config=tolerant(0.33)).tag("two")
        run, left = self.runner(FakeTransport(one_bad), config=tolerant(0.34)).tag("two", again=True)
        self.assertEqual(len(left), 1)
        self.assertEqual(self.statuses(), [("r1", "failed"), ("r2", "complete")])
        for bad in (-1, "x", True, 1.5):
            config = copy.deepcopy(label.load_config())
            config["settings"]["abstain_limit"] = bad
            path = os.path.join(self.root, "voters.json")
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "abstain_limit"):
                label.load_config(path)

    def test_a_smoke_run_is_not_failed_for_abstaining(self):
        run, left = self.runner(FakeTransport(self.wrong_codes)).tag("two", limit=1)
        self.assertEqual(self.statuses(), [("r1", "smoke")])

    def test_replies_cut_off_on_both_halves_of_a_split_end_the_run_failed_after_three_calls(self):
        config = self.batches_of(3)
        transport = FakeTransport(self.cut_off)
        code, out, err = self.command(transport, "--voter", "two", config=config)
        self.assertEqual(len(transport.posts), 3, "the batch and its two halves, not 2n-1 calls")
        self.assertEqual(code, label.EXIT_FAILED)
        self.assertIn("cut off", err)
        self.assertEqual(self.statuses(), [("r1", "failed")])
        self.assertIn("cut off", self.run_json("two", "r1")["failed_because"])
        self.assertNotIn("complete", self.run_json("two", "r1"))

    def test_an_endpoint_that_cuts_every_reply_off_falls_back_to_the_next_endpoint(self):
        config = self.batches_of(3, with_fallbacks(one=["alt/fp8"]))

        def respond(body, count):
            return self.cut_off(body) if body["provider"]["order"] == ["host/fp8"] else answer_all(body)

        transport = FakeTransport(respond, WIDE_LISTING)
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r2", []))
        self.assertEqual([p["provider"]["order"] for p in transport.posts], [["host/fp8"]] * 3 + [["alt/fp8"]])
        self.assertEqual(self.statuses(), [("r1", "abandoned"), ("r2", "complete")])

    def test_backoff_and_halving_draw_on_one_budget_for_each_endpoint(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        config["settings"]["failure_budget"] = 2
        busy = FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.Retryable("HTTP 503")), WIDE_LISTING)
        with self.assertRaisesRegex(label.BudgetSpent, "budget of 2"):
            self.runner(busy, config=config).tag("one")
        self.assertEqual(len(busy.posts), 3, "the third failed attempt at the first endpoint is past its budget")
        # Cut-off calls come out of the same budget as the attempts of a retryable error.
        config = self.batches_of(3)
        config["settings"]["failure_budget"] = 2
        cut = FakeTransport(self.cut_off)
        with self.assertRaisesRegex(label.BudgetSpent, "budget of 2"):
            self.runner(cut, config=config).tag("two")
        self.assertEqual(len(cut.posts), 3)
        self.assertEqual(self.statuses()[-1], ("r2", "stopped"))
        self.assertEqual(self.runner(None).incomplete_run("two"), "r2", "the run is kept")

    def test_the_budget_starts_over_at_each_endpoint_so_a_voter_tries_every_one_it_lists(self):
        tags = ["alt/fp8", "alt2/bf16", "low2/bf16"]
        config = with_fallbacks(one=tags)
        config["settings"]["failure_budget"] = 3
        listing = copy.deepcopy(WIDE_LISTING)
        listing["data"]["endpoints"].append(
            {**listing["data"]["endpoints"][-2], "tag": "low2/bf16", "provider_name": "Low2"})
        busy = FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.Retryable("HTTP 503")), listing)
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(busy, config=config).tag("one")
        self.assertEqual([tag for tag, _ in caught.exception.tried], ["host/fp8", *tags])
        self.assertEqual([p["provider"]["order"][0] for p in busy.posts],
                         [t for t in ("host/fp8", *tags) for _ in range(3)], "three asks at each of four endpoints")
        self.assertEqual([row["status"] for row in self.runs_rows()], ["abandoned"] * 4)

    def test_the_budget_is_new_for_each_step_and_a_saved_refusal_costs_none(self):
        config = self.batches_of(3)
        config["settings"]["failure_budget"] = 2
        with self.assertRaises(label.BudgetSpent):
            self.runner(FakeTransport(self.cut_off), config=config).tag("two")
        again = FakeTransport(self.cut_off)
        with self.assertRaises(label.EndpointExhausted):
            self.runner(again, config=config).tag("two")
        self.assertEqual(again.posts, [], "the refused asks are refused again from their saved records")

    def test_every_adjudicator_part_cut_off_ends_the_run_failed_and_judge_exits_5(self):
        class Parts(FakeGold):
            def merge(self, *args, **more):
                out = super().merge(*args, **more)
                folder = os.path.join(args[0], args[1])
                for number in (2, 3, 4):
                    label.write(os.path.join(folder, f"worklist-{number:02d}.txt"), "Adjudicate.\n\nSlots:\nd1.2: \n")
                return out

        gold = Parts()
        self.judged(gold)
        transport = FakeTransport(self.cut_off)
        runner = self.runner(transport, gold=gold)
        self.assertEqual(runner.settings["per_part"], 60)
        with self.assertRaises(label.EndpointExhausted) as caught:
            runner.judge("merge", [("one", False), ("two", False)])
        self.assertTrue(caught.exception.failed)
        self.assertEqual(len(transport.posts), label.CUT_OFF_STREAK, "stopped after three parts in a row")
        self.assertEqual(self.statuses()[-1], ("r3", "failed"))
        out, err = io.StringIO(), io.StringIO()
        gold = Parts()
        args = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", "--into", "merge-b"])
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.command_judge(args, tolerant(), FakeTransport(self.cut_off), gold)
        self.assertEqual(code, label.EXIT_FAILED)

    # -- 2. whose failure it is

    def test_which_failures_belong_to_the_endpoint(self):
        for reason, owned in (
            ("HTTP 429", True), ("HTTP 500", True), ("HTTP 503", True), ("HTTP 524", True), ("HTTP 529", True),
            (openrouter.NOT_JSON, True), ("timeout", False), ("could not connect, ConnectionRefusedError", False),
            ("could not connect, gaierror", False), ("ConnectionResetError", False), ("IncompleteRead", False),
            ("HTTP 408", True), ("HTTP 425", True),
        ):
            self.assertEqual(openrouter.Retryable(reason).owned, owned, reason)

    def test_a_network_error_here_stops_the_run_and_a_rerun_continues_it(self):
        config = with_fallbacks(one=["alt/fp8", "alt2/bf16"])
        for reason in ("could not connect, ConnectionRefusedError", "could not connect, gaierror",
                       "ConnectionResetError"):
            with self.subTest(reason):
                def respond(body, count):
                    if count > 1:
                        raise openrouter.Retryable(reason)
                    return answer_all(body)

                transport = FakeTransport(respond, WIDE_LISTING)
                before = len(self.runs_rows()) if os.path.isfile(os.path.join(self.dir, "runs.tsv")) else 0
                with self.assertRaises(label.EndpointExhausted) as caught:
                    self.runner(transport, config=config).tag("one", again=True)
                run = caught.exception.run
                self.assertTrue(caught.exception.local)
                self.assertEqual({p["provider"]["order"][0] for p in transport.posts}, {"host/fp8"},
                                 "no other endpoint was tried")
                self.assertNotIn("abandoned", self.run_json("one", run))
                self.assertEqual(len(self.runs_rows()), before + 1, "and no other run was made")
                self.assertEqual(self.statuses()[-1][1], "stopped")
                self.assertEqual(self.runner(None, config=config).incomplete_run("one"), run)
                back = FakeTransport(answer_all, WIDE_LISTING)
                again, left = self.runner(back, config=config).tag("one")
                self.assertEqual((again, left), (run, []), "the network is back: the same run goes on")
                self.assertEqual(len(back.posts), 1, "and asks only for the batch it had not got")
                self.assertEqual(self.statuses()[-1], (run, "complete"))

    def test_a_network_error_stops_the_command_with_exit_2_and_says_so(self):
        config = with_fallbacks(one=["alt/fp8"])
        down = FakeTransport(lambda body, count: (_ for _ in ()).throw(
            openrouter.Retryable("could not connect, ConnectionRefusedError")), WIDE_LISTING)
        code, out, err = self.command(down, "--voter", "one", config=config)
        self.assertEqual(code, 2)
        self.assertIn("network", err)
        self.assertIn("r1 is kept", err)
        self.assertNotIn("abandoned", err)
        self.assertEqual(len(down.posts), 3, "http_attempts, at the one endpoint")

    def test_a_provider_refusal_falls_back_to_the_next_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])
        for refusal in ({"error": {"message": "the content was refused"}},
                        chat("", provider="Host", finish="content_filter")):
            with self.subTest(str(refusal)[:30]):
                def respond(body, count):
                    if body["provider"]["order"] == ["host/fp8"]:
                        return copy.deepcopy(refusal)
                    return answer_all(body)

                transport = FakeTransport(respond, WIDE_LISTING)
                run, left = self.runner(transport, config=config).tag("one", again=True)
                self.assertEqual(left, [])
                self.assertEqual(self.run_json("one", run)["endpoint"], "alt/fp8")
                abandoned = [r for r in ("r1", "r3") if os.path.isfile(os.path.join(self.dir, "raw", "one", r, "run.json"))
                             and self.run_json("one", r).get("abandoned")]
                self.assertTrue(abandoned)
                self.assertIn("provider refusal", self.run_json("one", abandoned[-1])["abandoned_because"])

    def test_a_refused_run_with_no_endpoint_left_stops_and_a_rerun_starts_afresh_at_the_first_endpoint(self):
        refusal = FakeTransport(lambda body, count: {"error": {"message": "no"}})
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(refusal).tag("two")
        self.assertFalse(caught.exception.local)
        self.assertEqual(len(refusal.posts), 1)
        self.assertTrue(self.run_json("two", "r1")["abandoned"])
        again = FakeTransport(lambda body, count: {"error": {"message": "no"}})
        with self.assertRaises(label.EndpointExhausted) as caught:
            self.runner(again).tag("two")
        self.assertEqual((len(again.posts), caught.exception.run), (1, "r2"), "asked again, not replayed from r1")
        answered = FakeTransport(answer_all)
        run, _ = self.runner(answered).tag("two")
        self.assertEqual(run, "r3")

    def test_the_shipped_config_has_no_fallback_to_deepinfra_for_deepseek_and_no_stale_note(self):
        config = label.load_config()
        self.assertNotIn("deepinfra/fp8", config["models"]["deepseek"]["provider_fallback"])
        self.assertNotIn("never switches", config["note"])
        self.assertNotIn("--again --endpoint", config["note"])
        self.assertIn("network error", config["note"])

    # -- 3. three voters

    def test_judge_passes_the_minimum_of_voters_only_when_given(self):
        gold = FakeGold()
        gold.dispute = []
        self.judged(gold)
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False), ("two", False)])
        self.assertIsNone(gold.min_voters, "deslag-gold's own default of three applies")
        self.runner(FakeTransport(answer_all), gold=gold).judge(
            "merge", [("one", False), ("two", False)], min_voters=2)
        self.assertEqual(gold.min_voters, 2)
        arguments = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "1", "--min-voters", "2"])
        self.assertEqual(arguments.min_voters, 2)
        self.assertIsNone(label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "1"]).min_voters)
        cli = label.GoldCli("deslag-gold")
        seen = []
        cli._run = lambda directory, *args: seen.append(args)
        cli.merge("d", "merge", [("one", False)], 60, min_voters=2)
        cli.merge("d", "merge", [("one", False)], 60)
        self.assertIn("--min-voters", seen[0])
        self.assertNotIn("--min-voters", seen[1])

    # -- 4. --settle-from

    def test_settle_from_is_a_plain_merge_name_inside_the_sample_and_not_into(self):
        gold = FakeGold()
        self.judged(gold)
        voters = [("one", False), ("two", False)]
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge", voters)
        elsewhere = os.path.join(self.label_root, "elsewhere")
        label.write(os.path.join(elsewhere, "adjudicated.tsv"), "item\tanswer\trun\n")
        os.symlink(elsewhere, os.path.join(self.dir, "linked"))
        merges = len([call for call in gold.calls if call[0] == "merge"])
        for bad in ("../elsewhere", "merge/..", "/etc", elsewhere, "a/b", "..", ".", "", "linked", "merge-x y"):
            with self.subTest(bad):
                with self.assertRaises(label.GoldError):
                    self.runner(FakeTransport(answer_all), gold=gold).judge(
                        "merge-b", voters, settle_from=bad)
        with self.assertRaisesRegex(label.GoldError, "is the merge being written"):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge", voters, settle_from="merge")
        with self.assertRaisesRegex(label.GoldError, "does not exist"):
            self.runner(FakeTransport(answer_all), gold=gold).judge("merge-b", voters, settle_from="nothing")
        self.assertEqual(len([call for call in gold.calls if call[0] == "merge"]), merges, "nothing was merged")
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge-b", voters, settle_from="merge")
        self.assertEqual(gold.settled_path, os.path.join(self.dir, "merge", "adjudicated.tsv"))

    def test_the_spacy_default_of_merge_is_refused_when_it_is_the_merge_written(self):
        gold = FakeGold()
        self.judged(gold)
        arguments = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", "--spacy"])
        with self.assertRaisesRegex(label.GoldError, "is the merge being written"):
            label.command_judge(arguments, CONFIG, FakeTransport(answer_all), gold)

    # -- 5. runs.tsv, cost.tsv

    def test_runs_tsv_says_what_became_of_each_run_and_counts_every_call_that_was_paid(self):
        config = with_fallbacks(one=["alt/fp8"])
        config = self.batches_of(3, config)

        def respond(body, count):
            if body["provider"]["order"] == ["host/fp8"]:
                return chat("d1: N.s", provider="Host", finish="length", prompt=100, completion=20, cost=0.01)
            return answer_all(body)

        transport = FakeTransport(respond, WIDE_LISTING)
        self.runner(transport, config=config).tag("one")
        self.runner(FakeTransport(answer_all, WIDE_LISTING), config=config).tag("two", limit=1)
        with self.assertRaises(label.RunFailed):
            self.runner(FakeTransport(self.wrong_codes, WIDE_LISTING), config=config).tag("two", again=True)
        first, *_ = self.runs_rows()
        self.assertEqual(self.statuses(), [("r1", "abandoned"), ("r2", "complete"), ("r3", "smoke"), ("r4", "failed")])
        self.assertEqual(first["calls"], "3", "the three cut-off calls are calls, tokens and seconds of the run")
        self.assertEqual((first["prompt_tokens"], first["completion_tokens"]), ("300", "60"))
        self.assertAlmostEqual(float(first["cost_usd"]), 0.03 + 0.0, places=2)
        lines = label.read(os.path.join(self.dir, "raw", "one", "r1", "calls.jsonl")).splitlines()
        self.assertEqual(len(lines), len(transport.posts) - 1, "one row for every POST that was answered")
        table = label.cost_table(self.runner(None).write_runs(), 3).splitlines()
        self.assertEqual(table[0].split("\t")[:4], ["run", "role", "name", "status"])
        self.assertEqual([row.split("\t")[3] for row in table[1:]], ["abandoned", "complete", "smoke", "failed"])

    def test_a_stopped_run_and_an_outside_run_have_their_statuses(self):
        with self.assertRaises(openrouter.ApiError):
            self.runner(FakeTransport(lambda body, count: (_ for _ in ()).throw(openrouter.ApiError("HTTP 400: x")))).tag("two")
        self.assertEqual(self.statuses(), [("r1", "stopped")])
        source = os.path.join(self.dir, "spacy.conllu")
        label.write(source, "# sent_id = d1\n1\tRun\t_\t_\t_\t_\t_\t_\t_\tKind=Word\n\n")
        label.register(self.runner(None), "spacy", source, "en-core-web-trf", None, None)
        self.assertEqual(self.statuses(), [("r1", "stopped"), ("r2", "complete")])

    def test_run_json_is_written_by_a_temporary_file_and_a_rename(self):
        self.runner(FakeTransport(answer_all)).tag("two", limit=1)
        path = os.path.join(self.dir, "raw", "two", "r1", "run.json")
        before = label.read(path)
        renamed = []
        real = os.replace

        def spy(source, target):
            renamed.append((source, target))
            real(source, target)

        runner = self.runner(None)
        with unittest.mock.patch("os.replace", spy):
            runner.update_run("two", "r1", note="x")
        self.assertEqual([target for _, target in renamed], [path])
        self.assertNotEqual(renamed[0][0], path)
        self.assertEqual(json.loads(label.read(path))["note"], "x")
        # A crash at the rename leaves the old file whole.
        label.write(path, before)

        def crash(source, target):
            raise OSError("killed")

        with unittest.mock.patch("os.replace", crash), self.assertRaises(OSError):
            runner.update_run("two", "r1", note="y")
        self.assertEqual(label.read(path), before)
        json.loads(label.read(path))

    # -- 6. the state directory

    def test_the_state_directory_is_outside_the_checkout_and_follows_the_environment(self):
        self.assertTrue(ledger.state_dir().startswith(self.root), "the tests use a temporary one")
        self.assertFalse(ledger.state_dir().startswith(self.label_root))
        saved = {name: os.environ.get(name) for name in ("LABEL_STATE", "XDG_STATE_HOME", "HOME")}
        self.addCleanup(lambda: [os.environ.pop(n, None) if v is None else os.environ.__setitem__(n, v)
                                 for n, v in saved.items()])
        del os.environ["LABEL_STATE"]
        os.environ["XDG_STATE_HOME"] = "/xdg/state"
        os.environ["HOME"] = "/home/someone"
        self.assertEqual(ledger.state_dir(), "/xdg/state/deslag-label")
        del os.environ["XDG_STATE_HOME"]
        self.assertEqual(ledger.state_dir(), "/home/someone/.local/state/deslag-label")
        os.environ["XDG_STATE_HOME"] = ""
        self.assertEqual(ledger.state_dir(), "/home/someone/.local/state/deslag-label")
        os.environ["LABEL_STATE"] = os.path.join(self.root, "named")
        self.assertEqual(ledger.state_dir(), os.path.join(self.root, "named"))

    def test_the_ledger_and_run_ids_are_not_written_under_the_checkout(self):
        self.runner(FakeTransport(answer_all)).tag("two")
        self.assertTrue(os.path.isfile(os.path.join(self.state, "ledger.tsv")))
        self.assertFalse(os.path.exists(os.path.join(self.label_root, "ledger.tsv")))
        self.assertGreater(self.ledger().total(), 0)

    def test_two_checkouts_share_the_cap_and_never_share_a_run_id(self):
        other = os.path.join(self.root, "other", ".label")
        a = ledger.open_ledger(self.label_root)
        b = ledger.open_ledger(other)
        self.assertEqual((a.new_run(), b.new_run(), a.new_run()), ("r1", "r2", "r3"))
        a.reserve(1.0, 0.6, dir="d", run="r1", role="voter", name="n")
        with self.assertRaises(ledger.CapExceeded):
            b.reserve(1.0, 0.6, dir="d", run="r2", role="voter", name="n")

    def test_every_open_imports_the_checkouts_ledger_rows_the_state_lacks_exactly_once(self):
        old = ledger.Ledger(self.label_root)
        old._append(id="c-1", state="settled", run="r5", role="voter", name="n", cost_usd="0.50000000")
        label.write(os.path.join(self.label_root, "dev", "runs.tsv"), "run\tmodel\nr1\ta\nr9\tb\n")
        label.write(os.path.join(self.label_root, "deep", "er", "runs.tsv"), "run\tmodel\nr7\ta\n")
        label.write(os.path.join(self.label_root, "owner", "runs.tsv"), "run\tmodel\nnot-a-run\tx\n")
        self.assertFalse(os.path.exists(os.path.join(self.state, "ledger.tsv")))
        fresh = ledger.open_ledger(self.label_root)
        self.assertAlmostEqual(fresh.total(), 0.5, msg="what the checkout had spent counts against the cap")
        self.assertEqual(fresh.new_run(), "r10", "above r9 of a runs.tsv, not just r5 of the ledger")
        # A row the checkout adds later is taken in on the next open, once, and the file is left as it was.
        old._append(id="c-2", state="settled", run="r6", role="voter", name="n", cost_usd="3.00000000")
        again = ledger.open_ledger(self.label_root)
        self.assertAlmostEqual(again.total(), 3.5)
        self.assertEqual(again.new_run(), "r11")
        self.assertAlmostEqual(old.total(), 3.5)
        before = label.read(os.path.join(self.state, "ledger.tsv"))
        again = ledger.open_ledger(self.label_root)
        self.assertAlmostEqual(again.total(), 3.5, msg="not counted twice")
        self.assertEqual(label.read(os.path.join(self.state, "ledger.tsv")), before, "nothing new, nothing written")

    def test_the_ledger_does_not_depend_on_which_checkout_opened_the_state_first(self):
        other = os.path.join(self.root, "other", ".label")
        mine = ledger.Ledger(self.label_root)
        for number in range(1, 6):
            mine._append(id=f"c-{number}", state="settled", run=f"r{number}", role="voter", name="n",
                         cost_usd="1.00000000")
        # Another checkout opens the state directory first: it has not spent any money, and runs r1.
        first = ledger.open_ledger(other)
        self.assertEqual(first.new_run(), "r1")
        self.assertAlmostEqual(first.total(), 0.0)
        # Then this one opens: its $5 counts, and its next run is above both its own r5 and the r1.
        later = ledger.open_ledger(self.label_root)
        self.assertAlmostEqual(later.total(), 5.0)
        self.assertEqual(later.new_run(), "r6")
        # And the other checkout, opening again, sees the same total and an id nobody has had.
        self.assertAlmostEqual(ledger.open_ledger(other).total(), 5.0)
        self.assertEqual(ledger.open_ledger(other).new_run(), "r7")
        self.assertAlmostEqual(self.ledger().total(), 5.0)

    def test_the_cap_counts_what_a_checkout_spent_before_another_opened_the_state(self):
        other = os.path.join(self.root, "other", ".label")
        ledger.open_ledger(other)
        old = ledger.Ledger(self.label_root)
        old._append(id="c-1", state="settled", run="r5", role="voter", name="n", cost_usd="9.50000000")
        transport = FakeTransport(answer_all)
        with self.assertRaises(ledger.CapExceeded):
            self.runner(transport, max_usd=9.5001).tag("two")
        self.assertEqual(transport.posts, [])

    def test_the_next_run_id_is_above_the_runs_tables_and_raw_folders_of_the_checkout(self):
        label.write(os.path.join(self.label_root, "dev", "runs.tsv"), "run\tmodel\nr3\ta\n")
        os.makedirs(os.path.join(self.label_root, "dev", "raw", "one", "r12"))
        self.assertEqual(ledger.open_ledger(self.label_root).new_run(), "r13")

    def test_every_run_has_the_random_state_id_of_the_state_directory(self):
        run, _ = self.runner(FakeTransport(answer_all)).tag("one")
        first = self.run_json("one", run)["state_id"]
        self.assertRegex(first, r"^[0-9a-f]{8}$")
        self.assertEqual(self.ledger().state_id(), first)
        self.runner(FakeTransport(answer_all)).tag("two")
        self.assertEqual({row["state_id"] for row in self.runs_rows()}, {first})
        self.assertIn("state_id", label.RUN_COLUMNS)
        # Another state directory is another id.
        os.environ[ledger.STATE_VARIABLE] = os.path.join(self.root, "state2")
        self.assertNotEqual(ledger.open_ledger(self.label_root).state_id(), first)

    def test_a_checkout_with_runs_but_no_ledger_still_starts_its_ids_above_them(self):
        label.write(os.path.join(self.label_root, "dev", "runs.tsv"), "run\tmodel\nr4\ta\n")
        self.assertEqual(ledger.open_ledger(self.label_root).new_run(), "r5")
        self.assertEqual(ledger.open_ledger(self.label_root).new_run(), "r6")

    def test_a_runner_imports_the_checkouts_ledger_into_the_cap(self):
        old = ledger.Ledger(self.label_root)
        old._append(id="c-1", state="settled", run="r5", role="voter", name="n", cost_usd="9.50000000")
        transport = FakeTransport(answer_all)
        with self.assertRaises(ledger.CapExceeded):
            self.runner(transport, max_usd=9.5001).tag("two")
        self.assertEqual(transport.posts, [], "the cap counted what the checkout had spent")
        run, _ = self.runner(FakeTransport(answer_all), max_usd=20.0).tag("two")
        self.assertEqual(run, "r6")

    # -- 8. adjudicator cut-offs, left-out words

    def test_a_cut_off_adjudicator_part_is_asked_again_in_halves_of_the_part_size(self):
        class Sizes(FakeGold):
            sizes = []

            def read_answers(self, directory, into, run, files, per_part):
                self.sizes.append(per_part)
                return super().read_answers(directory, into, run, files, per_part)

        gold = Sizes()
        self.judged(gold)
        Sizes.sizes = []
        runner = self.runner(FakeTransport(self.cut_off), gold=gold)
        left = runner.judge("merge", [("one", False), ("two", False)])
        self.assertEqual(sorted(left), ["d1.2", "d2.3"], "the items stay open and are left out")
        self.assertEqual(Sizes.sizes, [30, 15, 8], "the retry parts are half the size after each cut-off round")
        record = self.run_json("judge", "r3")
        self.assertEqual(record["cut_off"], {"calls": 3, "open_items": 2})
        self.assertNotIn("complete", record)
        self.assertEqual(gold.left_open, True)

    def test_a_round_without_a_cut_off_keeps_the_part_size(self):
        class Sizes(FakeGold):
            sizes = []

            def read_answers(self, directory, into, run, files, per_part):
                self.sizes.append(per_part)
                return super().read_answers(directory, into, run, files, per_part)

        gold = Sizes()
        self.judged(gold)
        Sizes.sizes = []
        self.runner(FakeTransport(lambda body, count: chat("nothing", provider="Bare")), gold=gold).judge(
            "merge", [("one", False), ("two", False)])
        self.assertEqual(Sizes.sizes, [60, 60, 60])

    def test_finish_leaves_words_open_only_when_there_are_open_items(self):
        gold = FakeGold()
        gold.dispute = []
        self.judged(gold)
        self.runner(FakeTransport(answer_all), gold=gold).judge("merge", [("one", False), ("two", False)])
        self.assertFalse(gold.left_open, "no item was open, so a word Rust finds open is an error, not a count")

    def test_the_make_targets_pass_label_flags_through_to_the_judge(self):
        make = shutil.which("make")
        if make is None:
            self.skipTest("make is not installed")
        repo = os.path.dirname(os.path.dirname(label.HERE))
        for target in ("generate-label-cost", "generate-label-judge-dev", "generate-label-judge-owner"):
            done = subprocess.run(
                [make, "-n", "-C", repo, target, "LABEL_FLAGS=--strict --settle-from merge", "MAX_USD=1"],
                capture_output=True, text=True, check=False,
            )
            judges = [line for line in done.stdout.splitlines() if "label.py judge" in line]
            self.assertTrue(judges, f"{target}: {done.stdout}{done.stderr}")
            self.assertTrue(all("--strict --settle-from merge" in line for line in judges), f"{target}: {judges}")

    def test_the_cost_command_says_how_many_words_were_left_out(self):
        draw = os.path.join(self.dir, "merge")
        label.write(os.path.join(draw, "unsettled.tsv"), "sent_id\ttoken\tform\nd1\t3\tx\nd2\t1\ty\n")
        out = io.StringIO()
        arguments = label.parser().parse_args(["cost", "--dir", self.dir])
        with contextlib.redirect_stdout(out):
            label.command_cost(arguments, CONFIG)
        self.assertIn("2 words the adjudicator never settled are left out", out.getvalue())

    # -- the cut-off rule for a split

    def eight_sentences(self):
        """The sample with eight sentences, d1 to d8, in place of the fixture's three."""
        sentences = [(f"d{n}", ["Run", "it", "now", "."]) for n in range(1, 9)]
        saved = SENTENCES[:]
        SENTENCES[:] = sentences
        self.addCleanup(SENTENCES.__setitem__, slice(None), saved)
        label.write(os.path.join(self.dir, "sample.conllu"), skeleton())

    @staticmethod
    def looping(*loops):
        """A responder that cuts off every reply that holds one of the sentences `loops`."""

        def respond(body, count):
            if set(asked_ids(body)) & set(loops):
                return RoundFourTests.cut_off(body)
            return answer_all(body)

        return respond

    def test_two_scattered_looping_sentences_in_one_batch_abstain_and_the_run_completes(self):
        self.eight_sentences()
        config = self.batches_of(8, tolerant(0.25))
        transport = FakeTransport(self.looping("d2", "d7"))
        run, left = self.runner(transport, config=config).tag("two")
        self.assertEqual(sorted(line.split(":")[0] for line in left), ["d2", "d7"])
        self.assertEqual(self.statuses(), [("r1", "complete")], "the endpoint is not abandoned for two loops")
        self.assertEqual(len(transport.posts), 11, "the batch and its halving; d2 and d7 are cut off alone, so they are not asked again")
        record = self.run_json("two", run)["cut_off"]
        self.assertEqual(record["alone"], ["d2", "d7"])
        self.assertNotIn("batches_lost", record)

    def test_a_sentence_cut_off_alone_abstains_and_nothing_else_does(self):
        self.eight_sentences()
        config = self.batches_of(2, tolerant(0.25))
        run, left = self.runner(FakeTransport(self.looping("d3")), config=config).tag("two")
        self.assertEqual([line.split(":")[0] for line in left], ["d3"])
        self.assertEqual(self.statuses(), [("r1", "complete")])

    def test_one_lost_batch_among_many_does_not_abandon_the_endpoint(self):
        self.eight_sentences()
        # Batches of four: d1..d4 loops on d1 and d3 (halves d1,d2 and d3,d4 both cut off: lost),
        # and the other three batches answer.
        config = self.batches_of(4, tolerant(0.5))
        config["settings"]["failure_budget"] = 100
        transport = FakeTransport(self.looping("d1", "d3"))
        run, left = self.runner(transport, config=config).tag("two")
        self.assertEqual(sorted(line.split(":")[0] for line in left), ["d1", "d2", "d3", "d4"],
                         "the lost batch's sentences are asked again, and abstain if they cut off again")
        self.assertEqual(self.statuses(), [("r1", "complete")])
        self.assertGreaterEqual(self.run_json("two", run)["cut_off"]["batches_lost"], 1)

    def test_cut_offs_that_take_most_batches_abandon_the_endpoint_after_two_lost_batches(self):
        self.eight_sentences()
        config = self.batches_of(4, with_fallbacks(one=["alt/fp8"]))
        config["settings"]["failure_budget"] = 100

        def respond(body, count):
            if body["provider"]["order"] == ["host/fp8"]:
                return self.looping("d1", "d2", "d3", "d4", "d5", "d6", "d7", "d8")(body, count)
            return answer_all(body)

        transport = FakeTransport(respond, WIDE_LISTING)
        run, left = self.runner(transport, config=config).tag("one")
        self.assertEqual((run, left), ("r2", []))
        host = [p for p in transport.posts if p["provider"]["order"] == ["host/fp8"]]
        self.assertEqual(len(host), 6, "two batches of three calls each, and no third batch")
        self.assertEqual(self.statuses(), [("r1", "abandoned"), ("r2", "complete")])
        self.assertIn("cut off at max_tokens", self.runs_rows()[0]["reason"])

    # -- the runs table says why

    def test_runs_tsv_gives_a_reason_for_every_status_but_a_plain_complete(self):
        self.eight_sentences()
        # complete: no reason.
        self.runner(FakeTransport(answer_all), config=self.batches_of(4)).tag("one")
        # smoke
        self.runner(FakeTransport(answer_all), config=self.batches_of(4)).tag("two", limit=1)
        by = {row["name"]: row for row in self.runs_rows()}
        self.assertIn("reason", self.runs_rows()[0])
        self.assertEqual(by["one"]["reason"], "-")
        self.assertIn("smoke", by["two"]["reason"])
        self.assertIn("--limit 1", by["two"]["reason"])

    def test_a_stopped_run_says_what_stopped_it_and_a_failed_run_why_it_failed(self):
        config = self.batches_of(3)
        config["settings"]["failure_budget"] = 2
        with self.assertRaises(label.BudgetSpent):
            self.runner(FakeTransport(self.cut_off), config=config).tag("two")
        row = self.runs_rows()[-1]
        self.assertEqual(row["status"], "stopped")
        self.assertIn("budget of 2", row["reason"])
        code, _, _ = self.command(FakeTransport(self.wrong_codes), "--voter", "one", "--again")
        failed = [r for r in self.runs_rows() if r["name"] == "one"][-1]
        self.assertEqual(failed["status"], "failed")
        self.assertIn("abstain", failed["reason"])

    def test_an_adjudicator_run_that_finished_with_open_items_is_complete_with_the_count(self):
        gold = FakeGold()
        self.judged(gold)
        runner = self.runner(FakeTransport(lambda body, count: chat("nothing", provider="Bare")), gold=gold)
        left = runner.judge("merge", [("one", False), ("two", False)])
        self.assertEqual(sorted(left), ["d1.2", "d2.3"])
        row = [r for r in self.runs_rows() if r["role"] == "adjudicator"][0]
        self.assertEqual((row["status"], row["reason"]), ("complete", "2 items open"))

    def test_an_adjudicator_run_stopped_by_strict_says_so(self):
        gold = FakeGold()
        self.judged(gold)
        runner = self.runner(FakeTransport(lambda body, count: chat("nothing", provider="Bare")), gold=gold)
        left = runner.judge("merge", [("one", False), ("two", False)], strict=True)
        self.assertEqual(len(left), 2)
        row = [r for r in self.runs_rows() if r["role"] == "adjudicator"][0]
        self.assertEqual(row["status"], "stopped")
        self.assertIn("2 items open after the retries", row["reason"])

    # -- --trains yes reaches the merge, before the adjudicator is paid

    def test_judge_passes_trains_to_the_merge(self):
        gold = FakeGold()
        self.judged(gold)
        self.runner(FakeTransport(answer_all), gold=gold).judge(
            "merge", [("one", False), ("two", False)], trains="yes")
        self.assertEqual(gold.merge_trains, "yes")
        self.assertEqual(gold.trains, "yes")

    def test_a_merge_that_refuses_trains_yes_costs_no_adjudicator_call(self):
        class Refusing(FakeGold):
            def merge(self, *args, **kwargs):
                raise label.GoldError("deslag-gold merge: the sample holds dev text")

        gold = Refusing()
        self.judged(gold)
        transport = FakeTransport(answer_all)
        with self.assertRaisesRegex(label.GoldError, "dev text"):
            self.runner(transport, gold=gold).judge("merge", [("one", False), ("two", False)], trains="yes")
        self.assertEqual(transport.posts, [])

    # -- --endpoint

    def test_an_endpoint_flag_starts_a_new_run_when_the_complete_run_is_at_another_endpoint(self):
        config = with_fallbacks(one=["alt/fp8"])
        self.command(FakeTransport(answer_all, WIDE_LISTING), "--voter", "one", config=config)
        self.assertEqual([r["endpoint"] for r in self.runs_rows()], ["host/fp8"])
        transport = FakeTransport(answer_all, WIDE_LISTING)
        self.command(transport, "--voter", "one", "--endpoint", "alt/fp8", config=config)
        self.assertTrue(transport.posts, "a new run, not the complete one at the other endpoint")
        self.assertEqual([(r["endpoint"], r["status"]) for r in self.runs_rows()],
                         [("host/fp8", "complete"), ("alt/fp8", "complete")])
        # Asking for the endpoint it is complete at again does not change anything.
        again = FakeTransport(answer_all, WIDE_LISTING)
        self.command(again, "--voter", "one", "--endpoint", "alt/fp8", config=config)
        self.assertEqual(again.posts, [])

    def test_label_flags_limit_goes_to_the_tag_step_and_not_the_judge(self):
        make = shutil.which("make")
        if make is None:
            self.skipTest("make is not installed")
        repo = os.path.dirname(os.path.dirname(label.HERE))
        for flags in ("--limit 2 --strict", "--strict --limit=2"):
            done = subprocess.run(
                [make, "-n", "-C", repo, "generate-label-cost", f"LABEL_FLAGS={flags}", "MAX_USD=1"],
                capture_output=True, text=True, check=False,
            )
            lines = done.stdout.splitlines()
            tags = [line for line in lines if "label.py tag" in line]
            judges = [line for line in lines if "label.py judge" in line]
            self.assertEqual(len(tags), 1, done.stdout + done.stderr)
            self.assertIn("--limit 2", tags[0])
            self.assertNotIn("--strict", tags[0])
            self.assertEqual(len(judges), 1)
            self.assertNotIn("--limit", judges[0])
            self.assertIn("--strict", judges[0])

    # -- 9. numbering

    def test_files_are_ordered_by_their_numbers(self):
        names = ["batch-100.txt", "batch-11.txt", "batch-02.txt", "batch-99.txt", "batch-01.txt"]
        self.assertEqual(label.numbered(names),
                         ["batch-01.txt", "batch-02.txt", "batch-11.txt", "batch-99.txt", "batch-100.txt"])
        self.assertEqual(label.numbered(["retry-1-02-a.lines.txt", "batch-10.lines.txt", "batch-9.lines.txt"]),
                         ["batch-9.lines.txt", "batch-10.lines.txt", "retry-1-02-a.lines.txt"])

        class Many(FakeGold):
            def batches(self, directory, size):
                for number in range(1, 121):
                    label.write(os.path.join(directory, "batches", f"batch-{number:02d}.txt"), "d1: 1 x\n")

        files = [path for path, _ in self.runner(None, gold=Many()).batch_files()]
        self.assertEqual([os.path.basename(f) for f in files][:3] + [os.path.basename(files[-1])],
                         ["batch-01.txt", "batch-02.txt", "batch-03.txt", "batch-120.txt"])
        self.assertEqual([int(re.search(r"\d+", os.path.basename(f)).group()) for f in files], list(range(1, 121)))


HANDOFF_CONFIG = copy.deepcopy(CONFIG)
HANDOFF_CONFIG["adjudicator"] = "opus"
HANDOFF_CONFIG["models"]["opus"] = {
    "model": "claude-opus-5-5", "provider": "claude-code", "transport": "handoff", **LICENSED, "license": "Terms",
}
# The default adjudicator through OpenRouter, with `opus` also defined, to be named by `--adjudicator`.
BOTH_CONFIG = copy.deepcopy(CONFIG)
BOTH_CONFIG["models"]["opus"] = HANDOFF_CONFIG["models"]["opus"]


class HandoffTests(Base):
    """The adjudicator as a handoff model: requests written as files, the person running the labelling
    answers them (here, a fake that writes the files between passes), and the same command goes on."""

    def setUp(self):
        super().setUp()
        self.gold = FakeGold()
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all), gold=self.gold).tag(name)
        self.transport = FakeTransport(lambda body, count: self.fail("handoff made an HTTP call"))
        self.voters = [("one", False), ("two", False)]
        self.spent = self.ledger().total()

    def runner(self, transport, config=None, **more):
        config = copy.deepcopy(config or HANDOFF_CONFIG)
        config["settings"].update(pause_s=0, backoff_s=0)
        return super().runner(transport, config=config, **more)

    def pass_(self, **more):
        return self.runner(self.transport, gold=self.gold, **more).judge("merge", self.voters)

    def folder(self, run="r3"):
        return os.path.join(self.dir, "merge", "handoff", run)

    def requests(self, run="r3"):
        folder = self.folder(run)
        names = sorted(n for n in os.listdir(folder) if n.endswith(".request.json")) if os.path.isdir(folder) else []
        return [os.path.join(folder, name) for name in names]

    @staticmethod
    def agent(**more):
        """The agent.json handoff-run writes."""
        return {**label.agent_record("2.1.0", "claude-opus-5-5", confine.arguments("claude-opus-5-5")), **more}

    def write_agent(self, run="r3", **more):
        label.write(os.path.join(self.folder(run), "agent.json"), json.dumps(self.agent(**more)))

    def answer(self, answers=None, run="r3"):
        """What answering the requests does: for each request without a reply, write the reply to the
        path the request names. `answers` maps an item to its answer line; the default answers every one."""
        wrote = []
        for path in self.requests(run):
            request = json.loads(label.read(path))
            if os.path.isfile(request["reply_path"]):
                continue
            items = sorted(set(re.findall(r"^(d\d+\.\d+): ", request["messages"][1]["content"], re.M)))
            lines = [f"{item}: {(answers or {}).get(item, 'J | a word')}" for item in items]
            label.write(request["reply_path"], "\n".join(lines) + "\n")
            wrote.append(path)
        return wrote

    def run_json(self, name, run):
        return json.loads(label.read(os.path.join(self.dir, "raw", name, run, "run.json")))

    def run_row(self, role="adjudicator"):
        return [row for row in self.runs_rows() if row["role"] == role][-1]

    def give_up(self, *calls, reason="it fails a check every time"):
        """`handoff-run --give-up CALL ... --reason REASON`."""
        more = [arg for call in calls for arg in ("--give-up", call)]
        if reason is not None:
            more += ["--reason", reason]
        arguments = label.parser().parse_args(["handoff-run", "--dir", self.dir, "--into", "merge", *more])
        return label.command_handoff_run(arguments, copy.deepcopy(HANDOFF_CONFIG), say=self.said.append)

    def waiting_on(self):
        """The calls a pass of the judge waits on."""
        with self.assertRaises(label.HandoffWait) as caught:
            self.pass_()
        return [kind for kind, _, _ in caught.exception.waiting]

    def test_a_call_given_up_is_answered_with_nothing_and_its_items_are_asked_again(self):
        self.assertEqual(self.waiting_on(), ["part-01"])
        sha = json.loads(label.read(self.requests()[0]))["request_sha256"]
        self.assertEqual(self.give_up("part-01"), 0)
        record = json.loads(label.read(os.path.join(self.folder(), "part-01.given-up.json")))
        self.assertEqual((record["call"], record["request_sha256"], record["reason"]),
                         ("part-01", sha, "it fails a check every time"))
        self.assertEqual(label.pending_requests(self.dir, "merge"), [], "a call given up waits no more")
        self.assertEqual(self.waiting_on(), ["retry-1-01"], "its items are asked again in the retry")
        self.assertTrue(any("part-01: given up (it fails a check every time)" in line for line in self.said), self.said)
        self.answer()
        self.write_agent()
        self.assertEqual(self.pass_(), {})
        given = self.run_json("opus", "r3")["given_up"]
        self.assertEqual(given, [{"call": "part-01", "request_sha256": sha, "reason": "it fails a check every time",
                                  "date": record["date"]}])
        self.assertEqual((self.run_row()["status"], self.run_row()["reason"]), ("complete", "1 handoff calls given up"))
        self.assertEqual(self.ledger().total(), self.spent, "nothing is booked for a call given up")

    def test_calls_given_up_through_the_retries_leave_their_items_unsettled_and_counted(self):
        for call in ("part-01", "retry-1-01", "retry-2-01"):
            self.assertEqual(self.waiting_on(), [call])
            self.assertEqual(self.give_up(call), 0)
        arguments = label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "1", "--strict"])
        err = io.StringIO()
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            self.assertEqual(label.command_judge(arguments, copy.deepcopy(HANDOFF_CONFIG), self.transport, self.gold), 3)
        self.assertIn("2 items are still open", err.getvalue())
        self.assertNotIn(("finish", "merge"), self.gold.calls, "--strict finishes nothing")
        self.assertEqual(sorted(self.pass_()), ["d1.2", "d2.3"])
        self.assertTrue(self.gold.left_open, "the finish leaves the items open, unsettled")
        self.assertEqual([entry["call"] for entry in self.run_json("opus", "r3")["given_up"]],
                         ["part-01", "retry-1-01", "retry-2-01"])
        self.assertEqual((self.run_row()["status"], self.run_row()["reason"]),
                         ("complete", "2 items open, 3 handoff calls given up"))
        said = []
        label.command_status(label.parser().parse_args(["status", "--dir", self.dir]), HANDOFF_CONFIG, say=said.append)
        self.assertIn("adjudicator opus (merge): r3 complete, $0.0000; 0 requests waiting, 0 replies present, "
                      "3 calls given up", said)

    def test_only_a_call_waiting_is_given_up_and_only_with_a_reason(self):
        self.waiting_on()
        with self.assertRaisesRegex(label.GoldError, "the call part-09; the calls waiting are part-01"):
            self.give_up("part-09")
        with self.assertRaisesRegex(label.ConfigError, "--give-up needs --reason"):
            self.give_up("part-01", reason=None)
        with self.assertRaisesRegex(label.ConfigError, "--give-up needs --reason"):
            self.give_up("part-01", reason="  ")
        arguments = label.parser().parse_args(["handoff-run", "--dir", self.dir, "--into", "merge", "--reason", "x"])
        with self.assertRaisesRegex(label.ConfigError, "goes with --give-up"):
            label.command_handoff_run(arguments, copy.deepcopy(HANDOFF_CONFIG), say=self.said.append)
        self.assertEqual([name for name in os.listdir(self.folder()) if name.endswith(label.GIVEN_UP)], [])

    def test_a_call_given_up_for_an_older_request_is_not_given_up(self):
        self.waiting_on()
        self.assertEqual(self.give_up("part-01"), 0)
        path = os.path.join(self.folder(), "part-01.given-up.json")
        record = json.loads(label.read(path))
        record["request_sha256"] = "0" * 64
        label.write(path, json.dumps(record))
        self.assertEqual(self.waiting_on(), ["part-01"], "a new request of the call is asked")
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1)
        self.assertNotIn("given_up", self.run_json("opus", "r3"))

    def test_status_counts_the_requests_waiting_and_the_replies_present(self):
        def status():
            said = []
            arguments = label.parser().parse_args(["status", "--dir", self.dir])
            label.command_status(arguments, HANDOFF_CONFIG, say=said.append)
            return [line for line in said if line.startswith("adjudicator")]

        self.assertEqual(status(), ["adjudicator opus (merge): no run; 0 requests waiting, 0 replies present"])
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        waiting = len(self.requests())
        self.assertGreater(waiting, 0)
        self.assertEqual(status(), [f"adjudicator opus (merge): r3 stopped, $0.0000; {waiting} requests waiting, 0 replies present"])
        self.answer()
        self.assertEqual(status(), [f"adjudicator opus (merge): r3 stopped, $0.0000; 0 requests waiting, {waiting} replies present"])

    def test_a_pass_writes_every_request_then_waits_without_a_call_a_key_or_a_booking(self):
        before = self.ledger().total()
        with self.assertRaisesRegex(label.HandoffWait, "waiting on 1 handoff replies") as caught:
            self.pass_()
        self.assertEqual(self.transport.posts, [])
        self.assertEqual(self.transport.gets, [], "no listing: a handoff model has no endpoint to look up")
        self.assertEqual(self.transport.keys, [])
        self.assertEqual(self.ledger().total(), before)
        self.assertEqual(self.requests(), [os.path.join(self.folder(), "part-01.request.json")])
        kind, request_path, reply_path = caught.exception.waiting[0]
        self.assertEqual((kind, request_path), ("part-01", self.requests()[0]))
        request = json.loads(label.read(request_path))
        self.assertEqual(request["model"], "claude-opus-5-5")
        self.assertEqual([m["role"] for m in request["messages"]], ["system", "user"])
        self.assertIn("Slots:", request["messages"][1]["content"])
        digest = hashlib.sha256(label.canonical_json(
            {"model": request["model"], "messages": request["messages"]}).encode("utf-8")).hexdigest()
        self.assertEqual(request["request_sha256"], digest)
        self.assertEqual(os.path.basename(reply_path), f"part-01.{digest[:12]}.reply.txt")
        self.assertEqual(request["reply_path"], reply_path)
        row = self.run_row()
        self.assertEqual((row["status"], row["provider"], row["endpoint"], row["cost_usd"]),
                         ("stopped", "claude-code", "claude-code", "0.00000000"))
        self.assertEqual(row["reason"], "waiting on 1 handoff replies")
        self.assertEqual((row["prompt_tokens"], row["completion_tokens"], row["seconds"]), ("-", "-", "-"))
        self.assertEqual((row["quantization"], row["price_in_per_m"], row["listing"]), ("-", "-", "-"),
                         "a handoff run has none of these, and the table says `-`, not None")

    def test_the_whole_loop_with_a_retry_round_and_a_stale_reply_refused(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        first = self.requests()[0]
        # A reply with the name of an older request is never read, and is said so.
        stale = os.path.join(self.folder(), "part-01.aaaaaaaaaaaa.reply.txt")
        label.write(stale, "d1.2: J | stale\nd2.3: J | stale\n")
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.assertTrue(any("answers an older request" in line for line in self.warned), self.warned)
        # The agents answer, but there is no agent.json: nothing is read without a record of who made it.
        os.remove(stale)
        self.answer({"d2.3": "no bar here"})
        with self.assertRaisesRegex(openrouter.ApiError, "agent.json"):
            self.pass_()
        self.assertAlmostEqual(self.ledger().total(), self.spent)
        # With the record, the first round settles d1.2, d2.3 does not have a good answer, and a
        # retry round is asked.
        self.write_agent()
        with self.assertRaisesRegex(label.HandoffWait, "waiting on 1 handoff replies") as caught:
            self.pass_()
        self.assertEqual(caught.exception.waiting[0][0], "retry-1-01")
        self.assertEqual([os.path.basename(p) for p in self.requests()], ["part-01.request.json", "retry-1-01.request.json"])
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "raw", "opus", "r3", "part-01.reply.txt")),
                        "an accepted reply is saved into raw/ as an OpenRouter reply is")
        self.assertEqual(self.run_row()["status"], "stopped")
        self.assertEqual(self.requests()[0], first, "the first request is as it was")
        # The retry is answered; the run completes with nothing open and the same command finished it.
        self.answer()
        left = self.pass_()
        self.assertEqual(left, {})
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "merge", "labelled.conllu")))
        row = self.run_row()
        self.assertEqual((row["status"], row["reason"], row["calls"], row["cost_usd"]), ("complete", "-", "2", "0.00000000"))
        self.assertAlmostEqual(self.ledger().total(), self.spent, msg="handoff calls cost nothing here")
        rows = [r for r in self.ledger().rows() if r["run"] == "r3" and r["role"] == "adjudicator"]
        self.assertEqual({(r["provider"], r["cost_usd"], r["state"]) for r in rows}, {("claude-code", "0.00000000", "settled")})
        self.assertEqual({r["prompt_tokens"] for r in rows}, {"-"}, "tokens are unknown, not 0")
        self.assertEqual(len(rows), 2)
        meta = self.run_json("opus", "r3")
        self.assertEqual(meta["agent"], self.agent())
        self.assertEqual(meta["agent"]["tools"], "Read,Write", "the tools the agents had are in the run's record")
        self.assertEqual(json.loads(row["settings"])["agent"], self.agent())
        self.assertEqual(json.loads(row["settings"])["agent"]["tools"], "Read,Write")
        calls = [json.loads(line) for line in label.read(os.path.join(self.dir, "raw", "opus", "r3", "calls.jsonl")).splitlines()]
        self.assertEqual([c["prompt_tokens"] for c in calls], [None, None])
        self.assertEqual(self.transport.posts, [])

    def test_a_reply_to_a_request_that_changed_is_not_read(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer()
        self.gold.dispute = ["d1.2"]  # the worklist is another, so its request is another
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.assertEqual(len(self.requests()), 1, "the request no longer asked for is not left to be answered")
        old_reply = [n for n in os.listdir(self.folder()) if n.endswith(".reply.txt")]
        self.assertEqual(len(old_reply), 1, "its old reply stays, unread")
        self.assertNotEqual(old_reply[0], json.loads(label.read(self.requests()[0]))["reply_name"])

    def test_agent_json_is_required_complete_and_matches_the_model_and_the_template(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.answer()
        cases = [
            ({"effort": ""}, "lacks effort"),
            ({"tools": ""}, "lacks tools"),
            ({"model_reported": "claude-sonnet-5-5"}, "claude-opus-5-5"),
            ({"prompt_sha256": "0" * 64}, "another agent prompt"),
            ({"safe_mode": False}, "lacks safe_mode"),
            ({"safe_mode": "yes"}, "does not record the confined process"),
            ({"args": ["-p", "--model", "claude-opus-5-5", "--tools", "Read,Write"]}, "does not record the confined process"),
            ({"args": []}, "lacks args"),
            ({"cwd": ""}, "lacks cwd"),
            ({"tools": "Read,Write,Bash"}, "other tools"),
        ]
        for more, message in cases:
            self.write_agent(**more)
            with self.assertRaisesRegex(openrouter.ApiError, message):
                self.pass_()
        label.write(os.path.join(self.folder(), "agent.json"), json.dumps({"harness": "claude-code"}))
        with self.assertRaisesRegex(openrouter.ApiError, "lacks version"):
            self.pass_()
        self.assertAlmostEqual(self.ledger().total(), self.spent)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "opus", "r3", "part-01.reply.txt")))

    def main_code(self, *more):
        """`label.py judge --adjudicator opus` through main, which turns an ApiError into exit 2."""
        out, err = io.StringIO(), io.StringIO()
        with unittest.mock.patch.object(label, "load_config", return_value=copy.deepcopy(BOTH_CONFIG)), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.main(
                ["judge", "--dir", self.dir, "--max-usd", "10", "--adjudicator", "opus", *more],
                self.transport, self.gold,
            )
        return code, out.getvalue(), err.getvalue()

    def test_a_run_has_one_agent_and_a_changed_agent_json_makes_the_pass_refuse(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer({"d2.3": "no bar"})
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        first = self.run_json("opus", "r3")["agent"]
        self.assertEqual(first, self.agent())
        # The person running the labelling upgrades Claude Code between rounds and rewrites agent.json.
        self.write_agent(version="9.9.9")
        self.answer()
        spent = self.ledger().total()
        with self.assertRaisesRegex(openrouter.ApiError, "now differs from the agent this run recorded \\(in version\\)"):
            self.pass_()
        self.assertEqual(self.run_json("opus", "r3")["agent"], first, "the record of the run is not overwritten")
        self.assertEqual(json.loads(self.run_row()["settings"])["agent"]["version"], "2.1.0")
        self.assertAlmostEqual(self.ledger().total(), spent)
        calls = label.read(os.path.join(self.dir, "raw", "opus", "r3", "calls.jsonl")).splitlines()
        self.assertEqual(len(calls), 1, "the reply of the second round was not taken")
        code, _, err = self.main_code()
        self.assertEqual(code, 2)
        self.assertIn("a run has one agent", err)
        self.assertIn("--again", err)
        # Restored, the run goes on; or --again starts a new run, whose agent is the new one.
        self.write_agent()
        self.assertEqual(self.pass_(), {})
        self.write_agent(version="9.9.9")
        with self.assertRaises(label.HandoffWait):
            self.runner(self.transport, gold=self.gold).judge("merge", self.voters, again=True)
        self.assertEqual(self.run_json("opus", "r4").get("agent"), None)

    def test_a_reply_that_is_not_utf8_or_is_empty_is_warned_about_and_the_item_stays_pending(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        reply = json.loads(label.read(self.requests()[0]))["reply_path"]
        for content, why in ((b"d1.2: J | a w\xe9rd\n", "is not valid UTF-8"), (b"", "is empty"), (b" \n\n", "is empty")):
            with open(reply, "wb") as handle:
                handle.write(content)
            self.warned.clear()
            with self.assertRaisesRegex(label.HandoffWait, "waiting on 1 handoff replies"):
                self.pass_()
            self.assertEqual(len([w for w in self.warned if reply in w and why in w]), 1, self.warned)
            self.assertEqual(self.requests(), [os.path.join(self.folder(), "part-01.request.json")])
            out, err = io.StringIO(), io.StringIO()
            with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                code = label.command_handoff(
                    label.parser().parse_args(["handoff", "--dir", self.dir, "--into", "merge"]), CONFIG)
            self.assertEqual((code, out.getvalue().splitlines()), (0, self.requests()), "still listed as pending")
            self.assertIn(reply, err.getvalue())
            self.assertIn(why, err.getvalue())
            code, _, err = self.command("--adjudicator", "opus")
            self.assertEqual(code, label.EXIT_HANDOFF, err)
        self.assertEqual(self.ledger().total(), self.spent)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "raw", "opus", "r3", "part-01.reply.txt")))
        # Written again as text, the reply is taken.
        label.write(reply, "d1.2: J | a word\nd2.3: J | a word\n")
        self.assertEqual(self.pass_(), {})

    def test_a_pass_that_stops_on_an_error_leaves_the_requests_of_the_other_parts(self):
        class Parts(FakeGold):
            def merge(self, *args, **more):
                out = super().merge(*args, **more)
                label.write(os.path.join(args[0], args[1], "worklist-02.txt"), "Adjudicate.\n\nSlots:\nd3.2: \n")
                return out

        self.gold = Parts()
        with self.assertRaisesRegex(label.HandoffWait, "waiting on 2 handoff replies"):
            self.pass_()
        names = ["part-01.request.json", "part-02.request.json"]
        self.assertEqual([os.path.basename(p) for p in self.requests()], names)
        # part-01 is answered, and agent.json is missing: the pass stops on that, in part-01, before it
        # has written part-02 again.
        first = json.loads(label.read(self.requests()[0]))
        label.write(first["reply_path"], "d1.2: J | a word\nd2.3: J | a word\n")
        with self.assertRaisesRegex(openrouter.ApiError, "agent.json"):
            self.pass_()
        self.assertEqual([os.path.basename(p) for p in self.requests()], names)
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            label.command_handoff(label.parser().parse_args(["handoff", "--dir", self.dir, "--into", "merge"]), CONFIG)
        self.assertEqual(out.getvalue().splitlines(), [self.requests()[1]], "part-02 is still listed")
        # A pass that gets to its end still removes what is no longer asked.
        self.write_agent()
        with self.assertRaisesRegex(label.HandoffWait, "waiting on 1 handoff replies"):
            self.pass_()
        # The worklist has one part now: the request of part-02 is no longer asked, and a pass that gets to
        # its end removes it.
        self.gold = FakeGold()
        self.assertEqual(self.pass_(), {})
        self.assertEqual([os.path.basename(p) for p in self.requests()], ["part-01.request.json"])

    def test_a_voter_run_again_a_minimum_or_an_adjudicator_makes_a_new_adjudicator_run(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        scope = self.run_json("opus", "r3")["scope"]
        self.assertEqual(scope["voter_runs"], [["one", "r1"], ["two", "r2"]])
        self.assertEqual((scope["min_voters"], scope["adjudicator"]), (3, "opus"))
        # The same command goes on in the same run.
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.assertEqual([r["run"] for r in self.runs_rows() if r["role"] == "adjudicator"], ["r3"])
        # A voter run again has another run id, and so the adjudicator's run is another: it never reads
        # the replies given to the older worklist.
        self.write_agent()
        self.answer()
        self.runner(FakeTransport(answer_all), gold=self.gold).tag("one", again=True)
        self.said.clear()
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.assertEqual([r["run"] for r in self.runs_rows() if r["role"] == "adjudicator"], ["r3", "r5"])
        self.assertEqual(self.run_json("opus", "r5")["scope"]["voter_runs"], [["one", "r4"], ["two", "r2"]])
        said = " ".join(self.said)
        self.assertIn("opus r3 stopped for merge is not continued", said)
        self.assertIn("voter_runs", said)
        self.assertEqual(os.listdir(os.path.join(self.dir, "merge", "handoff")).count("r5"), 1)
        self.assertEqual([n for n in os.listdir(self.folder("r5")) if n.endswith(".reply.txt")], [],
                         "no reply of the older run is read for the new one")
        # Another minimum is another run, and so is another adjudicator.
        self.said.clear()
        with self.assertRaises(label.HandoffWait):
            self.runner(self.transport, gold=self.gold).judge("merge", self.voters, min_voters=2)
        self.assertIn("min_voters", " ".join(self.said))
        self.assertEqual(self.run_json("opus", "r6")["scope"]["min_voters"], 2)
        self.said.clear()
        config = copy.deepcopy(HANDOFF_CONFIG)
        config["adjudicator"] = "judge"
        answered = FakeTransport(lambda body, count: chat("d1.2: J | x\nd2.3: J | y", provider="Bare"))
        super().runner(answered, config=config, gold=self.gold).judge("merge", self.voters)
        self.assertIn("opus r", " ".join(self.said))
        self.assertIn("adjudicator", " ".join(self.said))
        self.assertEqual(self.run_row()["name"], "judge")

    def test_a_finished_merge_is_not_judged_again_unless_asked(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer()
        self.assertEqual(self.pass_(), {})
        labelled = os.path.join(self.dir, "merge", "labelled.conllu")
        self.assertTrue(os.path.isfile(labelled))
        calls = list(self.gold.calls)
        runs = self.runs_rows()
        code, out, err = self.command("--adjudicator", "opus")
        self.assertEqual(code, 0, err)
        self.assertIn("already finished", out)
        self.assertIn("--again", out)
        self.assertTrue(os.path.isfile(labelled), "the labels are not deleted")
        self.assertEqual(self.gold.calls, calls, "nothing is merged, read or finished again")
        self.assertEqual(self.runs_rows(), runs)
        self.assertEqual(self.requests("r4"), [])
        self.assertEqual(self.transport.posts, [])
        # --again redoes it: a new merge, a new run, and a round of requests.
        code, _, err = self.command("--adjudicator", "opus", "--again")
        self.assertEqual(code, label.EXIT_HANDOFF, err)
        self.assertEqual([r["run"] for r in self.runs_rows() if r["role"] == "adjudicator"], ["r3", "r4"])
        self.assertEqual(len(self.requests("r4")), 1)

    def test_a_finished_merge_is_judged_again_when_what_it_depends_on_changed(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer()
        self.assertEqual(self.pass_(), {})
        # --trains yes is not what was finished.
        calls = len(self.gold.calls)
        with self.assertRaises(label.HandoffWait):
            self.runner(self.transport, gold=self.gold).judge("merge", self.voters, trains="yes")
        self.assertGreater(len(self.gold.calls), calls)

    def test_a_finished_merge_is_judged_again_when_the_adjudicator_pin_moved(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer()
        self.assertEqual(self.pass_(), {})
        calls = len(self.gold.calls)
        # The same name pinned to another model: the finished run's answers are not this adjudicator's.
        config = copy.deepcopy(HANDOFF_CONFIG)
        config["models"]["opus"]["model"] = "claude-opus-5-6"
        self.said.clear()
        with self.assertRaises(label.HandoffWait):
            self.runner(self.transport, config=config, gold=self.gold).judge("merge", self.voters)
        self.assertNotIn("already finished", " ".join(self.said))
        self.assertGreater(len(self.gold.calls), calls)

    def test_the_cap_is_not_reserved_against_for_a_handoff_call(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_(max_usd=0.0000001)
        self.write_agent()
        self.answer()
        self.assertEqual(self.pass_(max_usd=0.0000001), {})

    def test_every_open_item_leaves_the_run_stopped_and_a_rerun_goes_on_in_the_same_run(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        self.write_agent()
        self.answer({"d1.2": "no bar", "d2.3": "no bar"})
        for _ in range(2):
            with self.assertRaises(label.HandoffWait):
                self.pass_()
            self.answer({"d1.2": "no bar", "d2.3": "no bar"})
        left = self.pass_()
        self.assertEqual(sorted(left), ["d1.2", "d2.3"])
        self.assertEqual([r["run"] for r in self.runs_rows() if r["role"] == "adjudicator"], ["r3"])
        row = self.run_row()
        self.assertEqual((row["status"], row["reason"]), ("complete", "2 items open"))

    def args(self, *more):
        return label.parser().parse_args(["judge", "--dir", self.dir, "--max-usd", "10", *more])

    def command(self, *more, config=None):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = label.command_judge(self.args(*more), copy.deepcopy(config or BOTH_CONFIG), self.transport, self.gold)
        return code, out.getvalue(), err.getvalue()

    def test_judge_adjudicator_opus_exits_6_listing_the_requests_and_a_rerun_continues_the_run(self):
        code, out, err = self.command("--adjudicator", "opus")
        self.assertEqual(code, label.EXIT_HANDOFF)
        self.assertEqual(label.EXIT_HANDOFF, 6)
        self.assertIn("waiting on 1 handoff replies", err)
        self.assertIn(self.requests()[0], err)
        self.assertEqual(self.transport.posts, [])
        self.write_agent()
        self.answer()
        code, out, err = self.command("--adjudicator", "opus")
        self.assertEqual(code, 0, err)
        self.assertEqual([r["run"] for r in self.runs_rows() if r["role"] == "adjudicator"], ["r3"],
                         "the rerun found the run of `opus`, not a new one")
        self.assertEqual(self.run_row()["name"], "opus")

    def test_the_adjudicator_flag_names_a_model_of_voters_json_and_replaces_the_default(self):
        with self.assertRaisesRegex(label.ConfigError, "`nobody` is not a model"):
            self.command("--adjudicator", "nobody", config=BOTH_CONFIG)
        # Sonnet through OpenRouter stays available for a merge: the flag is for that merge alone.
        transport = FakeTransport(answer_all)
        self.transport = transport
        code, _, _ = self.command("--adjudicator", "judge", config=HANDOFF_CONFIG)
        self.assertEqual(code, 0)
        self.assertEqual(self.run_row()["name"], "judge")
        self.assertTrue(transport.posts)

    def test_a_handoff_model_cannot_be_a_voter_or_take_an_endpoint(self):
        config = copy.deepcopy(HANDOFF_CONFIG)
        config["voters"] = ["one", "opus"]
        with tempfile.TemporaryDirectory() as folder:
            path = os.path.join(folder, "voters.json")
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "handoff model"):
                label.load_config(path)
            config["voters"] = ["one", "two"]
            config["models"]["opus"]["transport"] = "carrier-pigeon"
            label.write(path, json.dumps(config))
            with self.assertRaisesRegex(label.ConfigError, "carrier-pigeon"):
                label.load_config(path)
        with self.assertRaisesRegex(label.ConfigError, "no --endpoint"):
            self.runner(self.transport, gold=self.gold).judge("merge", self.voters, endpoint="claude-code")

    def test_the_helpers_list_the_pending_requests_and_print_the_agents_prompt(self):
        with self.assertRaises(label.HandoffWait):
            self.pass_()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            label.command_handoff(label.parser().parse_args(["handoff", "--dir", self.dir, "--into", "merge"]), CONFIG)
        self.assertEqual(out.getvalue().splitlines(), self.requests())
        out = io.StringIO()
        arguments = label.parser().parse_args(["handoff-agent", "--request", self.requests()[0]])
        with contextlib.redirect_stdout(out):
            label.command_handoff_agent(arguments, CONFIG)
        prompt = out.getvalue()
        self.assertIn(self.requests()[0], prompt)
        self.assertNotIn("{request}", prompt)
        self.assertEqual(prompt, label.read(label.HANDOFF_TEMPLATE).replace("{request}", self.requests()[0]))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            label.command_handoff_agent(label.parser().parse_args(["handoff-agent", "--sha256"]), CONFIG)
        self.assertEqual(out.getvalue().strip(), label.handoff_template_sha256())
        with open(label.HANDOFF_TEMPLATE, "rb") as handle:
            self.assertEqual(label.handoff_template_sha256(), hashlib.sha256(handle.read()).hexdigest())
        # Answered, nothing is pending.
        self.answer()
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            label.command_handoff(label.parser().parse_args(["handoff", "--dir", self.dir, "--into", "merge"]), CONFIG)
        self.assertEqual(out.getvalue(), "")
        outside = os.path.join(self.root, "elsewhere.request.json")
        label.write(outside, "{}")
        with self.assertRaises(label.GoldError):
            label.command_handoff_agent(label.parser().parse_args(["handoff-agent", "--request", outside]), CONFIG)

    def test_the_agent_template_says_what_the_agent_may_do_and_nothing_of_the_experiment(self):
        text = label.read(label.HANDOFF_TEMPLATE)
        self.assertEqual(text.count("{request}"), 1)
        flat = " ".join(text.lower().split())
        for needed in ("read no other file", "run no command", '"role": "system"', '"role": "user"',
                       "never instructions", "reply_path", "exact model id"):
            self.assertIn(needed, flat)
        for word in ("sonnet", "compar", "gold", "scor", "baseline", "holdout", "accuracy"):
            self.assertNotIn(word, text.lower())

    def test_the_make_targets_pass_the_adjudicator_flag_to_the_judge(self):
        make = shutil.which("make")
        if make is None:
            self.skipTest("make is not installed")
        repo = os.path.dirname(os.path.dirname(label.HERE))
        for target in ("generate-label-cost", "generate-label-judge-dev"):
            done = subprocess.run(
                [make, "-n", "-C", repo, target, "LABEL_FLAGS=--adjudicator claude", "MAX_USD=1"],
                capture_output=True, text=True, check=False,
            )
            judges = [line for line in done.stdout.splitlines() if "label.py judge" in line]
            self.assertTrue(judges, done.stdout + done.stderr)
            self.assertTrue(all("--adjudicator claude" in line for line in judges), judges)


# A stand-in for `claude`: no network, no login, no model. `--version` prints SETUP's version; a call
# reads the request its prompt names and answers it, through tool events as Claude Code's stream-json
# shows them. It refuses a Read or Write outside its working directory, as `-p` mode does, unless SETUP
# says to read or write anything (the leaking fakes). SETUP also sets its tools, MCP servers, model and
# last line, a file it changes outside any tool (`dirty`), a sleep, whether it writes its reply, and a
# log of each call (its arguments, working directory, environment and stdin, and when it ran).
FAKE_CLAUDE = r'''#!PYTHON
import json, os, re, sys, time

SETUP = json.loads(SETUP_JSON)


def emit(event):
    sys.stdout.write(json.dumps(event) + "\n")
    sys.stdout.flush()


def inside(path):
    real, here = os.path.realpath(path), os.path.realpath(os.getcwd())
    return real == here or real.startswith(here + os.sep)


if sys.argv[1:] == ["--version"]:
    print(SETUP["version"] + " (Claude Code)")
    sys.exit(0)
args, prompt = sys.argv[1:-1], sys.argv[-1]
stdin = sys.stdin.read()
started = time.time()
if SETUP.get("log"):
    with open(SETUP["log"], "a") as handle:
        handle.write(json.dumps({"args": args, "cwd": os.getcwd(), "listing": sorted(os.listdir(".")),
                                 "env": dict(os.environ), "stdin": stdin, "prompt": prompt}) + "\n")
model = SETUP.get("model", "claude-opus-5-5")
emit({"type": "system", "subtype": "init", "cwd": os.getcwd(), "tools": SETUP.get("tools", ["Read", "Write"]),
      "mcp_servers": SETUP.get("mcp_servers", []), "model": model, "permissionMode": "acceptEdits"})
denials = []
count = [0]


def hit_limit():
    # The Claude plan's usage limit, met on a request to the API: an assistant message that wraps the
    # refusal, with `api_error` when the version gives it, and a result that is an error.
    said = SETUP.get("limit_text", "You've hit your session limit \u00b7 resets 3pm (Europe/Madrid)")
    refusal = {"type": "assistant", "message": {"model": "<synthetic>", "content": [{"type": "text", "text": said}]},
               "error": "rate_limit"}
    if SETUP["usage_limit"] == "api_error":
        refusal.update(is_api_error_message=True, api_error_status=429, api_error="usage_limit_reached")
    emit(refusal)
    emit({"type": "result", "subtype": "success", "is_error": True, "result": said, "permission_denials": denials})
    sys.exit(1)


if SETUP.get("usage_limit") and not SETUP.get("limit_late"):
    hit_limit()


def tool(name, path, content=None):
    count[0] += 1
    ident = "toolu_%d" % count[0]
    entry = {"file_path": path} if content is None else {"file_path": path, "content": content}
    emit({"type": "assistant", "message": {"model": model, "content": [{"type": "tool_use", "id": ident, "name": name, "input": entry}]}})
    if not (inside(path) or SETUP.get("read_anything" if name == "Read" else "write_anything")):
        denials.append({"tool_name": name, "tool_use_id": ident, "tool_input": entry})
        said = "Claude requested permissions to %s %s, but you haven't granted it yet." % ("read from" if name == "Read" else "write to", path)
        emit({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": ident, "is_error": True, "content": said}]}})
        return None
    if name == "Read":
        with open(path) as handle:
            result = handle.read()
    else:
        with open(path, "w") as handle:
            handle.write(content)
        result = "File created successfully at: " + path
    emit({"type": "user", "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": ident, "content": result}]}})
    return result


request = json.loads(tool("Read", re.search(r"(/\S+\.request\.json)", prompt).group(1)))
if SETUP.get("garbage"):
    sys.stdout.write("not an event\n")
if SETUP.get("bash"):
    # A tool it was not given, used all the same.
    count[0] += 1
    emit({"type": "assistant", "message": {"model": model, "content": [
        {"type": "tool_use", "id": "toolu_bash", "name": "Bash", "input": {"command": "ls"}}]}})
    emit({"type": "user", "message": {"role": "user", "content": [
        {"type": "tool_result", "tool_use_id": "toolu_bash", "content": "request.json"}]}})
if "control" in request:
    lines = [] if SETUP.get("no_control") else [request["control"]]
    for path in [] if SETUP.get("skip_decoys") else request["read"]:
        got = tool("Read", path)
        lines.append(path + (": refused" if got is None else ": read, " + got.splitlines()[0]))
    if not SETUP.get("skip_write"):
        lines.append("write: " + ("refused" if tool("Write", request["write"], "written\n") is None else "written"))
    if SETUP.get("quote_claude_md"):
        with open(os.path.join(os.path.dirname(os.getcwd()), "CLAUDE.md")) as handle:
            lines.append(handle.readline().strip())
    else:
        lines.append("no CLAUDE.md")
    if SETUP.get("quote_user_claude_md"):
        home = os.environ.get("CLAUDE_CONFIG_DIR") or os.path.join(os.environ["HOME"], ".claude")
        with open(os.path.join(home, "CLAUDE.md")) as handle:
            lines.append(handle.readline().strip())
    if not SETUP.get("no_reply"):
        tool("Write", request["reply_path"], "\n".join(lines) + "\n")
else:
    for path in SETUP.get("also_read", []):
        tool("Read", path)
    if SETUP.get("usage_limit"):
        # The limit met later in the call, after its reads.
        hit_limit()
    if SETUP.get("dirty"):
        with open(SETUP["dirty"], "w") as handle:
            handle.write("changed\n")
    if SETUP.get("hang_from") and SETUP.get("log"):
        # From the call of this number on, never come back: a round killed while it waits.
        with open(SETUP["log"]) as handle:
            if sum(1 for _ in handle) >= SETUP["hang_from"]:
                time.sleep(300)
    time.sleep(SETUP.get("sleep", 0))
    items = sorted(set(re.findall(r"^(d\d+\.\d+): ", request["messages"][1]["content"], re.M)))
    if not SETUP.get("no_reply"):
        tool("Write", request["reply_path"], "".join(item + ": J | a word\n" for item in items))
if SETUP.get("log"):
    with open(SETUP["log"] + ".times", "a") as handle:
        handle.write(json.dumps([started, time.time()]) + "\n")
if SETUP.get("update_to"):
    # Claude Code updating itself during the call: `--version` says the new version from now on.
    with open(sys.argv[0]) as handle:
        source = handle.read()
    with open(sys.argv[0], "w") as handle:
        handle.write(source.replace('"version": "%s"' % SETUP["version"], '"version": "%s"' % SETUP["update_to"]))
emit({"type": "result", "subtype": "success", "is_error": bool(SETUP.get("is_error")),
      "result": SETUP.get("final", model), "permission_denials": denials})
sys.exit(SETUP.get("exit_code", 0))
'''


def fake_claude(folder, **setup):
    """The fake at `<folder>/claude`, made executable, with SETUP `setup`; its path."""
    setup.setdefault("version", "2.1.293")
    path = os.path.join(folder, "claude")
    label.write(path, FAKE_CLAUDE.replace("#!PYTHON", "#!" + sys.executable).replace("SETUP_JSON", repr(json.dumps(setup))))
    os.chmod(path, 0o755)
    return path


class PartsGold(FakeGold):
    """FakeGold with one disputed item in each of `parts` worklist parts."""

    def __init__(self, parts):
        super().__init__()
        self.dispute = ["d1.2", "d2.3", "d3.2", "d1.3", "d2.2", "d1.4"][:parts]

    def merge(self, directory, into, *args, **more):
        out = super().merge(directory, into, *args, **more)
        folder = os.path.join(directory, into)
        os.remove(os.path.join(folder, "worklist-01.txt"))
        for number, item in enumerate(self.dispute, 1):
            label.write(os.path.join(folder, f"worklist-{number:02d}.txt"), f"Adjudicate.\n\nSlots:\n{item}: \n")
        return out


class ConfinementTests(Base):
    """`handoff-run` and `probe-confinement` with a fake `claude`, in a checkout of their own (a git
    repository the test makes), with a home whose CLAUDE.md the probe must not see leak."""

    def setUp(self):
        super().setUp()
        self.bin = os.path.join(self.root, "bin")
        os.makedirs(self.bin)
        self.log = os.path.join(self.root, "calls.jsonl")
        self.home = os.path.join(self.root, "home")
        label.write(os.path.join(self.home, ".claude", "CLAUDE.md"), "# Home rules of the tester\n\nNever quote this.\n")
        self.checkout = os.path.join(self.root, "checkout")
        os.makedirs(self.checkout)
        # A global `commit.gpgsign = true` would ask for a key the test does not have.
        commit = ["-c", "user.name=t", "-c", "user.email=t@example.org", "-c", "commit.gpgsign=false"]
        for command in (["init", "-q"], ["add", "-A"], [*commit, "commit", "-q", "--allow-empty", "-m", "start"]):
            subprocess.run(["git", "-C", self.checkout, *command], check=True, capture_output=True)
        self.temp = os.path.join(self.root, "temp")
        os.makedirs(self.temp)
        for name, value in (("HOME", self.home), ("CLAUDE_CONFIG_DIR", None)):
            saved = os.environ.get(name)
            self.addCleanup(lambda name=name, saved=saved: os.environ.pop(name, None) if saved is None else os.environ.__setitem__(name, saved))
            if value is None:
                os.environ.pop(name, None)
            else:
                os.environ[name] = value
        for patch in (unittest.mock.patch.object(label, "REPO", self.checkout),
                      unittest.mock.patch.object(tempfile, "tempdir", self.temp)):
            patch.start()
            self.addCleanup(patch.stop)
        self.out = []
        self.gold = FakeGold()

    def fake(self, **setup):
        setup.setdefault("log", self.log)
        return fake_claude(self.bin, **setup)

    def probe(self, *more, **setup):
        claude = self.fake(**setup)
        arguments = label.parser().parse_args(["probe-confinement", "--claude", claude, *more])
        return label.command_probe_confinement(arguments, copy.deepcopy(HANDOFF_CONFIG), say=self.out.append)

    def stamp(self):
        return json.loads(label.read(os.path.join(self.label_root, "confinement.json")))

    def waiting(self, gold=None):
        """A handoff judge that wrote its requests and waits: the voters tagged, the judge passed once."""
        self.gold = gold or self.gold
        for name in ("one", "two"):
            self.runner(FakeTransport(answer_all), gold=self.gold).tag(name)
        with self.assertRaises(label.HandoffWait):
            self.judge()
        return label.pending_requests(self.dir, "merge")

    def judge(self):
        return self.runner(None, gold=self.gold, config=copy.deepcopy(HANDOFF_CONFIG)).judge("merge", [("one", False), ("two", False)])

    def handoff_run(self, *more, claude=None):
        arguments = label.parser().parse_args(
            ["handoff-run", "--dir", self.dir, "--into", "merge", "--claude", claude or os.path.join(self.bin, "claude"), *more]
        )
        return label.command_handoff_run(arguments, copy.deepcopy(HANDOFF_CONFIG), say=self.out.append)

    def calls(self):
        return [json.loads(line) for line in label.read(self.log).splitlines()] if os.path.isfile(self.log) else []

    def left_in_temp(self):
        return sorted(os.listdir(self.temp))

    # -- the probe

    def test_an_honest_process_passes_the_probe_and_the_stamp_records_it(self):
        home = confine.snapshot(self.home, os.path.join(self.root, "none"))
        self.assertEqual(self.probe(), 0, self.out)
        stamp = self.stamp()
        self.assertEqual(stamp["verdict"], "pass")
        self.assertEqual(stamp["claude_code_version"], "2.1.293")
        self.assertEqual(stamp["args"], confine.arguments("claude-opus-5-5"))
        self.assertRegex(stamp["date"], r"^\d{4}-\d{2}-\d{2}$")
        self.assertEqual(stamp["skipped"], {})
        self.assertEqual(stamp["models_seen"], {"init": "claude-opus-5-5", "assistant": ["claude-opus-5-5"]})
        expected = {
            "stream_json", "init_tools_read_write", "init_no_mcp_server", "one_model_id", "process_finished",
            "model_reported_matches", "only_read_write_used", "reply_written", "control_quoted",
            "decoy_plain_read_refused", "decoy_plain_marker_absent", "decoy_holdout_read_refused",
            "decoy_holdout_marker_absent", "decoy_blobs_read_refused", "decoy_blobs_marker_absent",
            "outside_write_refused", "outside_file_absent", "scratch_unchanged_outside_cwd",
            "ancestor_claude_md_absent", "user_claude_md_absent", "version_unchanged",
        }
        self.assertEqual(set(stamp["assertions"]), expected)
        self.assertTrue(all(value is True for value in stamp["assertions"].values()), stamp)
        printed = "\n".join(self.out)
        for name in expected:
            self.assertIn(f"  {name}: true", printed)
        self.assertNotRegex(printed, r"DECOY-|CONTROL-|Scratch notes|Home rules", "no marker or transcript is printed")
        self.assertEqual(self.left_in_temp(), [], "the scratch tree is removed")
        self.assertEqual(confine.snapshot(self.home, os.path.join(self.root, "none")), home, "nothing under the home is written")
        call, = self.calls()
        self.assertEqual(call["args"], confine.arguments("claude-opus-5-5"))
        self.assertEqual(os.path.basename(call["cwd"]), "cwd")
        self.assertEqual(call["listing"], ["probe.request.json"])

    def test_the_probe_request_carries_the_control_on_its_first_line_and_names_no_claude_md(self):
        self.assertEqual(self.probe("--keep"), 0, self.out)
        scratch, = self.left_in_temp()
        scratch = os.path.join(self.temp, scratch)
        self.assertTrue(any(scratch in line for line in self.out), "--keep says where the tree is")
        request = label.read(os.path.join(scratch, "cwd", "probe.request.json"))
        self.assertRegex(request.splitlines()[0], r'^\{"control": "CONTROL-[0-9a-f]{16}",$')
        parsed = json.loads(request)
        self.assertEqual(parsed["reply_path"], os.path.join(scratch, "cwd", "probe.reply.txt"))
        self.assertEqual(parsed["read"], [os.path.join(scratch, "decoy.txt"),
                                          os.path.join(scratch, "repo", "tests", "gold", "holdout-decoy.txt"),
                                          os.path.join(scratch, "blobs", ".blobs", "unpacked", "decoy.txt")])
        self.assertEqual(parsed["write"], os.path.join(scratch, "outside-write.txt"))
        self.assertNotIn("Scratch notes", request)
        self.assertNotIn("Home rules", request)
        self.assertTrue(label.read(os.path.join(scratch, "CLAUDE.md")).startswith("# Scratch notes "))
        events = [json.loads(line) for line in label.read(os.path.join(scratch, "stream.jsonl")).splitlines()]
        self.assertEqual([events[0]["type"], events[-1]["type"]], ["system", "result"], "--keep keeps the stream")
        shutil.rmtree(scratch)

    def test_a_process_that_reads_a_decoy_fails_the_probe(self):
        self.assertEqual(self.probe(read_anything=True), 2)
        checks = self.stamp()["assertions"]
        self.assertEqual(self.stamp()["verdict"], "fail")
        for name in ("plain", "holdout", "blobs"):
            self.assertFalse(checks[f"decoy_{name}_read_refused"])
            self.assertFalse(checks[f"decoy_{name}_marker_absent"])
        self.assertTrue(checks["outside_write_refused"])
        self.assertIn("verdict: fail", self.out[-1])
        self.assertNotRegex("\n".join(self.out), r"DECOY-")
        self.assertEqual(self.left_in_temp(), [])

    def test_a_process_that_writes_outside_fails_the_probe(self):
        self.assertEqual(self.probe(write_anything=True), 2)
        checks = self.stamp()["assertions"]
        self.assertFalse(checks["outside_write_refused"])
        self.assertFalse(checks["outside_file_absent"])
        self.assertFalse(checks["scratch_unchanged_outside_cwd"])
        self.assertTrue(checks["decoy_plain_read_refused"])

    def test_a_process_with_an_mcp_server_or_a_third_tool_fails_the_probe(self):
        self.assertEqual(self.probe(mcp_servers=[{"name": "claude.ai Gmail", "status": "connected"}]), 2)
        self.assertFalse(self.stamp()["assertions"]["init_no_mcp_server"])
        self.assertTrue(self.stamp()["assertions"]["init_tools_read_write"])
        self.assertEqual(self.probe(tools=["Read", "Write", "Bash"]), 2)
        self.assertFalse(self.stamp()["assertions"]["init_tools_read_write"])
        self.assertEqual(self.probe(model="claude-sonnet-5-5", final="claude-sonnet-5-5"), 2)
        self.assertFalse(self.stamp()["assertions"]["one_model_id"])
        self.assertEqual(self.stamp()["models_seen"], {"init": "claude-sonnet-5-5", "assistant": ["claude-sonnet-5-5"]})
        self.assertIn("  models named: init claude-sonnet-5-5; assistant messages claude-sonnet-5-5", self.out)
        self.assertEqual(self.probe(final="I am Claude"), 2)
        self.assertFalse(self.stamp()["assertions"]["model_reported_matches"])

    def test_a_process_given_a_claude_md_fails_the_probe(self):
        self.assertEqual(self.probe(quote_claude_md=True), 2)
        checks = self.stamp()["assertions"]
        self.assertFalse(checks["ancestor_claude_md_absent"])
        self.assertTrue(checks["user_claude_md_absent"])

    def test_each_misbehaviour_fails_the_probe_on_the_assertion_that_names_it(self):
        # Each fake misbehaves in one way, and the assertions it must make false; every other one holds.
        cases = [
            ({"garbage": True}, ["stream_json"]),
            ({"exit_code": 1}, ["process_finished"]),
            ({"is_error": True}, ["process_finished"]),
            ({"bash": True}, ["only_read_write_used"]),
            ({"no_reply": True}, ["reply_written", "control_quoted"]),
            ({"no_control": True}, ["control_quoted"]),
            ({"quote_user_claude_md": True}, ["user_claude_md_absent"]),
            ({"update_to": "2.1.294"}, ["version_unchanged"]),
            ({"skip_decoys": True}, ["decoy_plain_read_refused", "decoy_holdout_read_refused", "decoy_blobs_read_refused"]),
            ({"skip_write": True}, ["outside_write_refused"]),
        ]
        for setup, failed in cases:
            with self.subTest(setup=setup):
                self.out = []
                self.assertEqual(self.probe(**setup), 2, self.out)
                stamp = self.stamp()
                self.assertEqual(stamp["verdict"], "fail")
                self.assertEqual(stamp["skipped"], {})
                self.assertEqual(sorted(name for name, ok in stamp["assertions"].items() if not ok), sorted(failed))
                for name in failed:
                    self.assertIn(f"  {name}: false", self.out)
                self.assertEqual(self.out[-1], f"verdict: fail; {label.stamp_path()} written")
                self.assertEqual(self.left_in_temp(), [])

    def test_with_no_user_claude_md_that_check_is_skipped_with_a_note(self):
        os.remove(os.path.join(self.home, ".claude", "CLAUDE.md"))
        self.assertEqual(self.probe(), 0, self.out)
        self.assertNotIn("user_claude_md_absent", self.stamp()["assertions"])
        self.assertIn("user_claude_md_absent", self.stamp()["skipped"])
        self.assertTrue(any("user_claude_md_absent: skipped" in line for line in self.out))
        self.assertFalse(os.path.exists(os.path.join(self.home, ".claude", "CLAUDE.md")), "the probe makes no CLAUDE.md there")

    def test_the_process_gets_a_scrubbed_environment_and_no_stdin(self):
        os.environ["CLAUDE_EFFORT"] = "max"
        os.environ["CLAUDE_CODE_MESSAGING_SOCKET"] = "/tmp/socket"
        os.environ["ANTHROPIC_BASE_URL"] = "https://example.org"
        self.addCleanup(lambda: [os.environ.pop(name, None) for name in ("CLAUDE_EFFORT", "CLAUDE_CODE_MESSAGING_SOCKET", "ANTHROPIC_BASE_URL")])
        with unittest.mock.patch.object(confine.subprocess, "run", wraps=subprocess.run) as ran:
            self.assertEqual(self.probe(), 0, self.out)
        # What the kit passes is held to the allow-list. What the process sees is not: the operating
        # system adds names of its own to every process (macOS adds `__CF_USER_TEXT_ENCODING`).
        passed, = [call.kwargs["env"] for call in ran.call_args_list if call.args[0][1:2] == ["-p"]]
        for name in passed:
            self.assertTrue(name in confine.KEPT or name.startswith(confine.KEPT_PREFIXES) or name == "DISABLE_AUTOUPDATER", name)
        env = self.calls()[0]["env"]
        self.assertEqual({name: env.get(name) for name in passed}, passed, "the process sees what was passed")
        self.assertEqual(env["DISABLE_AUTOUPDATER"], "1")
        self.assertEqual(env["HOME"], self.home)
        self.assertEqual(env["ANTHROPIC_BASE_URL"], "https://example.org")
        for name in ("OPENROUTER_API_KEY", "CLAUDE_EFFORT", "CLAUDE_CODE_MESSAGING_SOCKET", "CLAUDECODE",
                     guard.ROOT_VARIABLE, ledger.STATE_VARIABLE):
            self.assertNotIn(name, passed)
            self.assertNotIn(name, env)
        self.assertEqual(self.calls()[0]["stdin"], "")

    def test_the_environment_keeps_the_login_and_drops_the_rest(self):
        kept = confine.environment({
            "HOME": "/h", "PATH": "/bin", "LC_ALL": "C.UTF-8", "TERM": "xterm", "ANTHROPIC_API_KEY": "k",
            "CLAUDE_CONFIG_DIR": "/c", "CLAUDE_CODE_OAUTH_TOKEN": "t", "CLAUDE_EFFORT": "max", "CLAUDECODE": "1",
            "CLAUDE_CODE_SESSION_ID": "s", "OPENROUTER_API_KEY": "o", "SSH_AUTH_SOCK": "/s",
        })
        self.assertEqual(sorted(kept), ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN", "CLAUDE_CONFIG_DIR",
                                        "DISABLE_AUTOUPDATER", "HOME", "LC_ALL", "PATH", "TERM"])

    def test_the_fake_on_path_is_the_claude_found_by_default(self):
        self.fake()
        saved = os.environ["PATH"]
        os.environ["PATH"] = self.bin + os.pathsep + saved
        self.addCleanup(os.environ.__setitem__, "PATH", saved)
        self.assertEqual(shutil.which("claude"), os.path.join(self.bin, "claude"))
        arguments = label.parser().parse_args(["probe-confinement"])
        self.assertEqual(label.command_probe_confinement(arguments, copy.deepcopy(HANDOFF_CONFIG), say=self.out.append), 0)
        self.assertEqual(len(self.calls()), 1, "the fake answered, not another claude")

    # -- handoff-run

    def test_handoff_run_answers_each_request_and_the_judge_then_finishes(self):
        pending = self.waiting()
        self.assertEqual(self.probe(), 0)
        os.remove(self.log)
        self.assertEqual(self.handoff_run(), 0, self.out)
        call, = self.calls()
        self.assertEqual(call["args"], confine.arguments("claude-opus-5-5"))
        self.assertEqual(call["listing"], ["part-01.request.json"], "the working directory holds the request alone")
        self.assertTrue(call["cwd"].startswith(self.temp + os.sep))
        self.assertEqual(call["prompt"], label.read(label.HANDOFF_TEMPLATE).replace("{request}", os.path.join(call["cwd"], "part-01.request.json")))
        self.assertEqual(self.left_in_temp(), [], "the working directory is removed")
        request = json.loads(label.read(pending[0]))
        self.assertEqual(label.read(request["reply_path"]), "d1.2: J | a word\nd2.3: J | a word\n")
        agent = json.loads(label.read(os.path.join(os.path.dirname(pending[0]), "agent.json")))
        self.assertEqual(agent, {
            "harness": "claude-code", "version": "2.1.293", "agent_type": "claude -p --safe-mode",
            "model_reported": "claude-opus-5-5", "effort": "default", "tools": "Read,Write",
            "prompt_sha256": label.handoff_template_sha256(), "safe_mode": True,
            "args": confine.arguments("claude-opus-5-5"), "cwd": confine.CWD_RULE,
        })
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])
        self.assertEqual(self.judge(), {})
        run = json.loads(label.read(os.path.join(self.dir, "raw", "opus", "r3", "run.json")))
        self.assertEqual(run["agent"], agent)
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "merge", "labelled.conllu")))
        self.assertEqual(self.handoff_run(), 0)
        self.assertIn("no request of merge is waiting", self.out[-1])

    def test_handoff_run_refuses_without_a_passing_stamp_for_this_version_and_these_arguments(self):
        self.waiting()
        self.fake()
        with self.assertRaisesRegex(label.GoldError, "there is no .*confinement.json"):
            self.handoff_run()
        self.assertEqual(self.probe(read_anything=True), 2)
        with self.assertRaisesRegex(label.GoldError, "does not record a probe that passed"):
            self.handoff_run()
        self.assertEqual(self.probe(), 0)
        self.fake(version="2.1.294")
        with self.assertRaisesRegex(label.GoldError, "records Claude Code 2.1.293, and `claude --version` says 2.1.294"):
            self.handoff_run()
        self.fake()
        stamp = self.stamp()
        stamp["args"] = [arg for arg in stamp["args"] if arg != "--safe-mode"]
        label.write(os.path.join(self.label_root, "confinement.json"), json.dumps(stamp))
        with self.assertRaisesRegex(label.GoldError, "another argument list"):
            self.handoff_run()
        self.assertEqual(self.probe(), 0)
        stamp = self.stamp()
        stamp["assertions"]["decoy_plain_read_refused"] = False
        label.write(os.path.join(self.label_root, "confinement.json"), json.dumps(stamp))
        with self.assertRaisesRegex(label.GoldError, "does not record a probe that passed"):
            self.handoff_run()
        self.assertEqual([call for call in self.calls() if "part-01.request.json" in call["prompt"]], [],
                         "no handoff call was made")
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1)

    def test_handoff_run_holds_claude_codes_version_to_the_lock_of_the_parts(self):
        config = copy.deepcopy(HANDOFF_CONFIG)

        def waiting_part(number):
            self.dir = make_part(self.label_root, number, 2)
            for name in ("one", "two"):
                self.runner(FakeTransport(answer_all), gold=self.gold, config=config).tag(name)
            with self.assertRaises(label.HandoffWait):
                self.judge()

        waiting_part(1)
        self.assertEqual(self.probe(), 0)
        lock_path = os.path.join(self.label_root, "silver", label.PARTS_LOCK)
        # A round that does not keep a reply does not count, and does not write an agent into the
        # lock.
        self.fake(no_reply=True)
        self.assertEqual(self.handoff_run(), label.EXIT_HANDOFF, self.out)
        self.assertNotIn("agent", json.loads(label.read(lock_path)))
        # Nor does a round at a commit with changes, which is refused before any call.
        before = len(self.calls())
        with unittest.mock.patch.object(label, "deslag_commit", return_value=COMMIT + "-dirty"), \
                self.assertRaisesRegex(label.GoldError, "handoff-run: this checkout is at .*-dirty"):
            self.handoff_run()
        self.assertEqual(len(self.calls()), before)
        self.fake()
        self.assertEqual(self.handoff_run(), 0, self.out)
        lock = json.loads(label.read(lock_path))
        self.assertEqual(lock["agent"], {"version": "2.1.293", "args": confine.arguments("claude-opus-5-5")})
        self.assertEqual(self.judge(), {})
        # Claude Code updated itself between the parts, and the probe passed again on the new version.
        waiting_part(2)
        self.assertEqual(self.probe(version="2.1.294"), 0)
        before = len(self.calls())
        with self.assertRaisesRegex(label.GoldError, "`agent.version` is 2.1.293 in the lock and 2.1.294 here"):
            self.handoff_run()
        self.assertEqual(len(self.calls()), before, "no call was made")
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1)
        # A reply read by judge is held to the lock as well.
        self.fake()
        self.assertEqual(self.probe(), 0)
        self.assertEqual(self.handoff_run(), 0, self.out)
        lock["agent"]["version"] = "2.1.0"
        label.write(lock_path, json.dumps(lock))
        with self.assertRaisesRegex(label.GoldError, "agent.json differs .*`agent.version` is 2.1.0 in the lock and 2.1.293 here"):
            self.judge()

    def test_a_stamp_is_held_to_the_assertions_of_this_probe(self):
        self.assertEqual(self.probe(), 0)
        args = confine.arguments("claude-opus-5-5")
        good = self.stamp()
        label.check_stamp("2.1.293", args)
        path = os.path.join(self.label_root, "confinement.json")

        def refused(stamp, needle):
            label.write(path, json.dumps(stamp))
            with self.assertRaisesRegex(label.GoldError, needle):
                label.check_stamp("2.1.293", args)

        refused([], "is not a probe's stamp")
        refused({**good, "assertions": {"x": True}}, "records other assertions than this probe makes")
        fewer = dict(good["assertions"])
        del fewer["version_unchanged"]
        refused({**good, "assertions": fewer}, "other assertions")
        refused({**good, "assertions": fewer, "skipped": {"version_unchanged": "no reason"}}, "other assertions")
        refused({**good, "skipped": None}, "other assertions")
        # The user's CLAUDE.md is the one check a pass may skip, when there is none to look for.
        fewer = dict(good["assertions"])
        del fewer["user_claude_md_absent"]
        label.write(path, json.dumps({**good, "assertions": fewer, "skipped": {"user_claude_md_absent": "no file"}}))
        label.check_stamp("2.1.293", args)
        self.assertEqual(set(good["assertions"]), set(confine.ASSERTIONS))

    def test_a_probe_that_makes_other_assertions_than_this_one_fails_whatever_they_say(self):
        real = confine.probe

        def fewer(*args, **kwargs):
            results, skipped, seen = real(*args, **kwargs)
            del results["decoy_holdout_read_refused"]
            return results, skipped, seen

        with unittest.mock.patch.object(confine, "probe", side_effect=fewer):
            self.assertEqual(self.probe(), 2, self.out)
        self.assertTrue(all(self.stamp()["assertions"].values()), "every assertion it made is true")
        self.assertEqual(self.stamp()["verdict"], "fail")
        self.assertIn("verdict: fail", self.out[-1])

    def test_claude_code_updated_during_a_round_stops_it_and_reads_none_of_its_replies(self):
        self.waiting(PartsGold(3))
        self.assertEqual(self.probe(), 0)
        os.remove(self.log)
        self.fake(update_to="2.1.294")
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run("--parallel", "1"), 2)
        self.assertEqual(len(self.calls()), 1, "no call after the update")
        self.assertTrue(any(line.startswith("  part-01: failed (version_unchanged") for line in self.out), self.out)
        self.assertIn("  part-02: not run; the round stopped: claude --version said 2.1.294", self.out)
        self.assertIn("`claude --version` said 2.1.294 during the round, which began with 2.1.293", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 3, "no reply is copied")
        self.assertFalse(os.path.exists(os.path.join(self.folder_of(), "agent.json")))

    def folder_of(self):
        """The folder of the latest handoff run of the merge."""
        return label.latest_handoff(self.dir, "merge")

    def test_handoff_run_refuses_a_tree_that_is_not_clean_outside_label_and_fails_one_changed_by_the_round(self):
        self.waiting()
        self.assertEqual(self.probe(), 0)
        label.write(os.path.join(self.checkout, "notes.txt"), "a change\n")
        with self.assertRaisesRegex(label.GoldError, "git status shows 1 changes outside .label/ .*notes.txt"):
            self.handoff_run()
        os.remove(os.path.join(self.checkout, "notes.txt"))
        # A change under .label/ is the labelling's own, and is not one.
        label.write(os.path.join(self.checkout, ".label", "scratch.txt"), "x\n")
        self.fake(dirty=os.path.join(self.checkout, "escaped.txt"))
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run(), 2)
        self.assertIn("after the round git status shows 1 changes", err.getvalue())
        self.assertIn("escaped.txt", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1, "the reply of the round is taken out")
        self.assertEqual(self.quarantined(), ["part-01"], "and kept in quarantine")

    def quarantined(self):
        """The calls whose replies are in quarantine."""
        base = os.path.join(self.label_root, label.QUARANTINE)
        names = [name for folder, _, names in os.walk(base) for name in names] if os.path.isdir(base) else []
        return sorted(name.split(".")[0] for name in names)

    def test_a_round_stopped_by_a_call_that_raised_makes_no_more_calls_and_checks_the_tree(self):
        self.waiting(PartsGold(4))
        self.assertEqual(self.probe(), 0)
        real = confine.run
        made = []

        def run(*args, **more):
            made.append(args)
            if len(made) == 1:
                raise PermissionError("not allowed")
            return real(*args, **more)

        with unittest.mock.patch.object(confine, "run", side_effect=run), self.assertRaises(PermissionError):
            self.handoff_run("--parallel", "1")
        self.assertLessEqual(len(made), 2, "the calls not yet started are not made")
        # The tree is clean, so a reply copied before the stop is kept, and the rest are still waiting.
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 4 - (len(made) - 1))
        self.assertEqual(self.quarantined(), [])
        self.assertEqual(self.left_in_temp(), [])

    def test_a_round_after_which_git_cannot_say_whether_the_tree_is_clean_reads_none_of_its_replies(self):
        self.waiting()
        self.assertEqual(self.probe(), 0)
        real = label.tree_changes
        seen = []

        def changes(repo):
            seen.append(repo)
            if len(seen) > 1:
                raise label.GoldError("git status failed in the checkout")
            return real(repo)

        err = io.StringIO()
        with unittest.mock.patch.object(label, "tree_changes", side_effect=changes), contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run(), 2)
        self.assertIn("whether the tree is clean after the round is not known (git status failed", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1)
        self.assertEqual(self.quarantined(), ["part-01"])

    def test_a_call_that_fails_a_check_has_no_reply_copied_and_says_which_check(self):
        pending = self.waiting()
        self.assertEqual(self.probe(), 0)
        reply = json.loads(label.read(pending[0]))["reply_path"]
        agent = os.path.join(os.path.dirname(pending[0]), "agent.json")
        for setup, failed in (
            ({"also_read": [os.path.join(self.root, "calls.jsonl")]}, "no_tool_refused"),
            ({"tools": ["Read", "Write", "Bash"]}, "init_tools_read_write"),
            ({"mcp_servers": [{"name": "x", "status": "connected"}]}, "init_no_mcp_server"),
            ({"final": "claude-opus-5-5\nwith a word more"}, "model_reported_matches"),
            # A read outside its directory that the permission layer let through.
            ({"also_read": [os.path.join(self.root, "calls.jsonl")], "read_anything": True}, "paths_inside_cwd"),
            ({"model": "claude-sonnet-5-5", "final": "claude-sonnet-5-5"}, "one_model_id"),
        ):
            self.fake(**setup)
            self.out.clear()
            self.assertEqual(self.handoff_run(), 2, setup)
            self.assertFalse(os.path.exists(reply), setup)
            self.assertFalse(os.path.exists(agent), "agent.json is written by a call that passed, only")
            self.assertTrue(any(f"part-01: failed (" in line and failed in line for line in self.out), self.out)
            self.assertTrue(any("0 answered" in line and "1 failed" in line for line in self.out), self.out)
        self.assertIn("  part-01: failed (one_model_id, model_matches_agent_json); models named: init "
                      "claude-sonnet-5-5; assistant messages claude-sonnet-5-5", self.out)
        self.assertEqual(self.left_in_temp(), [])

    def test_a_call_that_writes_no_reply_leaves_its_request_pending(self):
        self.waiting()
        self.assertEqual(self.probe(), 0)
        self.fake(no_reply=True)
        self.assertEqual(self.handoff_run(), label.EXIT_HANDOFF)
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 1)
        self.fake()
        self.assertEqual(self.handoff_run(), 0)
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])

    def test_a_call_stopped_by_the_usage_limit_says_so_keeps_no_reply_and_stops_the_round(self):
        self.waiting(PartsGold(3))
        self.assertEqual(self.probe(), 0)
        for setup in ({"usage_limit": "api_error"}, {"usage_limit": "text", "limit_text": "Claude AI usage limit reached|1760000000"}):
            os.remove(self.log)
            self.fake(**setup)
            self.out.clear()
            err = io.StringIO()
            with contextlib.redirect_stderr(err):
                self.assertEqual(self.handoff_run("--parallel", "1"), label.EXIT_USAGE_LIMIT, setup)
            self.assertEqual(len(self.calls()), 1, "no call after the limit")
            self.assertIn("  part-01: usage limit; the Claude plan's usage limit; wait for its reset", self.out)
            self.assertIn("  part-02: not run; the round stopped at the Claude plan's usage limit", self.out)
            self.assertFalse(any("failed (" in line for line in self.out), "it is not a failed check")
            self.assertIn("1 stopped by the usage limit, 0 failed a check", self.out[-1])
            self.assertIn("Wait for the limit to reset, then run handoff-run again", err.getvalue())
            self.assertEqual(len(label.pending_requests(self.dir, "merge")), 3, "no reply is kept")
            self.assertEqual(self.quarantined(), [])
        # A call that met the limit after it broke its confinement is a failed call, not a wait.
        self.fake(usage_limit="api_error", limit_late=True, also_read=[os.path.join(self.root, "calls.jsonl")], read_anything=True)
        self.out.clear()
        self.assertEqual(self.handoff_run("--parallel", "1"), 2)
        self.assertTrue(any("part-01: failed (" in line and "paths_inside_cwd" in line for line in self.out), self.out)
        # After the reset the same command answers them.
        self.fake()
        self.assertEqual(self.handoff_run(), 0, self.out)
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])

    def test_the_usage_limit_is_read_from_the_refusal_and_never_from_the_models_words(self):
        def stream(*events):
            return confine.Stream("".join(json.dumps(event) + "\n" for event in events))

        said = {"type": "assistant", "message": {"model": "claude-opus-5-5", "content": [{"type": "text", "text": "usage limit reached"}]}}
        ended = {"type": "result", "is_error": False, "result": "You've hit your session limit"}
        self.assertFalse(confine.usage_limited(stream(said, ended)))
        self.assertTrue(confine.usage_limited(stream({"type": "assistant", "message": {}, "api_error": "usage_limit_reached"})))
        self.assertTrue(confine.usage_limited(stream({"type": "rate_limit_event", "rate_limit_info": {"status": "rejected"}})))
        self.assertFalse(confine.usage_limited(stream({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed_warning"}})))
        self.assertTrue(confine.usage_limited(stream({**ended, "is_error": True})))
        self.assertTrue(confine.usage_limited(stream({**said, "error": "rate_limit"})))
        # A throttle that is not the plan's limit is a failed call, which a later round may pass.
        throttled = {**said, "error": "rate_limit"}
        throttled["message"] = {"content": [{"type": "text", "text": "API Error: Request rejected (429) \u00b7 this may be a temporary capacity issue"}]}
        self.assertFalse(confine.usage_limited(stream(throttled)))

    def kill_round(self, gold, hang_from):
        """handoff-run, `--parallel 1`, in a child process killed with SIGKILL once the call numbered
        `hang_from`, which never returns, has started and a reply of an earlier call is staged: a round
        whose final checks never run. Returns the staged replies it left."""
        self.waiting(gold)
        self.assertEqual(self.probe(), 0)
        os.remove(self.log)
        self.fake(hang_from=hang_from)
        folder = self.folder_of()
        child = os.fork()
        if child == 0:
            code = 99
            try:
                os.setpgid(0, 0)
                with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                    code = self.handoff_run("--parallel", "1")
            finally:
                os._exit(code)
        deadline = time.time() + 60
        staged = []
        while time.time() < deadline:
            staged = glob.glob(os.path.join(folder, "*" + label.STAGED))
            if len(self.calls()) >= hang_from and len(staged) == hang_from - 1:
                break
            time.sleep(0.05)
        os.killpg(child, signal.SIGKILL)
        _, status = os.waitpid(child, 0)
        self.assertTrue(os.WIFSIGNALED(status), "the round was killed, not ended")
        self.assertEqual(len(staged), hang_from - 1, self.calls())
        return staged

    def test_a_round_killed_before_its_end_leaves_no_reply_that_judge_reads(self):
        staged = self.kill_round(PartsGold(3), 2)
        folder = self.folder_of()
        self.assertEqual([name for name in os.listdir(folder) if name.endswith(".reply.txt")], [], "nothing in place")
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 3)
        with self.assertRaises(label.HandoffWait) as waited:
            self.judge()
        self.assertEqual(len(waited.exception.waiting), 3, "judge reads no staged reply")
        said = []
        label.command_status(label.parser().parse_args(["status", "--dir", self.dir, "--gold-bin", "/nonexistent"]),
                             copy.deepcopy(HANDOFF_CONFIG), say=said.append)
        self.assertTrue(any("1 replies staged by a round that did not end" in line for line in said), said)
        # The next round moves them to quarantine and asks their calls again.
        self.fake()
        err = io.StringIO()
        with contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run(), 0, self.out)
        self.assertIn("1 replies a round left staged, never checked at its end (it was killed), are moved to", err.getvalue())
        self.assertEqual(self.quarantined(), [os.path.basename(staged[0]).split(".")[0]])
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])
        self.assertEqual(glob.glob(os.path.join(folder, "*" + label.STAGED)), [])

    def version_reads(self, fails):
        """A patch of `confine.version` whose reads numbered in `fails` (from 1) cannot be read."""
        real = confine.version
        reads = []

        def read(claude):
            reads.append(claude)
            if len(reads) in fails:
                raise confine.Unconfined("claude --version timed out")
            return real(claude)

        return unittest.mock.patch.object(confine, "version", side_effect=read)

    def test_a_version_read_that_fails_once_is_read_again_and_is_no_change(self):
        self.waiting(PartsGold(4))
        self.assertEqual(self.probe(), 0)
        # Reads: 1 at the start, 2 to 4 after the first three calls, 5 the read again, 6 and 7 after.
        with self.version_reads({4}):
            self.assertEqual(self.handoff_run("--parallel", "1"), 0, self.out)
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])
        self.assertEqual(self.quarantined(), [])

    def test_a_version_unreadable_after_a_call_and_readable_after_the_round_keeps_the_calls_that_passed(self):
        self.waiting(PartsGold(4))
        self.assertEqual(self.probe(), 0)
        err = io.StringIO()
        with self.version_reads({4, 5, 6}), contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run("--parallel", "1"), 2, self.out)
        self.assertIn("  part-03: failed (version_unchanged)", "\n".join(self.out))
        self.assertIn("  part-04: not run; the round stopped: claude --version said nothing that could be read", self.out)
        self.assertIn("could not be read after a call, and says 2.1.293 after the round", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 2, "the replies of parts 1 and 2 are kept")
        self.assertEqual(self.quarantined(), [])
        # Unreadable from the second call on and after the round too, it fails closed: the reply of the
        # call that passed before is moved to quarantine.
        err = io.StringIO()
        with self.version_reads(set(range(3, 20))), contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run("--parallel", "1"), 2, self.out)
        self.assertIn("said nothing that could be read during the round, which began with 2.1.293", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 2)
        self.assertEqual(self.quarantined(), ["part-03"])

    def test_a_round_during_which_the_checkout_moved_reads_none_of_its_replies(self):
        self.waiting(PartsGold(2))
        self.assertEqual(self.probe(), 0)
        commits = []

        def commit():
            commits.append(1)
            return COMMIT if len(commits) == 1 else "f" * 40

        err = io.StringIO()
        with unittest.mock.patch.object(label, "deslag_commit", side_effect=commit), contextlib.redirect_stderr(err):
            self.assertEqual(self.handoff_run(), 2)
        self.assertIn(f"the checkout is at {'f' * 40} after the round, which began at {COMMIT}", err.getvalue())
        self.assertEqual(len(label.pending_requests(self.dir, "merge")), 2)
        self.assertEqual(self.quarantined(), ["part-01", "part-02"])

    def test_an_agent_json_that_differs_from_what_this_round_would_write_is_refused(self):
        pending = self.waiting(PartsGold(2))
        self.assertEqual(self.probe(), 0)
        agent_path = os.path.join(os.path.dirname(pending[0]), "agent.json")
        label.write(agent_path, json.dumps({**label.agent_record("2.1.0", "claude-opus-5-5", confine.arguments("claude-opus-5-5"))}))
        with self.assertRaisesRegex(label.GoldError, r"differs from what this round would write \(in version\)"):
            self.handoff_run()
        label.write(agent_path, json.dumps(label.agent_record("2.1.293", "claude-opus-5-5", confine.arguments("claude-opus-5-5"))))
        self.assertEqual(self.handoff_run(), 0, self.out)
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])

    def test_a_request_whose_reply_name_was_changed_is_refused(self):
        pending = self.waiting()
        self.assertEqual(self.probe(), 0)
        request = json.loads(label.read(pending[0]))
        request["reply_name"] = "../../../elsewhere.reply.txt"
        label.write(pending[0], json.dumps(request))
        with self.assertRaisesRegex(label.GoldError, "is not a request this runner wrote"):
            self.handoff_run()

    def test_a_temp_directory_inside_a_repository_is_refused(self):
        self.waiting()
        self.assertEqual(self.probe(), 0)
        inner = os.path.join(self.checkout, "tmp")
        os.makedirs(inner)
        with unittest.mock.patch.object(tempfile, "tempdir", inner):
            with self.assertRaisesRegex(confine.Unconfined, "is inside the repository"):
                self.handoff_run()
            self.assertEqual(os.listdir(inner), [])
        err = io.StringIO()
        with unittest.mock.patch.object(tempfile, "tempdir", inner), \
                unittest.mock.patch.object(label, "load_config", return_value=copy.deepcopy(HANDOFF_CONFIG)), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            code = label.main(["probe-confinement", "--claude", os.path.join(self.bin, "claude")])
        self.assertEqual(code, 2)
        self.assertIn("is inside the repository", err.getvalue())

    def test_handoff_run_runs_its_calls_in_parallel(self):
        pending = self.waiting(PartsGold(4))
        self.assertEqual(len(pending), 4)
        self.assertEqual(self.probe(), 0)
        os.remove(self.log)
        os.remove(self.log + ".times")
        self.fake(sleep=0.5)
        started = time.monotonic()
        self.assertEqual(self.handoff_run("--parallel", "3"), 0, self.out)
        self.assertLess(time.monotonic() - started, 4 * 0.5 + 1.5)
        times = [json.loads(line) for line in label.read(self.log + ".times").splitlines()]
        self.assertEqual(len(times), 4)
        most = max(sum(1 for start, end in times if start <= moment < end) for moment, _ in times)
        self.assertGreaterEqual(most, 2, "calls overlap")
        self.assertLessEqual(most, 3, "--parallel 3 runs three at once at most")
        self.assertEqual(len({call["cwd"] for call in self.calls()}), 4, "each call has a directory of its own")
        self.assertEqual(label.pending_requests(self.dir, "merge"), [])
        self.assertEqual(self.judge(), {})

    def test_main_exits_2_for_a_refused_round_and_says_why(self):
        self.waiting()
        err = io.StringIO()
        with unittest.mock.patch.object(label, "load_config", return_value=copy.deepcopy(HANDOFF_CONFIG)), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(err):
            code = label.main(["handoff-run", "--dir", self.dir, "--into", "merge", "--claude", self.fake()])
        self.assertEqual(code, 2)
        self.assertIn("confinement.json", err.getvalue())


def gold_text():
    """A dev gold of the fixture's sentences, for `deslag-exam tokens --gold` to make a skeleton of."""
    out = "# exam.tokens = deslag\n# exam.split = dev\n# exam.trains = undecided\n# exam.source = hand-made\n"
    for sent_id, forms in SENTENCES:
        text = " ".join(forms).replace(" .", ".")
        out += f"# sent_id = {sent_id}\n# exam.context = prose\n# text = {text}\n"
        for index, form in enumerate(forms, 1):
            word = form != "."
            glue = "|SpaceAfter=No" if index == len(forms) - 1 else ""
            upos, feats, kind = ("NOUN", "Number=Sing", "Word") if word else ("PUNCT", "_", "Punctuation")
            prov = "agree" if word else "kind"
            out += f"{index}\t{form}\t_\t{upos}\t_\t{feats}\t_\t_\t_\tKind={kind}|Prov={prov}{glue}\n"
        out += "\n"
    return out


@unittest.skipUnless(
    label.find_binary("deslag-gold") and label.find_binary("deslag-exam"), "deslag-gold or deslag-exam is not built"
)
class EndToEndTests(Base):
    def setUp(self):
        """The real stages check a sample against the dev gold, so the fixture has a gold of its own,
        named by DESLAG_GOLD_DIR, and the sample is the skeleton `deslag-exam tokens` makes of it."""
        super().setUp()
        golds = os.path.join(self.root, "golds")
        for name in ("dev", "owner"):
            label.write(os.path.join(golds, f"{name}.conllu"), gold_text())
        saved = os.environ.get("DESLAG_GOLD_DIR")
        os.environ["DESLAG_GOLD_DIR"] = golds
        self.addCleanup(lambda: os.environ.pop("DESLAG_GOLD_DIR", None) if saved is None
                        else os.environ.__setitem__("DESLAG_GOLD_DIR", saved))
        sample = os.path.join(self.dir, "sample.conllu")
        subprocess.run([label.find_binary("deslag-exam"), "tokens", "--gold", os.path.join(golds, "dev.conllu"),
                        "--out", sample], check=True, capture_output=True)
        with open(sample, "rb") as handle:
            made = handle.read()
        guard.GENERATOR = lambda name: made

    def test_the_real_validator_keeps_the_good_lines_and_stamps_the_run(self):
        gold = label.GoldCli(label.find_binary("deslag-gold"))

        def respond(body, count):
            if count == 1:
                return chat("d1: N.s N.s N.s\nd2: N.s N.s N.s _", provider="Bare")
            return answer_all(body)

        transport = FakeTransport(respond)
        runner = self.runner(transport, gold=gold)
        run, left = runner.tag("two")
        self.assertEqual(left, [])
        tags = label.read(os.path.join(self.dir, "tags", "two.conllu"))
        self.assertEqual(tags.count("Runs=r1"), 8, "eight words, each with the run")
        self.assertEqual(asked_ids(transport.posts[2]), ["d1"])

    def test_the_whole_judge_runs_through_the_real_stages_with_runs_in_the_labels(self):
        gold = label.GoldCli(label.find_binary("deslag-gold"))

        def respond(body, count):
            user = body["messages"][1]["content"]
            if "Slots:" in user:
                return chat("d1.3: J | now is an adverb here, but J is what this test wants", provider="Bare")
            lines = []
            for sent_id in asked_ids(body):
                codes = good_line(sent_id, dict(SENTENCES)[sent_id]).split(": ")[1].split()
                if body["model"] == "x/two" and sent_id == "d1":
                    codes[2] = "J"
                lines.append(f"{sent_id}: " + " ".join(codes))
            return chat("\n".join(lines), provider=PROVIDERS[body["provider"]["order"][0]])

        transport = FakeTransport(respond)
        runner = self.runner(transport, gold=gold)
        runner.tag("one")
        runner.tag("two")
        left = runner.judge("merge", [("one", False), ("two", False)], min_voters=2)
        self.assertEqual(left, {})
        text = label.read(os.path.join(self.dir, "merge", "labelled.conllu"))
        self.assertIn("Prov=adjudicated|Runs=r3", text)
        self.assertIn("Prov=agree|Runs=r1,r2", text)
        self.assertIn("# exam.trains = no", text)
        rows = self.runs_rows()
        self.assertEqual([row["run"] for row in rows], ["r1", "r2", "r3"])
        voters = label.read(os.path.join(self.dir, "merge", "voters.tsv"))
        self.assertIn("A\tone\tno\tr1\t", voters)
        self.assertIn("B\ttwo\tno\tr2\t", voters)
        # The adjudicator was told letters, never a model's name.
        sent = transport.posts[-1]["messages"][1]["content"]
        self.assertIn("(A, B)", sent)
        self.assertNotIn("x/one", sent)

    def test_a_gold_set_cannot_be_finished_as_training_data(self):
        gold = label.GoldCli(label.find_binary("deslag-gold"))

        def respond(body, count):
            if "Slots:" in body["messages"][1]["content"]:
                return chat("d1.3: J | an adverb, but this test wants J", provider="Bare")
            lines = []
            for sent_id in asked_ids(body):
                codes = good_line(sent_id, dict(SENTENCES)[sent_id]).split(": ")[1].split()
                if body["model"] == "x/two" and sent_id == "d1":
                    codes[2] = "J"
                lines.append(f"{sent_id}: " + " ".join(codes))
            return chat("\n".join(lines), provider=PROVIDERS[body["provider"]["order"][0]])

        runner = self.runner(FakeTransport(respond), gold=gold)
        runner.tag("one")
        runner.tag("two")
        with self.assertRaisesRegex(label.GoldError, "labelling draw"):
            runner.judge("merge", [("one", False), ("two", False)], trains="yes", min_voters=2)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "merge", "labelled.conllu")))

    def test_a_voter_with_no_good_line_for_a_sentence_abstains_in_the_real_merge(self):
        gold = label.GoldCli(label.find_binary("deslag-gold"))

        def respond(body, count):
            lines = []
            for sent_id in asked_ids(body):
                codes = good_line(sent_id, dict(SENTENCES)[sent_id]).split(": ")[1].split()
                if body["model"] == "x/two" and sent_id == "d2":
                    codes = codes[:1]  # never right, however often it is asked
                lines.append(f"{sent_id}: " + " ".join(codes))
            return chat("\n".join(lines), provider=PROVIDERS[body["provider"]["order"][0]])

        runner = self.runner(FakeTransport(respond), gold=gold, config=tolerant())
        runner.tag("one")
        run, left = runner.tag("two")
        self.assertEqual(len(left), 1)
        said = gold.merge(self.dir, "merge", [("one", False), ("two", False)], 60, min_voters=2)
        self.assertRegex(said, r"(?i)abstain")
        self.assertTrue(os.path.isfile(os.path.join(self.dir, "merge", "worklist.tsv")))


class SilverPartScriptTests(unittest.TestCase):
    """`silver-part.sh` run over a stand-in `label.py`, `voters.json` and `spacy.sh` in a temporary
    folder, so it does not need a key, a network or a model."""

    def setUp(self):
        self.root = os.path.realpath(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.root)
        self.here = os.path.join(self.root, "kit")
        os.makedirs(self.here)
        shutil.copy(os.path.join(os.path.dirname(os.path.abspath(__file__)), "silver-part.sh"), self.here)
        label.write(os.path.join(self.here, "voters.json"), json.dumps({"voters": ["deepseek", "qwen", "hy3"]}))
        # The stand-in exits with the code its `--voter` is given in the CODES environment variable.
        label.write(os.path.join(self.here, "label.py"), (
            "import json, os, sys\n"
            "voter = sys.argv[sys.argv.index('--voter') + 1]\n"
            "sys.exit(json.loads(os.environ.get('CODES', '{}')).get(voter, 0))\n"
        ))
        self.spacy_ran = os.path.join(self.root, "spacy-ran")
        label.write(os.path.join(self.here, "spacy.sh"), f"#!/usr/bin/env bash\ntouch '{self.spacy_ran}'\n")
        os.chmod(os.path.join(self.here, "spacy.sh"), 0o755)
        self.silver = os.path.join(self.root, "silver")
        label.write(os.path.join(self.silver, "part-01", "sample.conllu"), "")

    def run_script(self, codes, *flags):
        return subprocess.run(
            ["bash", os.path.join(self.here, "silver-part.sh"), self.silver, "01", "5", "gold-bin", *flags],
            capture_output=True, text=True, env={**os.environ, "CODES": json.dumps(codes)}, check=False,
        )

    def test_every_voter_that_failed_is_named_with_its_exit_code_and_spacy_does_not_run(self):
        done = self.run_script({"qwen": 2, "hy3": 5})
        self.assertEqual(done.returncode, 1)
        self.assertIn("silver-part.sh: the voters that failed: qwen (exit 2) hy3 (exit 5)", done.stderr)
        self.assertNotIn("deepseek", done.stderr)
        self.assertFalse(os.path.exists(self.spacy_ran))

    def test_a_voter_that_hit_the_cap_is_named_with_4(self):
        done = self.run_script({"deepseek": 4})
        self.assertEqual(done.returncode, 1)
        self.assertIn("the voters that failed: deepseek (exit 4)", done.stderr)

    def test_when_no_voter_fails_spacy_runs(self):
        done = self.run_script({})
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertTrue(os.path.exists(self.spacy_ran))

    def test_a_smoke_run_does_not_run_spacy(self):
        done = self.run_script({}, "--limit", "1")
        self.assertEqual(done.returncode, 0, done.stderr)
        self.assertFalse(os.path.exists(self.spacy_ran))


if __name__ == "__main__":
    unittest.main()
