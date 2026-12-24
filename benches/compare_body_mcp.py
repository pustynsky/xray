"""Compare small definitions and callers responses on two release binaries."""

import argparse
from contextlib import ExitStack, contextmanager
import hashlib
import json
import math
import os
from pathlib import Path
from queue import Queue
import statistics
import subprocess
import tempfile
from threading import Thread
import time


@contextmanager
def server(binary, fixture, home):
    home.mkdir()
    env = {**os.environ, "APPDATA": str(home), "LOCALAPPDATA": str(home),
           "HOME": str(home), "USERPROFILE": str(home), "XDG_DATA_HOME": str(home),
           "XDG_CACHE_HOME": str(home), "XRAY_CHECK_UPDATES": "0", "XRAY_GUIDANCE_PREFIX": "0"}
    env.pop("XRAY_TRANSPORT_MAX_BYTES", None)
    command = [binary, "serve", "--standalone", "--dir", fixture, "--ext", "rs",
               "--definitions", "--log-level", "error"]
    with subprocess.Popen(command, cwd=fixture, env=env, stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, text=True, encoding="utf-8") as proc:
        replies = Queue()

        def receive():
            for line in proc.stdout:
                replies.put(line)
            replies.put(None)

        reader = Thread(target=receive)
        reader.start()
        request_id = 0

        def send(method, params, notify=False):
            nonlocal request_id
            request = {"jsonrpc": "2.0", "method": method, "params": params}
            if not notify:
                request_id += 1
                request["id"] = request_id
            proc.stdin.write(json.dumps(request) + "\n")
            proc.stdin.flush()
            if notify:
                return None
            while True:
                line = replies.get(timeout=30)
                if line is None:
                    raise RuntimeError(f"{binary} closed stdout before answering {method}")
                reply = json.loads(line)
                if reply.get("id") == request_id:
                    if "error" in reply:
                        raise RuntimeError(reply["error"])
                    return reply["result"]

        def call(tool, args):
            result = send("tools/call", {"name": tool, "arguments": args})
            if result.get("isError"):
                raise RuntimeError(result["content"])
            return json.loads(result["content"][0]["text"])

        try:
            send("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                "clientInfo": {"name": "compare-body-mcp", "version": "1"}})
            send("notifications/initialized", {}, notify=True)
            deadline = time.monotonic() + 30
            while True:
                info = call("xray_info", {})
                definition = next((index for index in info["indexes"]
                                   if index["type"] == "definition"), {})
                if definition and "status" not in definition:
                    break
                if definition.get("status") == "failed" or time.monotonic() >= deadline:
                    raise RuntimeError(f"{binary}: definitions are not ready: {definition}")
                time.sleep(0.05)
            yield call
        finally:
            proc.stdin.close()
            try:
                code = proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()
                raise
            finally:
                reader.join()
            if code:
                raise RuntimeError(f"{binary} exited with status {code}")


def evidence(response, key, with_body, fixture):
    entries = response[key]
    if key == "callTree":
        entries = [response["rootMethod"], *entries]
    if not entries:
        raise RuntimeError("query returned no entries")
    if with_body and (not entries[0].get("body") or not entries[0].get("bodyRangeComplete")):
        raise RuntimeError("query did not exercise small, complete body delivery")
    if any(entry.get("bodyContinuation") for entry in entries):
        raise RuntimeError("small-response query unexpectedly paged")
    def relative(value):
        if isinstance(value, dict):
            return {key: relative(item) for key, item in value.items()}
        if isinstance(value, list):
            return [relative(item) for item in value]
        if isinstance(value, str) and value.startswith(fixture.as_posix() + "/"):
            return Path(value).relative_to(fixture).as_posix()
        return value

    return relative(entries), response["resultStatus"]["shown"]


def compare(runners, fixtures):
    exact = {"name": ["sample_root"], "exactNameOnly": True}
    cases = [
        ("metadata", "xray_definitions", exact, "definitions", False),
        ("definition", "xray_definitions", {**exact, "includeBody": True}, "definitions", True),
        ("doc-comments", "xray_definitions", {**exact, "includeDocComments": True}, "definitions", True),
        ("small-set", "xray_definitions", {"name": ["sample_"], "includeBody": True}, "definitions", True),
        ("callers", "xray_callers", {"method": ["sample_root"], "direction": "down", "depth": 2,
                                   "includeBody": True}, "callTree", True),
    ]
    failed = []
    for label, tool, args, key, with_body in cases:
        expected = evidence(runners[0](tool, args), key, with_body, fixtures[0])
        timings = [[], []]
        for sample in range(120):
            for side in (sample % 2, 1 - sample % 2):
                start = time.perf_counter_ns()
                response = runners[side](tool, args)
                elapsed = (time.perf_counter_ns() - start) / 1e6
                if evidence(response, key, with_body, fixtures[side]) != expected:
                    raise RuntimeError(f"{label}: delivered evidence changed on side {side}")
                if sample >= 20:
                    timings[side].append(elapsed)
        baseline, candidate = [(statistics.median(values), sorted(values)[math.ceil(0.95 * len(values)) - 1])
                               for values in timings]
        print(f"{label}: {baseline[0]:.3f}/{baseline[1]:.3f} ms -> "
              f"{candidate[0]:.3f}/{candidate[1]:.3f} ms (median/p95)")
        if any(after - before > max(0.5, before * relative)
               for before, after, relative in zip(baseline, candidate, (0.05, 0.10))):
            failed.append(label)
    if failed:
        raise RuntimeError(f"Latency budget exceeded: {', '.join(failed)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    binaries = [binary.resolve(strict=True) for binary in (args.baseline, args.candidate)]
    for name, binary in zip(("baseline", "candidate"), binaries):
        print(f"{name} SHA256: {hashlib.sha256(binary.read_bytes()).hexdigest()}")
    source = b"/// Calls a small leaf.\nfn sample_root() -> usize {\n    sample_leaf()\n}\n"
    source += b"fn sample_leaf() -> usize { 7 }\n"
    source += b"".join(f"fn sample_{i:02}() -> usize {{ {i} }}\n".encode("ascii") for i in range(22))
    print(f"fixture SHA256: {hashlib.sha256(source).hexdigest()}")
    with tempfile.TemporaryDirectory(prefix="body-mcp-compare-", dir=binaries[0].parent) as scratch:
        fixtures = [Path(scratch) / name / "fixture" for name in ("base", "candidate")]
        for fixture in fixtures:
            fixture.mkdir(parents=True)
            (fixture / "sample.rs").write_bytes(source)
        with ExitStack() as stack:
            compare([stack.enter_context(server(binary, fixture, fixture.parent / "home"))
                     for binary, fixture in zip(binaries, fixtures)], fixtures)


if __name__ == "__main__":
    main()
