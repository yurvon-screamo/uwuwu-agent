#!/usr/bin/env python3
"""Regenerate the «Эталоны дизайна» blocks in feature docs from design-references.toml.

The state-to-reference table (`design-references.toml`, задача #2419) is the
only input: for each feature this script rewrites the block between the
`references:generated` markers in `features/<feature>.md` with the distinct
reference screens of the feature's states (inventory order, images once).
Run it after editing the table or re-syncing design/:

    python3 server/ui/tests/documentation/generate_design_references.py
    python3 server/ui/tests/documentation/generate_design_references.py --check

`--check` writes nothing and exits non-zero when a block drifts from the
table. The `doc_contract` test re-checks the same binding semantically.
"""

from __future__ import annotations

import json
import sys
import tomllib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
START = "<!-- references:generated -->"
END = "<!-- /references:generated -->"
LINK_PREFIX = "../../../../../design/"


def load_toml(path: Path) -> dict:
    with path.open("rb") as fh:
        return tomllib.load(fh)


def load_titles() -> dict[str, str]:
    manifest = json.loads((ROOT / "design" / "manifest.json").read_text(encoding="utf-8"))
    return {v["png"]: v["title"] for v in manifest["screens"].values() if v.get("png")}


def collect_references() -> dict[str, list[str]]:
    inventory = load_toml(HERE / "inventory.toml")["state"]
    table = {row["id"]: row for row in load_toml(HERE / "design-references.toml")["state"]}
    features: dict[str, list[str]] = {}
    for state in inventory:
        bucket = features.setdefault(state["feature"], [])
        for path in table.get(state["id"], {}).get("references") or []:
            if path not in bucket:
                bucket.append(path)
    return features


def render_block(paths: list[str], titles: dict[str, str]) -> str:
    lines = ["## Эталоны дизайна", ""]
    if not paths:
        lines.append("Эталоны ещё не заполнены в таблице соответствий (`design-references.toml`).")
    for path in paths:
        title = titles.get(path) or Path(path).stem
        lines.append(f"![{title}]({LINK_PREFIX}{path})")
    return "\n".join(lines)


def feature_blocks() -> dict[str, str]:
    titles = load_titles()
    return {feature: render_block(paths, titles)
            for feature, paths in collect_references().items()}


def render(readme: Path, block: str) -> str:
    text = readme.read_text(encoding="utf-8")
    if START not in text or END not in text:
        raise SystemExit(f"нет маркеров references:generated в {readme}")
    head, _, rest = text.partition(START)
    _, _, tail = rest.partition(END)
    return f"{head}{START}\n{block}\n{END}{tail}"


def main() -> int:
    check = "--check" in sys.argv
    drift = []
    for feature, block in sorted(feature_blocks().items()):
        readme = HERE / "features" / f"{feature}.md"
        expected = render(readme, block)
        if check:
            if readme.read_text(encoding="utf-8") != expected:
                drift.append(feature)
        else:
            readme.write_text(expected, encoding="utf-8")
            print(f"updated {readme}")
    if drift:
        print(f"блок эталонов отстал от таблицы: {', '.join(drift)}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
