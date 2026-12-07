#!/usr/bin/env python3
"""Report locked package changes against a base revision.

Compare the (name, version, source) package identities in the working-tree
Cargo.lock against the base. The report includes packages for non-Linux
targets, since Cargo's lockfile is not limited to the current target. Changes
to dependency edges and checksums are not reported.

Usage:
    python3 tools/check_lockfile_drift.py [REPO_ROOT] [--base BASE]

BASE resolution order: the --base flag, the KVIST_LOCK_BASE environment
variable, or the KVIST_BASE_SHA environment variable. Package changes are
informational: the report succeeds whether or not packages changed.
"""

import argparse
import os
import re
import subprocess
import sys
from collections import Counter

LOCKFILE = "Cargo.lock"
REPORT_LIMIT = 25

PACKAGE = re.compile(r"\[\[package\]\]\s*\n((?:[^\n]+\n)*)")
NAME = re.compile(r'^name = "([^"]+)"\s*\n', re.MULTILINE)
VERSION = re.compile(r'^version = "([^"]+)"\s*\n', re.MULTILINE)
SOURCE = re.compile(r'^source = "([^"]+)"\s*\n', re.MULTILINE)


def parse_packages(text):
    """Return a Counter of (name, version, source) triples from a lockfile."""
    packages = Counter()
    for block in PACKAGE.findall(text):
        name = NAME.search(block)
        version = VERSION.search(block)
        source = SOURCE.search(block)
        if not name or not version:
            raise ValueError("malformed package block: " + block.strip()[:120])
        packages[(name.group(1), version.group(1), source.group(1) if source else "")] += 1
    return packages


def base_revision(base):
    """Resolve BASE to a revision visible to `git show` in the repository."""
    if base:
        return base
    for variable in ("KVIST_LOCK_BASE", "KVIST_BASE_SHA"):
        value = os.environ.get(variable)
        if value:
            return value
    raise EnvironmentError(
        "no base revision: pass --base, or set KVIST_LOCK_BASE "
        "or KVIST_BASE_SHA"
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "repo_root",
        nargs="?",
        default=".",
        help="repository root containing Cargo.lock (default: current directory)",
    )
    parser.add_argument("--base", help="base revision to compare against")
    args = parser.parse_args(argv)

    lock_path = os.path.join(args.repo_root, LOCKFILE)
    try:
        with open(lock_path, encoding="utf-8") as source:
            current = parse_packages(source.read())
    except OSError as error:
        print("error: cannot read {}: {}".format(lock_path, error), file=sys.stderr)
        return 1
    except ValueError as error:
        print("error: {}: {}".format(lock_path, error), file=sys.stderr)
        return 1

    try:
        base = base_revision(args.base)
        result = subprocess.run(
            ["git", "-C", args.repo_root, "show", "{}:{}".format(base, LOCKFILE)],
            capture_output=True,
            text=True,
        )
    except EnvironmentError as error:
        print("error: {}".format(error), file=sys.stderr)
        return 1
    if result.returncode != 0:
        print(
            "error: cannot read {} at {}: {}".format(
                LOCKFILE, base, result.stderr.strip()
            ),
            file=sys.stderr,
        )
        return 1

    try:
        baseline = parse_packages(result.stdout)
    except ValueError as error:
        print("error: {} at {}: {}".format(LOCKFILE, base, error), file=sys.stderr)
        return 1

    added = current - baseline
    removed = baseline - current
    if not added and not removed:
        print(
            "lockfile report: {} locked packages unchanged against {}".format(
                len(current), base
            )
        )
        return 0

    print("lockfile report: locked package changes against {}:".format(base))
    for label, changes in (("added", added), ("removed", removed)):
        entries = sorted(changes.elements())
        for entry in entries[:REPORT_LIMIT]:
            source = " ({})".format(entry[2]) if entry[2] else ""
            print(
                "  {label} {name} {version}{source}".format(
                    label=label, name=entry[0], version=entry[1], source=source
                )
            )
        if len(entries) > REPORT_LIMIT:
            print("  {} and {} more".format(label, len(entries) - REPORT_LIMIT))
    return 0


if __name__ == "__main__":
    sys.exit(main())
