#!/usr/bin/env python3
"""Print domains.txt as an AdGuard filter: python scripts/adguard.py > blitz-adblock.txt"""
from pathlib import Path

lines = (Path(__file__).resolve().parent.parent / "domains.txt").read_text("utf-8").splitlines()
hosts = {line.strip() for line in lines if line.strip() and not line.startswith("#")}


def covered(host):
    """||example.com^ also blocks every subdomain, so those need no rule."""
    labels = host.split(".")
    return any(".".join(labels[i:]) in hosts for i in range(1, len(labels)))


rules = sorted(f"||{host}^" for host in hosts if not covered(host))
print("! Title: Blitz AdBlocker")
print("! Description: Ad networks used by the Blitz app")
print("! Homepage: https://github.com/starkayc/BlitzAdBlocker")
print("! Expires: 1 day")
print(f"! Rules: {len(rules)}")
print("\n".join(rules))
