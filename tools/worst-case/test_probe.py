"""The traps the probe avoids, each on a fake serfa: no build, no real server."""

import contextlib
import http.server
import io
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from pathlib import Path
from unittest import mock

import probe

# What the fakes share: each keeps notes in a file beside it.
FAKE = f"""#!{sys.executable}
import http.server, os, signal, sqlite3, sys, time
from pathlib import Path
notes = Path(__file__).parent
def note(line):
    with open(notes / "notes", "a") as f:
        f.write(line + "\\n")
note(" ".join(sys.argv[1:2]))
if sys.argv[1] == "--version":
    sys.exit()
port = int(sys.argv[3].rsplit(":", 1)[1])
base = Path(sys.argv[5])
"""

# Serves on the base like serfa: a base in WAL mode, a token file, a log.
SERVE = """
signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
db = sqlite3.connect(base)
db.execute("PRAGMA journal_mode=WAL")
db.execute("CREATE TABLE IF NOT EXISTS t (x)")
db.commit()
print("listening", file=sys.stderr, flush=True)
note(f"home {os.environ['HOME']} addr {os.environ.get('SERFA_ADDR')}")
started = time.monotonic()
token = base.with_name("token")
class Handler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_GET(self):
        late = time.monotonic() - started
        known = self.headers["Authorization"] == "Bearer secret"
        status = 200 if known and late > READY_AFTER else 401
        note(f"{self.path} {status}")
        if "Cookie" in self.headers:
            note(f"cookie {self.headers['Cookie']}")
        body = b""
        if self.path == "/link":
            body = b'{"url": "http:\\/\\/h\\/page?key=k-1", "n": 5}'
        if self.path == "/big":
            blob = b"x" * (200 << 20)
            body = blob[:300000]
            db.execute("INSERT INTO t VALUES (?)", (blob[:500000],))
            db.commit()
            print("y" * 999, file=sys.stderr, flush=True)
        if self.path == "/hungry":
            blob = b"x" * (400 << 20)
            time.sleep(5)
        self.send_response(status)
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)
    do_POST = do_GET
    def log_message(self, *_):
        pass
server = http.server.HTTPServer(("127.0.0.1", port), Handler)
token.write_text("secret\\n")
server.serve_forever()
"""


class Probe(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)

    def fake(self, code=SERVE, ready_after=0):
        binary = self.tmp / "serfa"
        binary.write_text(f"{FAKE}READY_AFTER = {ready_after}\n{code}")
        binary.chmod(0o755)
        return binary

    def notes(self):
        return (self.tmp / "notes").read_text().splitlines()

    def test_the_port_of_an_installed_serfa_is_refused(self):
        # Nothing starts nor connects here, even without the refusal.
        stop = mock.Mock(side_effect=AssertionError("went past the refusal"))
        requests = self.tmp / "requests"
        requests.write_text('{"name": "list", "path": "/forms"}')
        said = io.StringIO()
        with (
            mock.patch.multiple(probe, build=stop, measure=stop, git=stop),
            contextlib.redirect_stderr(said),
            self.assertRaises(SystemExit) as exit,
        ):
            probe.main([str(requests), "--port", "7777"])
        self.assertEqual(exit.exception.code, 2)
        self.assertIn("7777 is the port of an installed serfa", said.getvalue())

    def test_the_server_sees_neither_the_account_nor_its_address(self):
        with mock.patch.dict(os.environ, SERFA_ADDR="127.0.0.1:7777"):
            probe.measure(self.fake(), [{"name": "list", "path": "/forms"}])
        seen = [line.split() for line in self.notes() if line.startswith("home ")]
        self.assertTrue(seen)
        for _, home, _, addr in seen:
            self.assertNotEqual(home, os.environ["HOME"])
            self.assertFalse(Path(home).exists(), "the temporary home stays")
            self.assertEqual(addr, "None")

    def test_ready_waits_for_an_authenticated_200(self):
        """The port answers and the token is there: 401 is not ready."""
        probe.measure(self.fake(ready_after=0.5), [{"name": "list", "path": "/forms"}])
        asked = [line for line in self.notes() if line.startswith("/")]
        self.assertIn("/pages 401", asked)
        self.assertIn("/forms 200", asked)
        self.assertNotIn("/forms 401", asked)

    def test_ready_waits_for_the_token_file(self):
        """The port answers before the token file exists."""
        binary = self.fake(SERVE.replace("server.serve_forever()", LATE_TOKEN))
        probe.measure(binary, [{"name": "list", "path": "/forms"}])
        self.assertIn("/forms 200", self.notes())

    def test_another_program_on_the_port_is_not_ready(self):
        class Other(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self):
                self.send_response(401)
                self.send_header("Connection", "close")
                self.end_headers()

            def log_message(self, *_):
                pass

        other = http.server.HTTPServer(("127.0.0.1", 0), Other)
        threading.Thread(target=other.serve_forever, daemon=True).start()
        self.addCleanup(other.server_close)
        self.addCleanup(other.shutdown)
        # A serfa that does not say yet that the port is taken.
        binary = self.fake('base.with_name("token").write_text("secret")\ntime.sleep(60)')
        with (
            mock.patch.object(probe, "READY", 1),
            self.assertRaisesRegex(probe.Failure, "not ready after 1 s: HTTP 401"),
        ):
            probe.measure(binary, [{"name": "x", "path": "/"}], other.server_port)

    def test_a_slow_first_launch_is_not_measured(self):
        """The first launch, slower than READY, is a --version."""
        slow = "if not (notes / 'notes').exists():\n    time.sleep(2)\n"
        binary = self.fake()
        binary.write_text(binary.read_text().replace("note(\" \"", slow + "note(\" \"", 1))
        with mock.patch.object(probe, "READY", 1.5):
            [row] = probe.measure(binary, [{"name": "list", "path": "/forms"}])
        self.assertEqual(self.notes()[0], "--version")
        self.assertLess(row["seconds"], 1)

    def test_each_request_has_its_own_figures(self):
        requests = [
            {"method": "POST", "path": "/prepare", "body": {"é": 1}},
            {"name": "big", "path": "/big", "body": "z" * 1000},
            {"name": "small", "path": "/small"},
        ]
        big, small = probe.measure(self.fake(), requests)
        self.assertEqual(big["status"], 200)
        self.assertTrue(1000 < big["sent"] < 1300, big)
        self.assertTrue(300_000 < big["returned"] < 300_300, big)
        # Still in the -wal file when the server stops.
        self.assertTrue(490_000 < big["base"] < 520_000, big)
        # Neither the line of the start, nor the 401s before it was ready.
        self.assertEqual(big["log"], 1000)
        self.assertGreater(big["peak"], 200 << 20)
        # The peak of the request before is not carried over.
        self.assertLess(small["peak"], 100 << 20)
        self.assertEqual((small["base"], small["log"]), (0, 0))
        self.assertEqual(self.notes().count("serve"), 4)

    def test_requests_sent_at_once_meet(self):
        """The fake answers the first only once the third is there."""
        binary = self.fake(SERVE.replace("server = http.server.HTTPServer", TOGETHER))
        [row] = probe.measure(binary, [{"name": "three", "path": "/meet", "at_once": 3}])
        self.assertEqual(row["status"], "200 × 2, 401 × 1")
        self.assertEqual(self.notes().count("/meet"), 3)
        alone = probe.measure(self.fake(), [{"name": "one", "path": "/meet"}])[0]
        self.assertEqual(row["sent"], 3 * alone["sent"])
        self.assertGreater(row["returned"], 2 * alone["returned"])

    def test_a_server_that_takes_too_much_is_killed(self):
        for at_once in [1, 2]:
            requests = [
                {"name": "hungry", "path": "/hungry", "at_once": at_once},
                {"name": "next", "path": "/"},
            ]
            with (
                self.subTest(at_once=at_once),
                mock.patch.object(probe, "MAX_MEMORY", 200 << 20),
            ):
                hungry, after = probe.measure(self.fake(), requests)
                self.assertEqual(hungry["status"], "killed past 200 MiB")
                self.assertLess(hungry["seconds"], 5)
                self.assertGreater(hungry["peak"], 200 << 20)
                self.assertEqual(after["status"], 200)

    def test_a_preparation_that_fails_stops_the_probe(self):
        requests = [{"path": "/prepare", "token": False}, {"name": "x", "path": "/"}]
        with self.assertRaisesRegex(probe.Failure, "/prepare: HTTP 401"):
            probe.measure(self.fake(), requests)

    def test_a_kept_value_serves_the_next_requests(self):
        """In a path and in a header, prepared or measured, without JSON escapes."""
        requests = [
            {"path": "/link", "keep": {"key": ["url", "key=(.+)"], "dir": ["url", "h/(\\w+)"]}},
            {"path": "/${dir}/prepared"},
            {"name": "by key", "path": "/${dir}/a", "headers": {"Cookie": "k=${key}; n=${dir}"}},
        ]
        [row] = probe.measure(self.fake(), requests)
        self.assertEqual(row["status"], 200)
        notes = self.notes()
        self.assertIn("/page/prepared 200", notes)
        self.assertIn("/page/a 200", notes)
        self.assertIn("cookie k=k-1; n=page", notes)

    def test_a_value_that_is_not_there_stops_the_probe(self):
        measured = {"name": "by key", "path": "/${key}"}
        for path, member, pattern in [
            ("/link", "absent", "(.+)"),
            ("/link", "url", "nokey=(.+)"),
            ("/link", "n", "(.+)"),
            ("/not-json", "url", "(.+)"),
        ]:
            with (
                self.subTest(path=path, member=member, pattern=pattern),
                self.assertRaisesRegex(probe.Failure, rf"{path}: nothing to keep as \$\{{key\}}"),
            ):
                keeps = {"path": path, "keep": {"key": [member, pattern]}}
                probe.measure(self.fake(), [keeps, measured])
        with self.assertRaisesRegex(probe.Failure, r"no request before it kept \$\{key\}"):
            probe.measure(self.fake(), [measured])
        self.assertNotIn("/${key} 200", self.notes())

    def test_a_build_ignores_the_working_tree(self):
        """A source edited during the build, and another commit built since."""
        root = self.tmp / "root"
        root.mkdir()
        source = root / "source"

        def git(*args):
            subprocess.run(["git", "-C", root, *args], check=True, capture_output=True)

        git("init")
        for text in ["one", "two"]:
            source.write_text(text)
            git("add", "source")
            identity = ["-c", "user.name=x", "-c", "user.email=x@example.com"]
            git(*identity, "-c", "commit.gpgsign=false", "commit", "-m", text)
        cargo = self.tmp / "cargo"
        cargo.write_text(
            f"#!/bin/sh\necho edited > '{source}'\n"
            'mkdir -p "$CARGO_TARGET_DIR/release"\n'
            'cp source "$CARGO_TARGET_DIR/release/serfa"\n'
        )
        cargo.chmod(0o755)
        path = f"{self.tmp}:{os.environ['PATH']}"
        with (
            mock.patch.multiple(probe, ROOT=root, BINARIES=root / "binaries"),
            mock.patch.dict(os.environ, PATH=path),
            contextlib.redirect_stderr(io.StringIO()),
        ):
            before, after = probe.build("HEAD^")[0], probe.build("HEAD")[0]
        self.assertEqual((before.read_text(), after.read_text()), ("one", "two"))
        self.assertEqual(source.read_text(), "edited\n")


# Three requests for /meet wait for each other; the last one is refused.
TOGETHER = """
import threading
meeting = threading.Barrier(3)
class Together(Handler):
    def do_GET(self):
        if self.path != "/meet":
            return super().do_GET()
        note("/meet")
        try:
            last = meeting.wait(5) == 2
        except threading.BrokenBarrierError:
            last = True
        self.send_response(401 if last else 200)
        self.send_header("Connection", "close")
        self.end_headers()
Handler = Together
server = http.server.ThreadingHTTPServer"""

# The token file comes half a second after the port answers.
LATE_TOKEN = """
token.unlink()
import threading
threading.Timer(0.5, token.write_text, ["secret"]).start()
server.serve_forever()
"""


if __name__ == "__main__":
    unittest.main()
