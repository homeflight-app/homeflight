"""Checks spec/vectors against spec/cddl and decrypts the age vectors with the age and rage CLIs.

Usage: python3 -I tools/vectorgen/check.py [--cddl BIN] [--age BIN] [--rage BIN]

Every accept vector (and every embedded part) must validate against its CDDL rule. For reject
vectors the CDDL result is only reported: many of them break a rule CDDL cannot express.
"""

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ORDER = ["common", "identity", "envelope", "control", "pairing", "relay", "push"]
HOME = Path.home()


def expand_signed(text: str) -> str:
    """Instantiates the generic signed<T> as one plain rule per T.

    cddl 0.10.7 validates nested generics wrongly (the inner signed<prekey> of a card is
    checked as a card), so the check uses this equivalent expansion of the schema.
    """
    generic = re.compile(r"signed<T> = \[\s*body: bstr \.cbor T,\s*sig: ed25519-sig,\s*\]")
    assert generic.search(text), "signed<T> definition changed; update expand_signed"
    text = generic.sub("", text)
    names = sorted(set(re.findall(r"signed<([\w-]+)>", text)))
    text = re.sub(r"signed<([\w-]+)>", r"signed-of-\1", text)
    return text + "".join(f"\nsigned-of-{n} = [body: bstr .cbor {n}, sig: ed25519-sig]" for n in names) + "\n"


def schema(tmp: Path, rule: str, cache: dict) -> Path:
    if rule not in cache:
        text = expand_signed(f"root = {rule}\n" + "".join((ROOT / "spec/cddl" / f"{n}.cddl").read_text() for n in ORDER))
        path = tmp / f"{rule}.cddl"
        path.write_text(text)
        cache[rule] = path
    return cache[rule]


def cddl_ok(cddl: str, tmp: Path, rule: str, data: bytes, cache: dict) -> bool:
    item = tmp / "item.cbor"
    item.write_bytes(data)
    out = subprocess.run([cddl, "validate", "--cddl", str(schema(tmp, rule, cache)), "--cbor", str(item)],
                         capture_output=True, text=True)
    return "is successful" in out.stdout + out.stderr


def decrypt(tool: str, tmp: Path, identity: str, ct: bytes) -> bytes | None:
    (tmp / "id.txt").write_text(identity + "\n")
    (tmp / "ct.age").write_bytes(ct)
    out = subprocess.run([tool, "-d", "-i", str(tmp / "id.txt"), str(tmp / "ct.age")], capture_output=True)
    return out.stdout if out.returncode == 0 else None


PAIRS = [("age_object", "plaintext"), ("age_object", "padded_plaintext"), ("age_object", "wake_body"),
         ("chunk_object_1", "body_plaintext")]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--cddl", default=str(HOME / ".cache/cddl/bin/cddl"))
    ap.add_argument("--age", default=str(HOME / ".cache/age-go/age/age"))
    ap.add_argument("--rage", default=str(HOME / ".cache/rage/bin/rage"))
    args = ap.parse_args()
    if subprocess.run([str(ROOT / "scripts/check-sizes")]).returncode != 0:
        return 1
    tools = [t for t in (args.age, args.rage) if os.access(t, os.X_OK)]
    failures, cache = [], {}
    counts = {"cddl_accept": 0, "cddl_reject_seen": 0, "cddl_reject_passes": 0, "age": 0}
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d)
        for f in sorted((ROOT / "spec/vectors").glob("*.json")):
            for v in json.loads(f.read_text())["vectors"]:
                name = f"{f.stem}/{v['name']}"
                items = [(v["cddl"], v["cbor"])] if v.get("cddl") and v.get("cbor") else []
                items += [(p["cddl"], p["cbor"]) for p in v.get("parts", [])]
                results = [(rule, cddl_ok(args.cddl, tmp, rule, bytes.fromhex(hx), cache)) for rule, hx in items]
                if v["expect"] == "accept":
                    counts["cddl_accept"] += len(results)
                    failures += [f"{name}: does not validate as {rule}" for rule, good in results if not good]
                elif results and all(good for _, good in results):
                    counts["cddl_reject_passes"] += 1
                    print(f"note: {name}: valid CDDL ({results[0][0]}); rejected by a rule CDDL cannot express")
                elif results:
                    counts["cddl_reject_seen"] += 1
                o = {**v["inputs"], **v.get("outputs", {})}
                ident = o.get("age_identity")
                for ct_key, pt_key in PAIRS:
                    if ident and ct_key in o and pt_key in o:
                        for tool in tools:
                            counts["age"] += 1
                            got = decrypt(tool, tmp, ident, bytes.fromhex(o[ct_key]))
                            if got != bytes.fromhex(o[pt_key]):
                                failures.append(f"{name}: {Path(tool).name} does not decrypt {ct_key} to {pt_key}")
                if v["expect"] == "reject" and ident and "age_object" in o:
                    for tool in tools:
                        counts["age"] += 1
                        if decrypt(tool, tmp, ident, bytes.fromhex(o["age_object"])) is not None:
                            failures.append(f"{name}: {Path(tool).name} decrypts a ciphertext that must fail")
    print(f"age tools: {', '.join(tools) or 'none'}")
    print(json.dumps(counts))
    for x in failures:
        print("FAIL", x)
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
