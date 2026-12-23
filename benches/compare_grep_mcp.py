"""Compare homogeneous xray_grep requests on two release binaries over MCP stdio."""

import argparse
from contextlib import ExitStack, contextmanager
from itertools import count
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import time


@contextmanager
def server(binary, fixture, env):
    command = [binary, "serve", "--standalone", "--dir", fixture, "--ext", "cs",
               "--max-response-kb", "0", "--log-level", "error"]
    with subprocess.Popen(command, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          text=True, encoding="utf-8") as proc:
        ids = count(1)

        def send(method, params, request_id=None):
            body = {"jsonrpc": "2.0", "method": method, "params": params}
            if request_id is not None:
                body["id"] = request_id
            proc.stdin.write(json.dumps(body) + "\n")
            proc.stdin.flush()

        def call(method, params):
            request_id = next(ids)
            send(method, params, request_id)
            for line in proc.stdout:
                response = json.loads(line)
                if response.get("id") == request_id:
                    if "error" in response:
                        raise RuntimeError(response["error"])
                    return response["result"]
            raise RuntimeError(f"{binary} closed stdout before answering {method}")

        def grep(args):
            result = call("tools/call", {"name": "xray_grep", "arguments": args})
            if result.get("isError"):
                raise RuntimeError(result["content"])
            value = json.loads(result["content"][0]["text"])
            summary = value["summary"]
            files = value.get("files")
            if files is not None:
                for file in files:
                    file["path"] = Path(file["path"]).relative_to(fixture).as_posix()
            return files, value["execution"], summary["totalFiles"], summary["totalOccurrences"]

        try:
            call("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
                                "clientInfo": {"name": "compare-grep-mcp", "version": "1"}})
            send("notifications/initialized", {})
            deadline = time.monotonic() + 30
            while True:
                result = call("tools/call", {"name": "xray_info", "arguments": {}})
                if result.get("isError"):
                    raise RuntimeError(result["content"])
                info = json.loads(result["content"][0]["text"])
                content = next((index for index in info["indexes"] if index["type"] == "content"), {})
                if content and "status" not in content:
                    break
                if content.get("status") == "failed" or time.monotonic() >= deadline:
                    raise RuntimeError(f"{binary}: content index did not become ready: {content}")
                time.sleep(0.05)
            yield grep
        finally:
            proc.stdin.close()
            try:
                code = proc.wait(timeout=10)
            except subprocess.TimeoutExpired:
                proc.kill()
                raise
            if code:
                raise RuntimeError(f"{binary} exited with status {code}")


def benchmark(binaries, fixtures, env):
    samples = 100
    with ExitStack() as stack:
        runners = [stack.enter_context(server(binary, fixture, env))
                   for binary, fixture in zip(binaries, fixtures)]
        failed = []
        for label, query in [
            ("substring", {"terms": ["postMessage"]}),
            ("phrase", {"terms": ["validation matrix"], "phrase": True}),
            ("auto-phrase", {"terms": ["addEventListener('message"]}),
        ]:
            for output, options in [
                ("list", {}),
                ("count", {"countOnly": True}),
                ("preview", {"showLines": True}),
            ]:
                args = {**query, "maxResults": 10, **options}
                expected = runners[0](args)
                if expected[2] == 0 or expected[3] == 0:
                    raise RuntimeError(f"{label}/{output} did not exercise any matches")
                if expected[1]["effectiveMode"] != label.removeprefix("auto-"):
                    raise RuntimeError(f"{label}/{output} took the wrong search path: {expected[1]}")
                timings = [[], []]
                for i in range(20 + samples):
                    for side in (i % 2, 1 - i % 2):
                        start = time.perf_counter_ns()
                        result = runners[side](args)
                        elapsed = (time.perf_counter_ns() - start) / 1e6
                        if result != expected:
                            raise RuntimeError(f"{label}/{output}: output changed on side {side}")
                        if i >= 20:
                            timings[side].append(elapsed)
                base, candidate = [(statistics.median(ts), sorted(ts)[math.ceil(0.95 * samples) - 1])
                                   for ts in timings]
                print(f"{label}/{output}: {base[0]:.3f}/{base[1]:.3f} ms -> "
                      f"{candidate[0]:.3f}/{candidate[1]:.3f} ms (median/p95)")
                if any(after - before > max(0.5, before * relative)
                       for before, after, relative in zip(base, candidate, (0.05, 0.10))):
                    failed.append(f"{label}/{output}")
        if failed:
            raise RuntimeError(f"Latency budget exceeded: {', '.join(failed)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("baseline", type=Path)
    parser.add_argument("candidate", type=Path)
    args = parser.parse_args()
    binaries = [binary.resolve(strict=True) for binary in (args.baseline, args.candidate)]
    env = {**os.environ, "XRAY_CHECK_UPDATES": "0", "XRAY_GUIDANCE_PREFIX": "0"}
    env.pop("GIT_OPTIONAL_LOCKS", None)
    with tempfile.TemporaryDirectory(prefix="grep-mcp-compare-", dir=binaries[0].parent) as scratch:
        fixtures = [Path(scratch) / side for side in ("base", "candidate")]
        fixtures[0].mkdir()
        for i in range(600):
            lines = [f"identifier_{i}_{j}" for j in range(64)]
            if i % 2 == 0:
                lines.append("handlePostMessage")
            if i % 20 == 0:
                lines += ["validation matrix", "addEventListener('message"]
            (fixtures[0] / f"File{i:03}.cs").write_text("\n".join(lines), encoding="utf-8")
        shutil.copytree(*fixtures)
        try:
            benchmark(binaries, fixtures, env)
        finally:
            for binary, fixture in zip(binaries, fixtures):
                cleanup = subprocess.run([binary, "cleanup", "--dir", fixture], env=env,
                                         capture_output=True, text=True, timeout=30)
                if cleanup.returncode:
                    raise RuntimeError(cleanup.stderr or cleanup.stdout)


if __name__ == "__main__":
    main()
