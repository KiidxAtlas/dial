#!/usr/bin/env python3
"""Announce a published stable release in the community Discord's #change-logs channel.

The message body is the tag's curated CHANGELOG section, selected by the same rule the GitHub
release uses (`release-policy.py notes`). The webhook URL is read from DISCORD_RELEASE_WEBHOOK, or
asked for without echo when run from a terminal, and is never printed. `--dry-run` prints the
payload instead of sending it.

Used by the release workflow for each new latest release and by `announce-release.yml` to
announce (or re-announce) one that is already published.
"""
import argparse
import getpass
import importlib.util
import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
_spec = importlib.util.spec_from_file_location("release_policy", Path(__file__).with_name("release-policy.py"))
release_policy = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(release_policy)

# Discord caps an embed description at 4096 characters; leave room for the link to the full notes.
DESCRIPTION_LIMIT = 3900
WEBHOOK_PREFIXES = ("https://discord.com/api/webhooks/", "https://discordapp.com/api/webhooks/")


def release_url(repo, tag):
    return f"https://github.com/{repo}/releases/tag/{tag}"


def announcement(tag, notes, repo):
    """Build the webhook payload; long notes are cut at a line boundary and link to the release."""
    url = release_url(repo, tag)
    notes = notes.strip()
    if len(notes) > DESCRIPTION_LIMIT:
        cut = notes[:DESCRIPTION_LIMIT]
        if "\n" in cut:
            cut = cut.rsplit("\n", 1)[0]
        notes = f"{cut.rstrip()}\n\n…[full release notes]({url})"
    return {
        "username": "Dial Releases",
        # Release notes may contain @-like text; never ping anyone.
        "allowed_mentions": {"parse": []},
        "embeds": [{
            "title": f"Dial {tag} is out",
            "url": url,
            "color": 0xF0883E,
            "description": notes or "See the release page for details.",
            "footer": {"text": "Upgrade with: dial update"},
        }],
    }


def send(webhook, payload):
    request = urllib.request.Request(
        webhook,
        data=json.dumps(payload).encode("utf-8"),
        # Discord's edge rejects urllib's default user agent.
        headers={"Content-Type": "application/json", "User-Agent": "dial-release-announcer (github.com/KiidxAtlas/dial)"},
        method="POST",
    )
    with urllib.request.urlopen(request, timeout=30) as response:
        return response.status


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("tag", help="stable release tag, for example v0.4.12")
    parser.add_argument("--changelog", type=Path, default=ROOT / "CHANGELOG.md")
    parser.add_argument("--repo", default=os.environ.get("GITHUB_REPOSITORY") or "KiidxAtlas/dial")
    parser.add_argument("--dry-run", action="store_true", help="print the payload instead of posting it")
    args = parser.parse_args(argv)
    try:
        notes = release_policy.release_notes(args.tag, args.changelog.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        parser.error(str(error))
    payload = announcement(args.tag, notes, args.repo)
    if args.dry_run:
        print(json.dumps(payload, indent=2, ensure_ascii=False))
        return 0
    webhook = os.environ.get("DISCORD_RELEASE_WEBHOOK", "").strip()
    if not webhook and sys.stdin.isatty():
        webhook = getpass.getpass("Discord webhook URL (input hidden): ").strip()
    if not webhook:
        print("announce: DISCORD_RELEASE_WEBHOOK is not set", file=sys.stderr)
        return 2
    if not webhook.startswith(WEBHOOK_PREFIXES):
        print("announce: DISCORD_RELEASE_WEBHOOK is not a Discord webhook URL", file=sys.stderr)
        return 2
    try:
        status = send(webhook, payload)
    except urllib.error.HTTPError as error:
        # The URL embeds the webhook token, so report only the status and Discord's reason.
        print(f"announce: Discord refused the post: HTTP {error.code} {error.read(500).decode(errors='replace')}",
              file=sys.stderr)
        return 1
    except urllib.error.URLError as error:
        print(f"announce: could not reach Discord: {error.reason}", file=sys.stderr)
        return 1
    print(f"announce: posted {args.tag} to Discord (HTTP {status})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
