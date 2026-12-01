#!/usr/bin/env python3
"""Email people their personal gx invite links through AgentMail.

Without --send this only shows a preview: it sends nothing and uses no network.

    python3 scripts/send_invites.py                                # preview
    python3 scripts/send_invites.py --only you@example.com --send  # yourself first
    python3 scripts/send_invites.py --limit 10 --send              # the next 10 people

Reads invites.csv (from make_invites.py), the email in scripts/invite_email.txt,
and AGENTMAIL_API_KEY from the shell or site/.env. Nobody is emailed twice:
invites-sent.csv records every attempt before it's made, so keep that file. Put
anyone who unsubscribes in invites-skip.csv (an "email" column).
"""

from __future__ import annotations

import argparse
from collections import Counter
import csv
from datetime import datetime, timezone
import hashlib
import html
import json
import os
from pathlib import Path
import re
import sys
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlsplit
from urllib.request import HTTPRedirectHandler, Request, build_opener

try:
    import fcntl
except ImportError:
    raise SystemExit("This script needs macOS or Linux (it locks the send log)") from None

SITE = Path(__file__).resolve().parent.parent
TEMPLATE = Path(__file__).resolve().parent / "invite_email.txt"
INBOX = "hello@govvi.fun"
# Where sign-ups arrive (api/waitlist.ts and export_waitlist.py); never invited.
WAITLIST_INBOX = "wanderinglawyer883@agentmail.to"
API = "https://api.agentmail.to/v0"
EMAIL = re.compile(r"[^\s@,;<>\"]+@[^\s@,;<>\"]+\.[^\s@,;<>\"]+")
TOKEN = re.compile(r"([A-Za-z0-9_-]{16})\.([1-9]\d{9})\.[A-Za-z0-9_-]{43}")
# Domains that can never receive email; sending to them only causes bounces.
RESERVED = re.compile(r"(^|[@.])(example\.(com|net|org)|example|test|invalid|localhost)$")
FIELDS = ["time", "email", "status", "key", "detail"]
# Nobody in these states is emailed again.
DONE = {"sent", "rejected", "invalid"}
# AgentMail forgets idempotency keys 24 hours after a send. Stop trusting them sooner.
KEY_LIFETIME = 20 * 60 * 60
MIN_DAYS_LEFT = 7
# The email's look: the landing page's dark theme (src/index.css), which is its
# default. Email apps need inline styles and tables, and often don't pass styles
# down to what's inside, so every piece sets its own font and colour.
CARD = "Your gx invite is ready."
BUTTON = "Download gx"
PAPER, INK, RULE, ACCENT = "#10120f", "#ececea", "#262a24", "#f0915f"
# Lighter than the website's #737b6f, so small text is easier to read.
MUTED = "#8f978a"
# Email apps rarely load web fonts. These are the website's fallbacks.
FONT = "font-family:'Helvetica Neue',Helvetica,Arial,sans-serif"
STYLES = {
    "h1": f"margin:0 0 36px;{FONT};font-size:24px;line-height:1.2;font-weight:500;letter-spacing:-0.02em;text-align:center;color:{INK}",
    "h2": f"margin:40px 0 14px;{FONT};font-size:16px;line-height:1.4;font-weight:400;color:{MUTED}",
    "p": f"margin:0 0 16px;{FONT};font-size:16px;line-height:1.5;color:{INK}",
    "footer": f"margin:0;{FONT};font-size:13px;line-height:1.5;color:{MUTED}",
    "number": f"width:18px;padding:0 14px 12px 0;{FONT};font-size:16px;line-height:1.5;color:{MUTED}",
    "item": f"padding:0 0 12px;{FONT};font-size:16px;line-height:1.5;color:{MUTED}",
    "card": f"border:1px solid {RULE};border-radius:18px;border-collapse:separate",
    "card-icon": "padding:10px 0 10px 10px",
    "card-text": f"padding:10px 22px 10px 14px;{FONT};font-size:16px;line-height:1.4;color:{INK}",
    "hr": f"margin:40px 0 20px;border:0;border-top:1px solid {RULE}",
}
ATTEMPTS = 4
MAX_WAIT = 60
# Longer than this, and the plan you're confirming may be out of date.
CONFIRM_WITHIN = 30 * 60


class NoRedirects(HTTPRedirectHandler):
    """Following a redirect could hand the API key or an invite to another site."""

    def redirect_request(self, *args):
        return None


OPENER = build_opener(NoRedirects)


class Stop(Exception):
    """End the run; the message says why."""


def request(url: str, body: dict | None = None, headers: dict | None = None) -> tuple[int, dict, object]:
    """A JSON request. Returns the status, body and headers; raises OSError with no answer."""
    req = Request(
        url,
        data=None if body is None else json.dumps(body).encode(),
        headers={"Content-Type": "application/json", "Accept": "application/json", "User-Agent": "gx-invites", **(headers or {})},
    )
    try:
        with OPENER.open(req, timeout=30) as response:
            status, raw, reply_headers = response.status, response.read(), response.headers
    except HTTPError as error:
        with error:
            status, raw, reply_headers = error.code, error.read(), error.headers
    try:
        data = json.loads(raw)
    except ValueError:
        data = {}
    return status, data if isinstance(data, dict) else {}, reply_headers


def read_key() -> str:
    key = os.environ.get("AGENTMAIL_API_KEY", "")
    env = SITE / ".env"
    if not key and env.is_file():
        for line in env.read_text(encoding="utf-8").splitlines():
            name, _, value = line.partition("=")
            if name.strip() == "AGENTMAIL_API_KEY":
                key = value.strip().strip("\"'")
    return key.strip()


def mask(email: str) -> str:
    name, _, domain = email.partition("@")
    return f"{name[:2]}***@{domain}"


def read_invites(path: Path) -> list[dict]:
    """Every invite, after checking the whole file: one bad row stops everything."""
    if not path.exists():
        raise Stop(f"{path} doesn't exist. Make the links first with make_invites.py")
    with path.open(newline="", encoding="utf-8-sig") as file:
        rows = list(csv.DictReader(file))
    if not rows:
        raise Stop(f"{path} has no invites")
    invites, emails, ids, sites = [], set(), set(), set()
    for line, row in enumerate(rows, 2):
        email = (row.get("email") or "").strip().casefold()
        link = (row.get("link") or "").strip()
        url = urlsplit(link)
        token = TOKEN.fullmatch(url.fragment)
        if not EMAIL.fullmatch(email):
            raise Stop(f"{path} line {line}: not a valid email address")
        if url.scheme != "https" or not url.hostname or url.path != "/invite" or url.query or not token:
            raise Stop(f"{path} line {line}: not an https invite link")
        if token[1] != row.get("id"):
            raise Stop(f"{path} line {line}: the link doesn't match its id")
        if email in emails or token[1] in ids:
            raise Stop(f"{path} line {line}: this person or link is in the file twice")
        emails.add(email)
        ids.add(token[1])
        sites.add(url.netloc)
        invites.append({"email": email, "link": link, "token": url.fragment, "expires": int(token[2]), "site": f"https://{url.netloc}"})
    if len(sites) > 1:
        raise Stop(f"{path} has links to more than one website: {', '.join(sorted(sites))}")
    return invites


def read_skips(path: Path) -> set[str]:
    if not path.exists():
        return set()
    with path.open(newline="", encoding="utf-8-sig") as file:
        reader = csv.DictReader(file)
        if "email" not in (reader.fieldnames or []):
            # Without it, everyone in the file would be emailed after all.
            raise Stop(f'{path} needs "email" as its first line')
        return {(row["email"] or "").strip().casefold() for row in reader} - {""}


def read_log(path: Path) -> dict[str, dict]:
    """Each person's latest entry, with when their unfinished attempt first began."""
    latest: dict[str, dict] = {}
    if not path.exists():
        return latest
    raw = path.read_text(encoding="utf-8")
    if raw and not raw.endswith("\n"):
        raise Stop(f"The last line of {path} is incomplete. Check it before sending anything else")
    with path.open(newline="", encoding="utf-8") as file:
        reader = csv.DictReader(file)
        if raw and reader.fieldnames != FIELDS:
            raise Stop(f"{path} doesn't start with {','.join(FIELDS)}")
        for row in reader:
            try:
                at = datetime.fromisoformat(row["time"]).timestamp()
            except (TypeError, ValueError):
                at = None
            if at is None or row["status"] not in DONE | {"sending", "failed"} or not row["email"]:
                raise Stop(f"{path} line {reader.line_num} can't be read. Fix it before sending anything else")
            before = latest.get(row["email"])
            # Retries of one attempt share its key, which dates from the first try.
            retry = before and before["status"] == "sending" and row["status"] == "sending" and before["key"] == row["key"]
            latest[row["email"]] = {**row, "since": before["since"] if retry else at}
    return latest


class Log:
    """The record of every attempt. Open it only to send: it locks out other runs."""

    def __init__(self, path: Path):
        self.path = path
        # Only this user can read the file, from the moment it exists.
        descriptor = os.open(path, os.O_RDWR | os.O_CREAT | os.O_APPEND, 0o600)
        self.file = open(descriptor, "a", newline="", encoding="utf-8")
        try:
            fcntl.flock(self.file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self.file.close()
            raise Stop("Another run is already sending invites") from None
        if os.fstat(self.file.fileno()).st_size == 0:
            self.write(FIELDS)

    def write(self, row: list[str]) -> None:
        csv.writer(self.file).writerow(row)
        # On disk before anything else happens, even if the computer loses power.
        self.file.flush()
        os.fsync(self.file.fileno())

    def add(self, email: str, status: str, key: str, detail: str = "") -> None:
        detail = " ".join(detail.split())[:300]
        self.write([datetime.now(timezone.utc).isoformat(timespec="seconds"), email, status, key, detail])

    def close(self) -> None:
        self.file.close()


def read_template(path: Path) -> tuple[str, str]:
    first, _, body = path.read_text(encoding="utf-8").partition("\n")
    if not first.startswith("Subject: ") or not first[9:].strip():
        raise Stop(f'{path} must start with "Subject: " and a subject')
    if body.count("{link}") != 1:
        raise Stop(f"{path} must contain {{link}} exactly once")
    blocks = re.split(r"\n\s*\n", body.strip())
    if "{link}" not in [block.strip() for block in blocks]:
        raise Stop(f"{path}: {{link}} must be on its own, with a blank line before and after. It becomes the download card")
    for block in blocks:
        lines = block.splitlines()
        if any(line.startswith(("# ", "## ")) for line in lines) and len(lines) > 1:
            raise Stop(f"{path}: put a blank line before and after this heading: {lines[0]}")
        if 0 < sum(line.startswith("- ") for line in lines) < len(lines):
            raise Stop(f"{path}: put a blank line before and after this list, with each item on one line: {lines[0]}")
        if any(line.count("**") % 2 for line in lines):
            raise Stop(f"{path}: this is missing a ** to start or end its bold text: {lines[0]}")
    if unknown := set(re.findall(r"\{[^{}]*\}", first + body)) - {"{link}", "{expires}"}:
        raise Stop(f"{path} has placeholders that can't be filled in: {', '.join(sorted(unknown))}")
    if "{" in first:
        raise Stop(f"{path}: the subject can't contain placeholders")
    if "unsubscribe" not in body.lower():
        raise Stop(f"{path} must tell people how to unsubscribe")
    return first[9:].strip(), body.strip() + "\n"


def shared_domain(inbox: str) -> bool:
    return inbox.casefold().endswith("@agentmail.to")


def to_html(body: str, link: str) -> str:
    """The template as HTML.

    "# " is the headline, with its **bold** part in the accent colour. "## " is a
    heading, "- " a numbered list, and "---" goes before the footer.
    """
    href = html.escape(link, quote=True)
    icon = html.escape(f"https://{urlsplit(link).netloc}/icon.png", quote=True)
    table = '<table role="presentation" cellpadding="0" cellspacing="0" border="0"'

    def tag(name: str, content: str, style: str = "") -> str:
        return f'<{name} style="{STYLES[style or name]}">{content}</{name}>'

    def inline(text: str, colour: str = INK, weight: str = "600") -> str:
        bold = f'<strong style="color:{colour};font-weight:{weight}">\\1</strong>'
        return re.sub(r"\*\*(.+?)\*\*", bold, html.escape(text))

    def row(number: int, text: str) -> str:
        # As on the website: the bold part stands out by colour, not weight.
        return (f'<tr><td valign="top" style="{STYLES["number"]}">{number}</td>'
                f'<td valign="top" style="{STYLES["item"]}">{inline(text, weight="400")}</td></tr>')

    parts, footer = [], False
    for block in re.split(r"\n\s*\n", body.strip()):
        block = block.strip()
        lines = block.splitlines()
        if block == "{link}":
            # The website's "Join the waitlist" card.
            parts.append(
                f'{table} align="center" style="margin:0 auto 40px;{STYLES["card"]}"><tr>'
                f'<td style="{STYLES["card-icon"]}"><a href="{href}" style="text-decoration:none">'
                f'<img src="{icon}" alt="" width="44" height="44" style="display:block;border:0;border-radius:10px"></a></td>'
                f'<td style="{STYLES["card-text"]}">{html.escape(CARD)}<br>'
                f'<a href="{href}" style="color:{ACCENT};text-decoration:none">{html.escape(BUTTON)} &rarr;</a></td></tr></table>'
            )
        elif block == "---":
            parts.append(f'<hr style="{STYLES["hr"]}">')
            footer = True
        elif block.startswith("# "):
            # The accent part gets its own line, as on the website.
            parts.append(tag("h1", inline(block[2:], f"{ACCENT};display:block", "500")))
        elif block.startswith("## "):
            parts.append(tag("h2", inline(block[3:])))
        elif block.startswith("- "):
            rows = "".join(row(number, line[2:]) for number, line in enumerate(lines, 1))
            parts.append(f'{table} width="100%">{rows}</table>')
        else:
            parts.append(tag("p", "<br>".join(inline(line) for line in lines), "footer" if footer else "p"))
    content = "\n".join(parts)
    return (
        f'{table} width="100%" bgcolor="{PAPER}" style="background-color:{PAPER}"><tr>'
        f'<td align="center" bgcolor="{PAPER}" style="padding:48px 20px;background-color:{PAPER}">\n'
        f'{table} width="600" align="center" style="width:100%;max-width:600px"><tr><td align="left">\n'
        f"{content}\n</td></tr></table>\n</td></tr></table>"
    )


def to_text(body: str, link: str) -> str:
    """The same email for apps that don't show HTML."""
    text = re.sub(r"^##? ", "", body, flags=re.MULTILINE)
    return re.sub(r"\*\*(.+?)\*\*", r"\1", text).replace("{link}", f"{BUTTON}:\n{link}")


def compose(template: tuple[str, str], invite: dict, inbox: str) -> dict:
    subject, body = template
    date = datetime.fromtimestamp(invite["expires"], timezone.utc)
    body = body.replace("{expires}", f"{date.day} {date:%B %Y}")
    message = {
        "to": [invite["email"]],
        "subject": subject,
        "text": to_text(body, invite["link"]),
        "html": to_html(body, invite["link"]),
        "labels": ["invite"],
    }
    if not shared_domain(inbox):
        # AgentMail only adds this on its shared domain.
        message["headers"] = {"List-Unsubscribe": f"<mailto:{inbox}?subject=unsubscribe>"}
    return message


def idempotency_key(inbox: str, message: dict) -> str:
    # Covers the whole message, since AgentMail refuses a reused key on a different one.
    content = json.dumps([inbox, message], sort_keys=True).encode()
    return f"gx-invite-{hashlib.sha256(content).hexdigest()}"


def check_site(batch: list[dict]) -> None:
    """Make sure the live page is locked and accepts every link in this batch."""
    site = batch[0]["site"]
    try:
        status, _, _ = request(f"{site}/api/invite")
        if status != 401:
            raise Stop(f"{site}/invite isn't locked (expected 401, got {status}). Deploy the website and set INVITE_SECRET first")
        for invite in batch:
            status, data, _ = request(f"{site}/api/invite/session", {"token": invite["token"]})
            if status == 401:
                raise Stop(
                    f"{site} doesn't accept {mask(invite['email'])}'s link. If you blocked them, add them to the skip file. "
                    "Otherwise, the website's INVITE_SECRET doesn't match the one that made the links"
                )
            if status != 200 or data.get("ok") is not True:
                raise Stop(f"{site} couldn't check an invite link (got {status})")
    except OSError as error:
        raise Stop(f"Couldn't reach {site}: {error}") from None


def retry_wait(headers, attempt: int) -> float:
    try:
        return max(1.0, float(headers.get("Retry-After", "")))
    except ValueError:
        return 2.0**attempt


def send(api_key: str, inbox: str, message: dict, key: str, maybe_sent: bool = False) -> tuple[str, str]:
    """Send one email. Returns how it ended and the details.

    "sent" and "rejected" are final. "invalid" is final too, but ends the run.
    "failed" means it definitely wasn't sent; "unknown" means it might have been.
    Pass maybe_sent when an earlier run may already have sent this one.
    """
    url = f"{API}/inboxes/{quote(inbox, safe='')}/messages/send"
    headers = {"Authorization": f"Bearer {api_key}", "Idempotency-Key": key}
    # Once one try might have gone through, a later refusal doesn't prove it didn't.
    detail = ""
    for attempt in range(1, ATTEMPTS + 1):
        wait = 2.0**attempt
        try:
            status, data, reply = request(url, message, headers)
        except Exception as error:  # No usable answer, so it may have gone through.
            maybe_sent, detail = True, f"no answer: {type(error).__name__}"
        else:
            code = data.get("code") or data.get("name") or ""
            detail = f"HTTP {status} {code} {data.get('message') or ''}"
            if 200 <= status < 300:
                # It was accepted, even if the reply is missing its id.
                return "sent", str(data.get("message_id") or "no message id")
            if status == 429:
                wait = retry_wait(reply, attempt)
                if wait > MAX_WAIT:
                    break
            elif status == 409 or status >= 500 or 300 <= status < 400:
                # 409: an earlier try with this key may still be running.
                maybe_sent = True
            elif maybe_sent:
                return "unknown", detail
            elif status == 403 and code == "message_rejected":
                return "rejected", detail
            elif status in (400, 422):
                return "invalid", detail
            else:
                return "failed", detail
        if attempt < ATTEMPTS:
            time.sleep(wait)
    return ("unknown" if maybe_sent else "failed"), detail


def plan(invites: list[dict], skips: set[str], history: dict[str, dict], template, inbox: str, again: str = "") -> tuple[list[dict], Counter, list[str]]:
    """Who to email next, how many are left out and why, and who needs a manual check."""
    ready, left_out, check = [], Counter(), []
    for invite in invites:
        email, entry = invite["email"], history.get(invite["email"])
        message = compose(template, invite, inbox)
        key = idempotency_key(inbox, message)
        if email == again and entry and entry["status"] == "sent":
            # A new key, or AgentMail would treat this as the first email and not send it.
            key += f"-again-{int(time.time())}"
        elif entry and entry["status"] in DONE:
            left_out[entry["status"]] += 1
            continue
        if email in skips:
            left_out["in the skip file"] += 1
        elif RESERVED.search(email) or email in (inbox.casefold(), INBOX, WAITLIST_INBOX):
            left_out["not real addresses"] += 1
        elif entry and entry["status"] == "sending" and (entry["key"] != key or not 0 <= time.time() - entry["since"] < KEY_LIFETIME):
            # A retry could send a second email: the key expired, or the message changed.
            left_out["need checking"] += 1
            check.append(email)
        elif invite["expires"] < time.time() + MIN_DAYS_LEFT * 86400:
            left_out["links expiring too soon"] += 1
        else:
            ready.append({**invite, "message": message, "key": key, "resuming": bool(entry and entry["status"] == "sending")})
    # Finish anything interrupted first, while its key still works.
    ready.sort(key=lambda person: not person["resuming"])
    return ready, left_out, check


def show(batch: list[dict], ready: list[dict], left_out: Counter, check: list[str], template, inbox: str) -> None:
    print(f"{len(ready)} people are waiting for an invite. This batch: {len(batch)}")
    for reason, count in left_out.items():
        print(f"  Left out: {count} ({reason})")
    for email in check:
        print(f"  Check AgentMail's sent messages for {email}")
    if check:
        print('  They may already have an invite. To finish, add a "sent" or "failed" row for them to the log.')
    if not batch:
        return
    sample = compose(template, {**batch[0], "link": f"{batch[0]['site']}/invite#THEIR-PERSONAL-LINK"}, inbox)
    print(f"\nWebsite: {batch[0]['site']}\nFrom:    {inbox}\nTo:      {', '.join(mask(p['email']) for p in batch[:20])}"
          + (f" and {len(batch) - 20} more" if len(batch) > 20 else ""))
    print(f"Subject: {sample['subject']}\n\n{sample['text']}")
    if shared_domain(inbox):
        print("WARNING: agentmail.to is shared with other senders, so this is more likely to go to spam.\n"
              f"Leave out --inbox to send from {INBOX} instead.\n")


def deliver(batch: list[dict], log: Log, api_key: str, inbox: str, delay: float) -> Counter:
    results: Counter = Counter()
    rejected_in_a_row = 0
    for number, person in enumerate(batch, 1):
        if number > 1:
            time.sleep(delay)
        email, key = person["email"], person["key"]
        log.add(email, "sending", key)
        status, detail = send(api_key, inbox, person["message"], key, person["resuming"])
        results[status] += 1
        print(f"[{number}/{len(batch)}] {mask(email)}: {status}", flush=True)
        if status == "unknown":
            # Stays "sending" in the log, so it's only ever retried with the same key.
            print(f"Stopped: AgentMail didn't confirm this one ({detail}). Run this again within 20 hours "
                  "without changing the email or invites.csv; it's safe to retry.")
            break
        if "-again-" in key and status == "failed":
            # They still have the first email, so a later batch mustn't include them.
            log.add(email, "sent", key, f"sent earlier; sending again failed: {detail}")
        else:
            log.add(email, status, key, detail)
        if status in ("failed", "invalid"):
            print(f"Stopped: {detail}")
            break
        rejected_in_a_row = rejected_in_a_row + 1 if status == "rejected" else 0
        if rejected_in_a_row == 3:
            print("Stopped: AgentMail rejected three in a row. Check your account and its block list.")
            break
    return results


def run(args: argparse.Namespace) -> int:
    template = read_template(args.template)
    log = Log(args.log) if args.send else None
    try:
        # Read after locking, so another run can't email anyone in between.
        invites, skips, history = read_invites(args.invites), read_skips(args.skip), read_log(args.log)
        only = (args.only or "").strip().casefold()
        ready, left_out, check = plan(invites, skips, history, template, args.inbox, only if args.again else "")
        if only:
            batch = [person for person in ready if person["email"] == only]
            if not batch:
                raise Stop("--only: that person isn't in invites.csv, or is left out (already emailed, skipped, expiring or needs checking)")
        else:
            batch = ready[: args.limit]
        show(batch, ready, left_out, check, template, args.inbox)
        if not batch:
            return 0
        if log is None:
            print("Preview only: nothing was sent. Add --send to email this batch.")
            return 0

        api_key = read_key()
        if not api_key:
            raise Stop("AGENTMAIL_API_KEY isn't set in your shell or site/.env")
        print("Checking these links on the live website…")
        check_site(batch)
        phrase, asked = f"send {len(batch)}", time.time()
        try:
            answer = input(f'The links work. Type "{phrase}" to email {len(batch)} now: ')
        except EOFError:
            answer = ""
        if answer.strip() != phrase:
            print("\nCancelled: nothing was sent.")
            return 1
        if time.time() - asked > CONFIRM_WITHIN:
            raise Stop("That took over 30 minutes, so nothing was sent. Run this again")
        results = deliver(batch, log, api_key, args.inbox, args.delay)
        print("Done: " + ", ".join(f"{count} {status}" for status, count in results.items()))
        return 0 if sum(results.values()) == len(batch) and set(results) <= {"sent", "rejected"} else 1
    finally:
        if log:
            log.close()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--send", action="store_true", help="send the emails, after you confirm (default: preview only)")
    which = parser.add_mutually_exclusive_group()
    which.add_argument("--limit", type=int, default=10, help="how many people to email, 1-100 (default: 10)")
    which.add_argument("--only", metavar="EMAIL", help="email only this person; they must be in the invites file")
    parser.add_argument("--again", action="store_true", help="with --only, email someone already marked sent again (for testing on yourself)")
    parser.add_argument("--delay", type=float, default=5, help="seconds between emails, at least 3 (default: 5)")
    parser.add_argument("--inbox", default=INBOX, help=f"AgentMail inbox to send from (default: {INBOX})")
    parser.add_argument("--invites", type=Path, default=SITE / "invites.csv")
    parser.add_argument("--template", type=Path, default=TEMPLATE)
    parser.add_argument("--skip", type=Path, default=SITE / "invites-skip.csv")
    parser.add_argument("--log", type=Path, default=SITE / "invites-sent.csv")
    args = parser.parse_args()
    if not 1 <= args.limit <= 100:
        parser.error("--limit must be from 1 to 100")
    if args.again and not (args.only or "").strip():
        parser.error("--again only works with --only")
    if not args.delay >= 3:
        parser.error("--delay must be at least 3 (AgentMail allows about 100 emails per 5 minutes)")
    try:
        return run(args)
    except (Stop, OSError, UnicodeDecodeError, csv.Error) as error:
        print(f"Stopped: {error}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        print("\nStopped. If an email was being sent, run this again within 20 hours to finish it safely.", file=sys.stderr)
        return 130


if __name__ == "__main__":
    sys.exit(main())
