#!/usr/bin/env python3
"""Make a personal gx invite link for everyone in the waitlist CSV.

Reads INVITE_SECRET from the shell or site/.env. It must match the website's
(see "Invites" in RELEASING.md). Doesn't send any email.

The output holds email addresses and working links, so keep it private. To block
someone, add their id from it to the website's INVITE_BLOCKED.
"""

import argparse
import base64
import csv
import hashlib
import hmac
import os
from pathlib import Path
import time
from urllib.parse import urlsplit

SITE = Path(__file__).resolve().parent.parent


def read_secret() -> str:
    secret = os.environ.get("INVITE_SECRET", "")
    env = SITE / ".env"
    if not secret and env.is_file():
        for line in env.read_text(encoding="utf-8").splitlines():
            name, _, value = line.partition("=")
            if name.strip() == "INVITE_SECRET":
                secret = value.strip().strip("\"'")
    return secret.strip()


def encode(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def sign(secret: str, message: str) -> bytes:
    return hmac.new(secret.encode(), message.encode(), hashlib.sha256).digest()


def invite(secret: str, email: str, expires: int) -> tuple[str, str]:
    """An id for this address, and the token api/invite.ts checks."""
    person = encode(sign(secret, f"gx-id-v1.{email}")[:12])
    return person, f"{person}.{expires}.{encode(sign(secret, f'gx-invite-v1.{person}.{expires}'))}"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--site", required=True, help="the live website, such as https://example.com")
    parser.add_argument("--days", type=int, default=60, help="days until the links expire (default: 60)")
    parser.add_argument("--input", type=Path, default=SITE / "waitlist.csv", help="CSV with an email column")
    parser.add_argument("--output", type=Path, default=SITE / "invites.csv", help="where to write the links")
    args = parser.parse_args()

    site = urlsplit(args.site)
    if not site.hostname or site.path.strip("/") or site.query or site.fragment:
        parser.error("--site must be just the website's address, such as https://example.com")
    if site.scheme != "https" and not (site.scheme == "http" and site.hostname == "localhost"):
        parser.error("--site must start with https://")
    if not 1 <= args.days <= 365:
        parser.error("--days must be from 1 to 365")
    if args.output.exists():
        parser.error(f"{args.output} already exists; move it or choose another --output")
    secret = read_secret()
    if len(secret) < 32:
        parser.error("INVITE_SECRET is missing or shorter than 32 characters; see RELEASING.md")

    with args.input.open(newline="", encoding="utf-8-sig") as file:
        emails = sorted({(row.get("email") or "").strip().casefold() for row in csv.DictReader(file)} - {""})
    if not emails:
        parser.error(f"no addresses found in the email column of {args.input}")

    expires = int(time.time()) + args.days * 24 * 60 * 60
    # Only this user can read the file, from the moment it exists.
    descriptor = os.open(args.output, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with open(descriptor, "w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["email", "id", "link"])
        for email in emails:
            person, token = invite(secret, email, expires)
            # What follows "#" stays in the browser, out of page requests and logs.
            writer.writerow([email, person, f"{site.scheme}://{site.netloc}/invite#{token}"])
    print(f"Wrote {len(emails)} invite links to {args.output}")


if __name__ == "__main__":
    main()
