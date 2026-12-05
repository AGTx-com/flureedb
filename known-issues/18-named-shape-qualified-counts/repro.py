"""Reproduce named-shape bugs 18 and 19 over HTTP, using only generic RDF.

Usage: python3 -I repro.py <fluree-binary> [18|19|both]
Exit 0: all semantic expectations hold; 1: reproduced mismatches; 2: harness error.
Each run starts and removes its own in-memory server. No application data is used.
"""

import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import time

PREFIXES = """PREFIX sh: <http://www.w3.org/ns/shacl#>
PREFIX xsd: <http://www.w3.org/2001/XMLSchema#>
PREFIX ex: <urn:example:>
PREFIX f: <https://ns.flur.ee/db#>
"""


def run(binary, selection):
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]

    def request(path, body=None, content_type="application/json"):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
        try:
            conn.request("GET" if body is None else "POST", path, body,
                         {"Content-Type": content_type})
            response = conn.getresponse()
            return response.status, response.read().decode()
        finally:
            conn.close()

    def update(ledger, data):
        return request("/v1/fluree/update?ledger=" + ledger,
                       PREFIXES + "INSERT DATA { " + data + " }",
                       "application/sparql-update")

    def require_success(result):
        status, body = result
        if status not in (200, 201):
            raise RuntimeError(f"setup failed: HTTP {status}: {body}")

    def setup(ledger, shapes):
        require_success(request("/v1/fluree/create", json.dumps({"ledger": ledger})))
        require_success(update(ledger, "GRAPH <urn:example:shapes> { " + shapes + " }"))
        require_success(update(ledger, """
            ex:unit ex:inScheme ex:roles .
            ex:total ex:inScheme ex:roles .
            ex:fixed ex:inScheme ex:types .
            GRAPH <urn:fluree:""" + ledger + """#config> {
              ex:config a f:LedgerConfig ; f:shaclDefaults ex:validation .
              ex:validation f:shaclEnabled true ; f:validationMode f:ValidationReject ;
                f:shapesSource [ a f:GraphRef ;
                  f:graphSource [ f:graphSelector <urn:example:shapes> ] ] .
            }
        """))

    results = []

    def check(ledger, label, data, expected):
        status, body = update(ledger, data)
        actual = "pass" if status == 200 else "reject" if "SHACL" in body else "error"
        if actual == "error":
            raise RuntimeError(f"{label}: HTTP {status}: {body}")
        results.append({"case": label, "expected": expected, "actual": actual,
                        "matches": actual == expected})

    with tempfile.TemporaryDirectory(prefix="fluree-named-shapes-") as work:
        with open(Path(work) / "server.log", "w") as log:
            process = subprocess.Popen(
                [binary, "server", "run", "--memory", "--listen-addr", f"127.0.0.1:{port}"],
                cwd=work, env=dict(os.environ, NO_COLOR="1"), stdout=log, stderr=log)
            try:
                for _ in range(1200):
                    if process.poll() is not None:
                        raise RuntimeError("server exited: " + (Path(work) / "server.log").read_text())
                    try:
                        if request("/health")[0] == 200:
                            break
                    except OSError:
                        pass
                    time.sleep(0.05)
                else:
                    raise RuntimeError("server did not become ready within 60s: " + (Path(work) / "server.log").read_text())

                if selection in ("18", "both"):
                    for variant, qualifier, definition in [
                        ("named", "ex:RoleShape", "ex:RoleShape a sh:NodeShape ; sh:nodeKind sh:IRI ; sh:property [ sh:path ex:inScheme ; sh:hasValue ex:roles ] ."),
                        ("named-property-only", "ex:RoleShape", "ex:RoleShape a sh:NodeShape ; sh:property [ sh:path ex:inScheme ; sh:hasValue ex:roles ] ."),
                        ("inline", "[ sh:property [ sh:path ex:inScheme ; sh:hasValue ex:roles ] ]", ""),
                        ("inline-with-kind", "[ sh:nodeKind sh:IRI ; sh:property [ sh:path ex:inScheme ; sh:hasValue ex:roles ] ]", ""),
                    ]:
                        ledger = "count-" + variant + ":main"
                        setup(ledger, definition + f"""
                          ex:MaxShape a sh:NodeShape ; sh:targetClass ex:MaxOne ;
                            sh:property [ sh:path ex:kind ; sh:qualifiedMaxCount 1 ; sh:qualifiedValueShape {qualifier} ] .
                          ex:MinShape a sh:NodeShape ; sh:targetClass ex:MinTwo ;
                            sh:property [ sh:path ex:kind ; sh:qualifiedMinCount 2 ; sh:qualifiedValueShape {qualifier} ] .
                        """)
                        for label, target, values, expected in [
                            ("max: one role plus one non-role", "MaxOne", "ex:unit, ex:fixed", "pass"),
                            ("max: two roles", "MaxOne", "ex:unit, ex:total", "reject"),
                            ("min: one role plus one non-role", "MinTwo", "ex:unit, ex:fixed", "reject"),
                            ("min: two roles", "MinTwo", "ex:unit, ex:total", "pass"),
                        ]:
                            check(ledger, variant + " / " + label,
                                  f"ex:item{len(results)} a ex:{target} ; ex:kind {values} .", expected)

                if selection in ("19", "both"):
                    for variant, constraint in [
                        ("named-wrapper", "sh:node ex:DecimalOrText"),
                        ("named", "sh:or ( ex:Decimal ex:Text )"),
                        ("inline", "sh:or ( [ sh:datatype xsd:decimal ] [ sh:datatype xsd:string ] )"),
                        ("direct", "sh:node ex:Decimal"),
                    ]:
                        ledger = "literal-" + variant + ":main"
                        setup(ledger, f"""
                          ex:Decimal a sh:NodeShape ; sh:datatype xsd:decimal .
                          ex:Text a sh:NodeShape ; sh:datatype xsd:string .
                          ex:DecimalOrText a sh:NodeShape ; sh:or ( ex:Decimal ex:Text ) .
                          ex:ValueShape a sh:NodeShape ; sh:targetClass ex:Thing ;
                            sh:property [ sh:path ex:value ; {constraint} ] .
                        """)
                        for label, value, expected in [
                            ("decimal", '"20.0"^^xsd:decimal', "pass"),
                            ("text", '"hello"', "reject" if variant == "direct" else "pass"),
                            ("boolean", "true", "reject"),
                        ]:
                            check(ledger, variant + " / " + label,
                                  f"ex:item{len(results)} a ex:Thing ; ex:value {value} .", expected)
            finally:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)

    hasher = hashlib.sha256()
    with open(binary, "rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            hasher.update(chunk)
    digest = hasher.hexdigest()
    version = subprocess.run([binary, "--version"], capture_output=True, text=True, check=True).stdout.strip()
    wrong = sum(not row["matches"] for row in results)
    print(json.dumps({"version": version, "binary_sha256": digest,
                      "selection": selection, "results": results, "wrong_outcomes": wrong}, indent=2))
    return 1 if wrong else 0


if __name__ == "__main__":
    try:
        if len(sys.argv) not in (2, 3):
            raise ValueError("usage: repro.py <fluree-binary> [18|19|both]")
        choice = sys.argv[2] if len(sys.argv) == 3 else "both"
        if choice not in ("18", "19", "both"):
            raise ValueError("selection must be 18, 19 or both")
        sys.exit(run(str(Path(sys.argv[1]).resolve()), choice))
    except Exception as error:
        print(f"harness error: {error}", file=sys.stderr)
        sys.exit(2)
