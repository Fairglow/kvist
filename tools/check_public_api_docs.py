#!/usr/bin/env python3
"""Build the locked public reference and prevent new missing-docs debt."""

import collections
import json
import os
from pathlib import Path
import subprocess
import sys


# Existing Linux workspace warnings; remove each entry after its API backfill.
MISSING_DOCS_LIMIT = {
    "kvist-galla": 179,
    "kvist-maerg": 305,
    "kvist-roetter": 26,
    "kvist-sav": 312,
    "kvist-skott": 116,
}


def main():
    root = Path(__file__).resolve().parents[1]
    metadata = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--offline", "--locked", "--no-deps", "--format-version", "1"],
        cwd=root,
    ))
    workspace = set(metadata["workspace_members"])
    packages = {package["id"]: package for package in metadata["packages"]
                if package["id"] in workspace}
    flags = "\x1f".join([
        "--force-warn", "missing_docs",
        "-D", "rustdoc::broken_intra_doc_links",
        "-D", "rustdoc::private_intra_doc_links",
    ])
    missing = collections.defaultdict(list)
    with subprocess.Popen(
        ["cargo", "doc", "--offline", "--locked", "--workspace", "--all-features", "--lib",
         "--message-format=json"],
        cwd=root,
        env={**os.environ, "CARGO_ENCODED_RUSTDOCFLAGS": flags},
        stdout=subprocess.PIPE,
        text=True,
    ) as cargo:
        for line in cargo.stdout:
            event = json.loads(line)
            if event["reason"] != "compiler-message":
                continue
            diagnostic = event["message"]
            if event["package_id"] not in packages:
                if diagnostic["level"] == "error":
                    print(diagnostic["rendered"], file=sys.stderr, end="")
                continue
            code = diagnostic.get("code") or {}
            if code.get("code") == "missing_docs":
                missing[event["package_id"]].append(diagnostic["rendered"])
            else:
                print(diagnostic["rendered"], file=sys.stderr, end="")
        if cargo.wait():
            return 1

    failed = False
    doc_dir = Path(metadata["target_directory"]) / "doc"
    for package_id, package in packages.items():
        name = package["name"]
        diagnostics = missing[package_id]
        limit = MISSING_DOCS_LIMIT.get(name, 0)
        if len(diagnostics) != limit:
            print(f"{name}: {len(diagnostics)} missing-docs warnings, expected {limit}. "
                  "Document new items; lower the allowance when removing existing debt.",
                  file=sys.stderr)
            print("".join(diagnostics), file=sys.stderr, end="")
            failed = True
        manifest_dir = Path(package["manifest_path"]).parent
        for target in package["targets"]:
            if not set(target["kind"]) & {"lib", "proc-macro"}:
                continue
            index = f"{target['name']}/index.html"
            contract = manifest_dir / "CONTRACT.md"
            relative_doc = Path(os.path.relpath(root / "target/doc" / index, manifest_dir))
            if not (doc_dir / index).is_file() or not contract.is_file() or (
                f"]({relative_doc.as_posix()})" not in contract.read_text(encoding="utf-8")
            ):
                print(f"{name}: missing generated {index} or its link in {contract.relative_to(root)}",
                      file=sys.stderr)
                failed = True
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
