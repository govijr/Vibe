#!/usr/bin/env python3
"""Export gx waitlist addresses from the labeled AgentMail inbox to CSV."""

import argparse
import csv
import json
import os
from pathlib import Path
import re
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen


INBOX = "wanderinglawyer883@agentmail.to"
API = "https://api.agentmail.to/v0"
WAITLIST_SUBJECT = re.compile(r"^gx waitlist:\s*(.+?)\s*$", re.IGNORECASE)


def messages(api_key: str, inbox: str):
    page_token = None
    while True:
        query = {"limit": 100}
        if page_token:
            query["page_token"] = page_token
        url = f"{API}/inboxes/{quote(inbox, safe='')}/messages?{urlencode(query)}"
        request = Request(url, headers={"Authorization": f"Bearer {api_key}", "Accept": "application/json"})
        with urlopen(request, timeout=30) as response:
            page = json.load(response)
        yield from page.get("messages", [])
        page_token = page.get("next_page_token")
        if not page_token:
            return


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--inbox", default=INBOX, help="AgentMail inbox ID")
    parser.add_argument("--output", default="waitlist.csv", help="CSV output path (default: waitlist.csv)")
    args = parser.parse_args()

    api_key = os.environ.get("AGENTMAIL_API_KEY")
    if not api_key:
        parser.error("set AGENTMAIL_API_KEY in your shell first")

    emails: set[str] = set()
    for message in messages(api_key, args.inbox):
        match = WAITLIST_SUBJECT.match(message.get("subject", ""))
        if match:
            email = match.group(1).strip().casefold()
            if "@" in email:
                emails.add(email)

    output = Path(args.output)
    with output.open("w", newline="", encoding="utf-8") as file:
        writer = csv.writer(file)
        writer.writerow(["email"])
        writer.writerows([email] for email in sorted(emails))
    print(f"Exported {len(emails)} unique addresses to {output}")


if __name__ == "__main__":
    main()
