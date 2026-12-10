#!/usr/bin/env python3
"""Sync the shared Blad test-support module to every consumer target.

`blad/tests/common/mod.rs` is the single source of truth for the
load-tolerant wait budgets, the timeout classification tag, and the
grace-poll behavior used across the Blad integration suites. Test targets
that live outside `blad/tests` (for example the external contract suite in
`tests/blad`) include a synced copy; run this script after editing the
source of truth.
"""

import pathlib
import sys

REPO = pathlib.Path(__file__).resolve().parent.parent
SOURCE = REPO / "blad" / "tests" / "common" / "mod.rs"
CONSUMERS = [
    REPO / "tests" / "blad" / "common" / "mod.rs",
]


def main() -> int:
    source = SOURCE.read_text(encoding="utf-8")
    for consumer in CONSUMERS:
        consumer.parent.mkdir(parents=True, exist_ok=True)
        consumer.write_text(source, encoding="utf-8")
        print(f"synced {SOURCE} -> {consumer.relative_to(REPO)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
