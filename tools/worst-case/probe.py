#!/usr/bin/env python3
"""Measure what a request costs serfa, before and after a change.

    tools/worst-case/probe.py REQUESTS [--before REF] [--after REF] [--port N]

Prints a Markdown table for the pull request: bytes sent and returned on the
wire, bytes added to the database and to the log, exact peak memory of the
server, duration. Needs Python 3.9, git and cargo, on macOS or Linux.

Each REF is a commit, built in release from its own copy: editing the sources
during the build changes nothing, and uncommitted changes are not measured.
The binaries stay in target/worst-case/.

REQUESTS is a file, or - for the standard input, with one JSON object per
line. Write your own: this repository holds no attack recipe.

    {"method": "POST", "path": "/forms", "body": {"id": "q1", "schema": {}}}
    {"name": "List of one form", "path": "/forms"}

  name     measures the request, alone on a freshly started server; without
           it, the request prepares the next ones and must succeed
  method   GET by default, sent as is
  path     sent as is, never encoded, once each ${kept} value is filled in
  body     a string is sent as is, any other value as JSON
  headers  an object, added to Host, Connection, Content-Length and
           Authorization or replacing them; ${kept} values are filled in
  token    false leaves the token out
  at_once  sends the request this many times at the same moment, one thread and
           one connection each, held back until all are ready: the row gives
           the count of each status, the sums of the bytes, and the time until
           the last answer
  keep     for a request without a name: values of its JSON answer for the
           next requests, each as "kept": ["member", "pattern"], where the
           group of the regular expression is what is kept

To answer with the key of a form, as a page does, keep it from the page link:

    {"method": "PUT", "path": "/forms/q1/page", "body": "<p>", "keep": {"key": ["url", "key=(.+)"]}}
    {"name": "Answer by key", "method": "POST", "path": "/forms/q1/answers", "token": false,
     "headers": {"Cookie": "serfa_key=${key}"}, "body": {"answer": 1}}

Write the second one on a single line. A value that is not there stops the
probe.

A server past 3 GiB of memory is killed, and its row says so.

The servers are disposable: a free port, a temporary --data and HOME. The
port of an installed serfa, 7777, is refused, and the only token read is the
one the disposable server has just created.

Its tests: python3 tools/worst-case/test_probe.py
"""

import argparse
import contextlib
import json
import os
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BINARIES = ROOT / "target" / "worst-case"
INSTALLED = 7777
MIB = 1 << 20
# A worst case can ask for more memory than the machine has.
MAX_MEMORY = 3 << 30
# Seconds. The system may check a new binary for a while at its first launch.
FIRST_LAUNCH = 120
READY = 30
ANSWER = 120
STOP = 10


class Failure(Exception):
    """The measure cannot be trusted, or not even start."""


def disposable(port):
    port = int(port)
    if port == INSTALLED:
        raise argparse.ArgumentTypeError(f"{port} is the port of an installed serfa")
    return port


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return disposable(s.getsockname()[1])


def git(*args):
    done = subprocess.run(["git", "-C", ROOT, *args], capture_output=True, text=True)
    if done.returncode:
        raise Failure(f"git {args[0]}: {done.stderr.strip()}")
    return done.stdout.strip()


def build(ref):
    """The release binary of the commit `ref` names, and that commit."""
    commit = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")
    binary = BINARIES / commit / "serfa"
    if not binary.exists():
        print(f"building {ref} ({commit[:7]})", file=sys.stderr)
        with tempfile.TemporaryDirectory() as tmp:
            git("archive", "--output", f"{tmp}/source.tar", commit)
            source = Path(tmp, "source")
            source.mkdir()
            subprocess.run(["tar", "-xf", f"{tmp}/source.tar", "-C", source], check=True)
            # A target of its own: the archive dates every file to its
            # commit, so cargo could take another commit's build for fresh.
            subprocess.run(
                ["cargo", "build", "--quiet", "--release", "--locked", "--package", "serfa"],
                cwd=source,
                env={**os.environ, "CARGO_TARGET_DIR": f"{tmp}/target"},
                check=True,
            )
            binary.parent.mkdir(parents=True, exist_ok=True)
            partial = binary.with_suffix(".partial")
            shutil.copy2(f"{tmp}/target/release/serfa", partial)
            partial.replace(binary)
    return binary, commit


def on_the_wire(port, request, token):
    body = request.get("body", "")
    if not isinstance(body, str):
        body = json.dumps(body, ensure_ascii=False, separators=(",", ":"))
    body = body.encode()
    headers = {
        "Host": f"127.0.0.1:{port}",
        "Connection": "close",
        "Content-Length": len(body),
    }
    if request.get("token", True):
        headers["Authorization"] = f"Bearer {token}"
    headers.update(request.get("headers", {}))
    lines = [f"{request.get('method', 'GET')} {request['path']} HTTP/1.1"]
    lines += [f"{name}: {value}" for name, value in headers.items()]
    return "\r\n".join([*lines, "", ""]).encode() + body


def filled(request, kept):
    """The request with the ${kept} values in its path and headers."""

    def value(match):
        if match[1] not in kept:
            raise Failure(f"{request['path'][:80]}: no request before it kept {match[0]}")
        return kept[match[1]]

    def fill(text):
        return re.sub(r"\$\{(\w+)\}", value, str(text))

    headers = {name: fill(text) for name, text in request.get("headers", {}).items()}
    return {**request, "path": fill(request["path"]), "headers": headers}


def keep(request, answer):
    """The values `request` keeps of its answer, by name."""
    kept = {}
    for name, (member, pattern) in request.get("keep", {}).items():
        try:
            found = re.search(pattern, json.loads(answer.partition(b"\r\n\r\n")[2])[member])
            kept[name] = found[1]
        except (ValueError, LookupError, TypeError):
            raise Failure(
                f"preparing with {request['path'][:80]}: nothing to keep as ${{{name}}}, "
                f"no string {member!r} in its answer where a group of {pattern!r} matches"
            ) from None
    return kept


def exchange(port, raw, answer=None):
    """Sends one request, reads to the end: its status, the bytes returned.
    They are added to `answer`, if given."""
    start = time.monotonic()
    first, returned = b"", 0
    with socket.create_connection(("127.0.0.1", port), timeout=ANSWER) as s:
        # A server may refuse before it has read everything.
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            s.sendall(raw)
        while chunk := s.recv(1 << 16):
            first = first or chunk
            returned += len(chunk)
            if answer is not None:
                answer += chunk
            if time.monotonic() - start > ANSWER:
                raise TimeoutError(f"still answering after {ANSWER} s")
    if not first.startswith(b"HTTP/1.1 "):
        raise ConnectionError("the connection closed without an answer")
    return int(first[9:12]), returned


def exchange_at_once(port, raw, times):
    """Sends the same request `times` times at once: how many got each status,
    the bytes returned to them all."""
    ready = threading.Barrier(times)

    def one():
        ready.wait()
        try:
            return exchange(port, raw)
        except OSError:
            return "no answer", 0

    with ThreadPoolExecutor(times) as pool:
        answers = [sent.result() for sent in [pool.submit(one) for _ in range(times)]]
    counts = sorted(Counter(str(status) for status, _ in answers).items())
    returned = sum(size for _, size in answers)
    return ", ".join(f"{status} × {count}" for status, count in counts), returned


def proc_status(pid, field):
    """A size in /proc/<pid>/status, in bytes."""
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith(field + ":"):
            return int(line.split()[1]) << 10
    return 0


def memory(pid):
    if sys.platform == "linux":
        return proc_status(pid, "VmRSS")
    ps = subprocess.run(["ps", "-o", "rss=", "-p", str(pid)], capture_output=True)
    return int(ps.stdout or 0) << 10


class Server:
    """A disposable serfa on the base in `home`, one per measured request."""

    def __init__(self, binary, home, port=None):
        self.port = port or free_port()
        self.home = home
        self.log = home / "log"
        self.too_big = False
        self.done = threading.Event()
        self.old_log = home / "log.1"
        self.old_log.unlink(missing_ok=True)
        with open(self.log, "wb") as log:
            self.process = subprocess.Popen(
                [binary, "serve", "--addr", f"127.0.0.1:{self.port}", "--data", home / "serfa.db"],
                env={"HOME": str(home), "PATH": os.environ["PATH"]},
                stdin=subprocess.DEVNULL,
                stdout=log,
                stderr=log,
            )
        self.watcher = threading.Thread(target=self.watch, daemon=True)
        self.watcher.start()

    def watch(self):
        while not self.done.wait(0.05):
            with contextlib.suppress(OSError):
                if memory(self.process.pid) > MAX_MEMORY:
                    self.too_big = True
                    os.kill(self.process.pid, signal.SIGKILL)
                    return

    def wait_ready(self):
        """Ready is the token file and an authenticated 200. The port alone
        may answer before that, or belong to another program."""
        deadline = time.monotonic() + READY
        why = "no token file"
        while time.monotonic() < deadline:
            if self.process.poll() is not None:
                raise Failure(f"the server stopped at start: {self.log.read_text()}")
            with contextlib.suppress(FileNotFoundError):
                self.token = (self.home / "token").read_text().strip()
                try:
                    # Not /forms: listing a large base would set the peak.
                    status, _ = self.send({"path": "/pages"})
                    if status == 200:
                        return
                    why = f"HTTP {status}"
                except (OSError, ValueError) as e:
                    why = str(e)
            time.sleep(0.02)
        raise Failure(f"the server is not ready after {READY} s: {why}")

    def send(self, request, answer=None):
        return exchange(self.port, on_the_wire(self.port, request, self.token), answer)

    def log_size(self):
        # Past its bound, serfa copies the log to log.1 and empties it.
        return sum(f.stat().st_size for f in (self.log, self.old_log) if f.exists())

    def stop(self):
        """Stops the server: its exact peak memory, in bytes."""
        self.done.set()
        self.watcher.join()
        if self.process.returncode is not None:
            return 0
        # On Linux, ru_maxrss is in KiB and starts from the memory of this
        # script: it only serves for a server already killed.
        linux = sys.platform == "linux"
        peak = proc_status(self.process.pid, "VmHWM") if linux else 0
        # Not Popen's own signals: they reap a server already dead, and its
        # peak is lost.
        os.kill(self.process.pid, signal.SIGTERM)
        deadline = time.monotonic() + STOP
        while True:
            pid, status, usage = os.wait4(self.process.pid, os.WNOHANG)
            if pid:
                self.process.returncode = os.waitstatus_to_exitcode(status)
                return peak or usage.ru_maxrss * (1024 if linux else 1)
            if time.monotonic() > deadline:
                os.kill(self.process.pid, signal.SIGKILL)
            time.sleep(0.005)


@contextlib.contextmanager
def serving(binary, home, port):
    server = Server(binary, home, port)
    try:
        server.wait_ready()
        yield server
    finally:
        server.peak = server.stop()


def base_size(home):
    """The size of the base once its last writes left the -wal file."""
    base = home / "serfa.db"
    with contextlib.closing(sqlite3.connect(base)) as db:
        db.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    return base.stat().st_size


def measure(binary, requests, port=None):
    """One row per named request, each on its own server, on one base."""
    # Outside the measures: the first launch of a new binary is slow.
    subprocess.run([binary, "--version"], check=True, capture_output=True, timeout=FIRST_LAUNCH)
    rows, kept = [], {}
    with tempfile.TemporaryDirectory() as tmp:
        home = Path(tmp)
        with serving(binary, home, port):
            pass
        while requests:
            if "name" in requests[0]:
                request, *requests = requests
                rows.append(measure_one(binary, home, port, filled(request, kept)))
                continue
            with serving(binary, home, port) as server:
                while requests and "name" not in requests[0]:
                    request, *requests = requests
                    request, answer = filled(request, kept), bytearray()
                    status, _ = server.send(request, answer)
                    if not 200 <= status < 300:
                        raise Failure(f"preparing with {request['path'][:80]}: HTTP {status}")
                    kept.update(keep(request, answer))
    return rows


def measure_one(binary, home, port, request):
    base = base_size(home)
    times = request.get("at_once", 1)
    with serving(binary, home, port) as server:
        raw = on_the_wire(server.port, request, server.token)
        log = server.log_size()
        start = time.monotonic()
        try:
            if times > 1:
                status, returned = exchange_at_once(server.port, raw, times)
            else:
                status, returned = exchange(server.port, raw)
        except OSError as e:
            if not server.too_big:
                raise Failure(f"{request['name']}: {e}") from e
        if server.too_big:
            status, returned = f"killed past {MAX_MEMORY // MIB:,} MiB", 0
        seconds = time.monotonic() - start
        log = server.log_size() - log
    return {
        "name": request["name"],
        "status": status,
        "sent": len(raw) * times,
        "returned": returned,
        "base": base_size(home) - base,
        "log": log,
        "peak": server.peak,
        "seconds": seconds,
    }


def table(phases):
    """The rows of each phase, the same request side by side."""
    lines = [
        "| Request | Build | Status | Sent | Returned | Database | Log | Peak memory | Time |",
        "|---|---|---|---|---|---|---|---|---|",
    ]
    for rows in zip(*(rows for _, rows in phases)):
        for (build_name, _), r in zip(phases, rows):
            lines.append(
                f"| {r['name']} | {build_name} | {r['status']} | {r['sent']:,} | {r['returned']:,} "
                f"| {r['base']:+,} | {r['log']:+,} | {r['peak'] / MIB:.1f} MiB "
                f"| {r['seconds'] * 1000:,.0f} ms |"
            )
    return "\n".join(lines)


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__,
        formatter_class=argparse.RawDescriptionHelpFormatter,
        usage=argparse.SUPPRESS,
    )
    parser.add_argument("requests", metavar="REQUESTS", help="a file, or - for the standard input")
    parser.add_argument("--before", default="origin/main", help="origin/main by default")
    parser.add_argument("--after", default="HEAD", help="HEAD by default")
    parser.add_argument("--port", type=disposable, help="a free one by default")
    args = parser.parse_args(argv)
    # The server must not outlive the probe.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    try:
        with sys.stdin if args.requests == "-" else open(args.requests, encoding="utf-8") as lines:
            requests = [json.loads(line) for line in lines if line.strip()]
        if not any("name" in r for r in requests):
            raise Failure("no request has a name: nothing to measure")
        if git("status", "--porcelain", "--untracked-files=no"):
            print("uncommitted changes are not measured", file=sys.stderr)
        # Both builds first: compiling would disturb the durations.
        builds = [("Before", *build(args.before)), ("After", *build(args.after))]
        phases = [
            (f"{phase} ({commit[:7]})", measure(binary, requests, args.port))
            for phase, binary, commit in builds
        ]
    except (Failure, OSError, ValueError, re.error, subprocess.SubprocessError) as e:
        sys.exit(f"probe: {e}")
    print(table(phases))


if __name__ == "__main__":
    main()
