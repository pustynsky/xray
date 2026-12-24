"""Measure warm exact-token grep over the real MCP stdio interface."""

import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import threading
import time


def measure(binary, size, samples):
    with tempfile.TemporaryDirectory(prefix="xray-grep-scope-", dir=binary.parent) as tmp:
        root = Path(tmp) / "fixture"
        root.mkdir()
        for i in range(size):
            folder = root / f"group{i // 1000:03d}"
            if i % 1000 == 0:
                folder.mkdir()
            suffix = "rs" if i % 2 == 0 else "md"
            words = {size - 4: "rareexacttoken\nrareexacttoken", size - 3: "rareexacttoken",
                     size - 2: "rareexacttoken_suffix"}.get(i, "ordinarytoken")
            (folder / f"f{i:06d}.{suffix}").write_text(words + "\n", encoding="ascii")
        env = dict(os.environ, XRAY_CHECK_UPDATES="0", XRAY_GUIDANCE_PREFIX="0",
                   LOCALAPPDATA=tmp, XDG_CACHE_HOME=tmp, XDG_DATA_HOME=tmp)
        env.pop("GIT_OPTIONAL_LOCKS", None)
        with (Path(tmp) / "stderr.log").open("w+", encoding="utf-8") as stderr:
            with subprocess.Popen([str(binary), "serve", "--standalone", "--dir", str(root),
                                   "--ext", "rs,md", "--metrics"], cwd=root, env=env,
                                  text=True, encoding="utf-8", stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=stderr) as server:
                timeout = threading.Timer(240, server.kill)
                timeout.start()
                sequence = 0

                def send(method, params, notify=False):
                    nonlocal sequence
                    sequence += 1
                    request = {"jsonrpc": "2.0", "method": method, "params": params}
                    if not notify:
                        request["id"] = sequence
                    server.stdin.write(json.dumps(request) + "\n")
                    server.stdin.flush()
                    if notify:
                        return None
                    for line in server.stdout:
                        response = json.loads(line)
                        if response.get("id") == sequence:
                            if "error" in response:
                                raise RuntimeError(response)
                            return response["result"]
                    stderr.seek(0)
                    raise RuntimeError(stderr.read())

                def tool(name, args):
                    reply = send("tools/call", {"name": name, "arguments": args})
                    if reply.get("isError"):
                        raise RuntimeError(reply["content"])
                    for item in reply["content"]:
                        if item.get("type") == "text" and item["text"].startswith("{"):
                            return json.loads(item["text"])
                    raise RuntimeError(reply)

                variants = [
                    ("unscoped", {}, (2, 3)),
                    ("extension", {"ext": ["rs"]}, (1, 2)),
                    ("directory", {"dir": str(folder)}, (2, 3)),
                ]
                measurements = {name: [] for name, _, _ in variants}
                first = {}
                try:
                    send("initialize", {"protocolVersion": "2025-03-26", "capabilities": {},
                                        "clientInfo": {"name": "issue397", "version": "1"}})
                    send("notifications/initialized", {}, notify=True)
                    deadline = time.monotonic() + 180
                    while True:
                        info = tool("xray_info", {})
                        if any(index.get("type") == "content" and index.get("files") == size
                               and "status" not in index for index in info["indexes"]):
                            break
                        if time.monotonic() >= deadline:
                            raise RuntimeError(info)
                        time.sleep(0.25)
                    for iteration in range(10 + samples):
                        for name, filters, counts in variants[iteration % 3:] + variants[:iteration % 3]:
                            args = dict(terms=["rareexacttoken"], substring=False, countOnly=True, **filters)
                            start = time.perf_counter_ns()
                            output = tool("xray_grep", args)
                            elapsed = (time.perf_counter_ns() - start) / 1e6
                            s = output["summary"]
                            if (s["totalFiles"], s["totalOccurrences"]) != counts:
                                raise RuntimeError(f"{name}: expected counts {counts}, got {output}")
                            if s["scope"]["indexFiles"] != size or "files" in output:
                                raise RuntimeError(f"{name}: expected count-only output for {size} files, got {output}")
                            if filters:
                                scoped_files = size // 2 if name == "extension" else min(size, 1000)
                                expected = {
                                    "matchedFiles": scoped_files, "indexedFiles": scoped_files,
                                    "unindexedFiles": 0, "extensions": [],
                                }
                                if output["coverage"] != expected:
                                    raise RuntimeError(f"{name}: expected coverage {expected}, got {output}")
                            if iteration == 0:
                                first[name] = elapsed
                            if iteration >= 10:
                                measurements[name].append((s["searchTimeMs"], s["scope"]["resolutionMs"],
                                                           elapsed, s["scope"].get("cacheHit", False)))
                    memory = tool("xray_info", {})["memoryEstimate"]
                finally:
                    timeout.cancel()
                    server.stdin.close()
                    try:
                        server.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        server.kill()
                        server.wait()
                def summarize(values):
                    return [
                        [statistics.median(column), sorted(column)[math.ceil(samples * .95) - 1]]
                        for column in zip(*(row[:3] for row in values))
                    ] + [sum(row[3] for row in values)]

                return {"size": size, "samples": samples,
                        "metrics": "search/scope/roundtrip ms, median/p95, cache hits",
                        "firstRoundTripMs": first,
                        **{name: summarize(rows) for name, rows in measurements.items()},
                        "memory": memory}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--sizes", type=int, nargs="+", choices=(1000, 10000, 100000),
                        default=[1000, 10000, 100000])
    parser.add_argument("--samples", type=int, default=51)
    parser.add_argument("--gate", action="store_true")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    if args.gate and 100000 not in args.sizes:
        parser.error("--gate requires the 100000-file fixture")
    passed = True
    for size in args.sizes:
        result = measure(args.binary.resolve(strict=True), size, args.samples)
        if size == 100000:
            ext, full = result["extension"][0][0], result["unscoped"][0][0]
            passed = ext < 5 and ext < 10 * full
            result.update(extensionRatio=ext / full, passed=passed)
        print(json.dumps(result), flush=True)
    if args.gate and not passed:
        raise SystemExit(1)
