"""Run the named-graph annotation fanout on a supplied CLI binary.

Usage: python3 -I repro.py /path/to/fluree [256 512 1024]
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time


def main(binary, sizes):
    binary = str(Path(binary).resolve())
    for n in sizes:
        with tempfile.TemporaryDirectory(prefix="annotation-fuel-") as tmp:
            root = Path(tmp)
            env = dict(os.environ, FLUREE_HOME=str(root / "home"), NO_COLOR="1",
                       RUST_LOG="fluree_db_query::annotation_edge_probe=debug")

            def cli(*args):
                return subprocess.run([binary, "--direct", "--no-color", *args],
                                      cwd=root, env=env, text=True,
                                      capture_output=True, timeout=180)

            for args in [("init",), ("create", "annotation-fuel")]:
                r = cli(*args)
                if r.returncode:
                    raise RuntimeError(r.stderr)
            data = root / "data.jsonld"
            data.write_text(json.dumps({"@context": {"ex": "http://example.org/"},
                "@graph": [{"@id": f"ex:s{i}", "@graph": "ex:graph",
                    "ex:edge": {"@id": "ex:object", "@annotation": {"@id": f"ex:a{i}"}}}
                    for i in range(n)]}))
            r = cli("insert", "annotation-fuel", "-f", str(data))
            if r.returncode:
                raise RuntimeError(r.stderr)
            query = root / "query.rq"
            query.write_text("PREFIX ex: <http://example.org/>\n"
                "SELECT (COUNT(?s) AS ?count) WHERE {\n"
                "VALUES ?driver { " + " ".join(map(str, range(n))) + " }\n"
                "?s ex:edge ?o ~ ?ann . }")
            for budget in [None, 20]:
                start = time.monotonic()
                r = cli("query", "annotation-fuel:main#http://example.org/graph", "-f", str(query), "--format", "json",
                        "--track", *([] if budget is None else ["--max-fuel", str(budget)]))
                if budget is None:
                    if r.returncode:
                        raise RuntimeError(r.stderr)
                    count = json.loads(r.stdout)["results"]["bindings"][0]["count"]["value"]
                    assert int(count) == n*n, (n, count)
                fuel = re.search(r"fuel ([0-9.]+)", r.stderr)
                # Paths are deliberately excluded from the public report.
                print(json.dumps({"size": n, "candidate_visits": n*n,
                    "expected_buffered_rows": n*n, "max_fuel": budget,
                    "charged_fuel": float(fuel[1]) if fuel else None,
                    "exit": r.returncode, "elapsed_ms": round((time.monotonic()-start)*1000, 3),
                    "result": r.stdout.strip(),
                    "diagnostics": [line for line in r.stderr.splitlines()
                        if re.search(r"fuel|swept|hash probe|Time:", line, re.I)]}), flush=True)


if __name__ == "__main__":
    main(sys.argv[1], list(map(int, sys.argv[2:])) or [256, 512, 1024])
