#!/usr/bin/env python3
"""Validate product versions before building or releasing artifacts."""

import argparse
import json
import re
import sys
import tomllib
from pathlib import Path


VERSION_PATTERN = re.compile(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)")


def validate_version(repo_root: Path, tag: str | None = None) -> str:
    with (repo_root / "Cargo.toml").open("rb") as manifest:
        cargo_version = tomllib.load(manifest)["workspace"]["package"]["version"]
    with (repo_root / "crates/gui/src-tauri/tauri.conf.json").open(encoding="utf-8") as config:
        tauri_version = json.load(config)["version"]

    if not isinstance(cargo_version, str) or VERSION_PATTERN.fullmatch(cargo_version) is None:
        raise ValueError("Cargo workspace version must be a stable MAJOR.MINOR.PATCH version")
    if tauri_version != cargo_version:
        raise ValueError("Cargo workspace and Tauri product versions do not match")
    if tag is not None and tag != f"v{cargo_version}":
        raise ValueError("Release tag must exactly match v followed by the product version")
    return cargo_version


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", help="Require the tag to match the product version")
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1]
    try:
        print(validate_version(root, args.tag))
    except (ValueError, OSError, KeyError, TypeError) as error:
        print(f"Release validation failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
