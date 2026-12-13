"""Compare transaction and whole-graph SHACL targeting in a fresh CLI home.

Usage: python3 -I repro.py /path/to/fluree
"""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

PREFIXES = """
@prefix ex: <http://example.org/> .
@prefix sh: <http://www.w3.org/ns/shacl#> .
@prefix rdfs: <http://www.w3.org/2000/01/rdf-schema#> .
@prefix f: <https://ns.flur.ee/db#> .
"""
SEED = """
ex:PersonShape a sh:NodeShape ; sh:targetClass ex:Person ;
  sh:property [ sh:path ex:name ; sh:minCount 1 ; sh:maxLength 3 ] .
ex:Child rdfs:subClassOf ex:Person .
ex:Grandchild rdfs:subClassOf ex:Child .
GRAPH <urn:fluree:class-targets:main#config> {
  ex:config a f:LedgerConfig ; f:shaclDefaults ex:validation .
  ex:validation f:shaclEnabled true ; f:validationMode f:ValidationReject ;
    f:shapesSource [ a f:GraphRef ; f:graphSource [ f:graphSelector f:defaultGraph ] ] .
}
"""
DATA = """
GRAPH ex:graph-a {
  ex:descendant a ex:Grandchild ; ex:name "abc" .
  ex:unrelated a ex:Other .
  ex:Other rdfs:subClassOf ex:Person .
}
"""


def main(binary):
    with tempfile.TemporaryDirectory(prefix="fluree-class-targets-") as temp:
        root = Path(temp)
        env = dict(os.environ, FLUREE_HOME=str(root / "home"), NO_COLOR="1")

        def cli(*args):
            result = subprocess.run(
                [binary, "--direct", "--no-color", *args], cwd=root, env=env,
                text=True, capture_output=True, timeout=60,
            )
            return {"exit": result.returncode, "stdout": result.stdout.strip(),
                    "stderr": result.stderr.strip()}

        for args in [("init",), ("create", "class-targets")]:
            result = cli(*args)
            if result["exit"]:
                raise RuntimeError(result)
        seed = root / "seed.trig"
        seed.write_text(PREFIXES + SEED)
        result = cli("insert", "class-targets", "-f", str(seed))
        if result["exit"]:
            raise RuntimeError(result)
        data = root / "data.trig"
        data.write_text(PREFIXES + DATA)
        write = cli("insert", "class-targets", "-f", str(data))
        report = cli("validate", "class-targets", "--graph", "http://example.org/graph-a",
                     "--format", "jsonld")
        print(json.dumps({"write": write, "validate": report}, indent=2))
        if write["exit"]:
            raise RuntimeError("write unexpectedly refused")


if __name__ == "__main__":
    main(str(Path(sys.argv[1]).resolve()))
