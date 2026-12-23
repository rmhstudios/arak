#!/usr/bin/env python3
"""Prints the licence of every crate that ends up in Arak for the Mac."""

import json
import pathlib
import subprocess

TARGET = "aarch64-apple-darwin"
NAMES = ("license", "licence", "copying", "notice", "unlicense")


def main() -> None:
    meta = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", TARGET]
        )
    )
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

    # Only what is linked in: not build scripts or test helpers.
    seen: set[str] = set()
    queue = [i for i, p in packages.items() if p["name"] == "arak"]
    while queue:
        node = queue.pop()
        if node in seen:
            continue
        seen.add(node)
        for dep in nodes[node]["deps"]:
            if any(kind["kind"] is None for kind in dep["dep_kinds"]):
                queue.append(dep["pkg"])

    for package in sorted((packages[i] for i in seen), key=lambda p: p["name"]):
        if package["name"] in ("arak", "arak-core"):
            continue
        print("=" * 78)
        print(f"{package['name']} {package['version']}  ({package['license'] or 'see below'})")
        print(package["repository"] or "")
        print()
        folder = pathlib.Path(package["manifest_path"]).parent
        for file in sorted(folder.iterdir()):
            if file.is_file() and file.name.lower().startswith(NAMES):
                print(file.read_text(encoding="utf-8", errors="replace").strip())
                print()


if __name__ == "__main__":
    main()
