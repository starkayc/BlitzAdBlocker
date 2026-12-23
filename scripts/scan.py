#!/usr/bin/env python3
"""Look for new third-party hosts in Blitz's web code.

The desktop app is a thin shell: its bundle holds no ad code. The ads come from
the web app it loads (blitzapp.gg/v<version>), so that is what this crawls.
Every host found is compared with domains.txt (blocked) and scripts/known-hosts.txt
(reviewed, not an ad). Anything in neither is new and needs a human look.

    python scripts/scan.py            report; exit 1 if there are new hosts
    python scripts/scan.py --accept   add the new hosts to known-hosts.txt
"""
import re
import sys
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from urllib.parse import urljoin, urlsplit

ROOT = Path(__file__).resolve().parent.parent
DOMAINS = ROOT / "domains.txt"
KNOWN = ROOT / "scripts" / "known-hosts.txt"
FEED = "https://blitz-main.blitz.gg/latest.yml"
PAGE = "https://blitzapp.gg/v{version}/lol/champions/overview"
# Blitz has always loaded ads through this one. If the crawl misses it, the crawl
# is broken or the ad setup changed; a clean result would mean nothing.
CANARY = "dn0qt3r0xannq.cloudfront.net"

URL_HOST = re.compile(r"""(?:https?:)?//([a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)*\.[a-z]{2,24})(?=[/"'`:?#\\\s]|$)""", re.I)
SCRIPT = re.compile(r"""["'`(]([^"'`()\s]+\.m?js)["'`)]""")


def fetch(url):
    request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0"})
    for attempt in range(3):
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                return response.read().decode("utf-8", "replace")
        except urllib.error.HTTPError as error:
            if error.code in (403, 404):
                return None  # a string that looked like a script path but is not one
            if attempt == 2:
                raise
        except OSError:
            if attempt == 2:
                raise


def crawl(page):
    """Return {host: script it was first seen in} for the page and all its scripts."""
    html = fetch(page)
    if html is None:
        sys.exit(f"error: {page} not found")
    start = [urljoin(page, path) for path in SCRIPT.findall(html)]
    # Only follow scripts under the app's own build directory.
    base = next((url.split("/_app/")[0] + "/_app/" for url in start if "/_app/" in url), None)
    if base is None:
        sys.exit("error: no app scripts on the page; Blitz changed its layout")

    hosts = {host.lower(): page for host in URL_HOST.findall(html)}
    seen = set()
    batch = {url for url in start if url.startswith(base)}
    with ThreadPoolExecutor(16) as pool:
        while batch:
            seen |= batch
            found = set()
            for url, text in zip(batch, pool.map(fetch, batch)):
                if text is None:
                    continue
                for host in URL_HOST.findall(text):
                    hosts.setdefault(host.lower(), url)
                for path in SCRIPT.findall(text):
                    target = path if path.startswith((".", "/", "http")) else base + path.removeprefix("_app/")
                    found.add(urljoin(url, target))
            batch = {url for url in found if url.startswith(base)} - seen
    return hosts, len(seen)


def read_list(path):
    lines = path.read_text("utf-8").splitlines() if path.exists() else []
    return {line.strip() for line in lines if line.strip() and not line.startswith("#")}


def main():
    version = re.search(r"^version:\s*([\w.-]+)", fetch(FEED) or "", re.M)
    if not version:
        sys.exit(f"error: no version in {FEED}")
    hosts, scripts = crawl(PAGE.format(version=version[1]))
    print(f"Blitz {version[1]}: {len(hosts)} hosts in {scripts} scripts")
    if CANARY not in hosts:
        sys.exit(f"error: {CANARY} not found; the crawl or the ad setup changed")

    blocked, known = read_list(DOMAINS), read_list(KNOWN)
    new = sorted(set(hosts) - blocked - known)
    if not new:
        print("no new hosts")
        return
    print(f"{len(new)} new hosts (ad host: add to domains.txt, otherwise to known-hosts.txt):")
    for host in new:
        print(f"  {host}  <- {urlsplit(hosts[host]).path.rsplit('/', 1)[-1]}")
    if "--accept" in sys.argv[1:]:
        header = "# Hosts in Blitz's web code that were reviewed and are not ads.\n"
        KNOWN.write_text(header + "\n".join(sorted(known | set(new))) + "\n", "utf-8", newline="\n")
        return
    sys.exit(1)


if __name__ == "__main__":
    main()
