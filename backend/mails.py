"""His mail, both accounts, and the few things that change it: a mail is sent, or moved to the trash, the archive or the spam, only through a frozen
proposal he has pressed for (``agent_acts``). Which mail that is, is what the job has been shown (``note``): kept in memory, nowhere else."""

from __future__ import annotations

from urllib.parse import unquote

import company
import company_read as cr
from agent_reach import Refused

COMPANY, OWN = "company", "google"
ADDRESS = {COMPANY: "회사 메일", OWN: "지메일"}
FOLDER = {"trash": "휴지통", "archive": "보관함", "spam": "스팸함"}
MOST = 20  # mails in one proposal: he reads every one before he presses
_seen: dict[str, dict] = {}


def account_of(id: str) -> str:
    return COMPANY if id.startswith(company.IDS) else OWN


def note(found: list[dict]) -> None:
    """Mails as the job has read them: by these alone can one be moved, under words the account has given and not the job's."""
    for one in found:
        if one.get("id"):
            _seen[one["id"]] = {"id": one["id"], "from": one.get("from") or "", "subject": one.get("subject") or "", "at": one.get("at") or ""}


def seen(id) -> dict:
    found = _seen.get(str(id or "").strip())
    if found is None:
        raise Refused("그런 메일을 읽은 적이 없다. mail_search로 먼저 찾고 그 id를 그대로 적는다")
    return found


def send(account: str, to: list[str], cc: list[str], bcc: list[str], subject: str, body: str) -> None:
    """A mail without files, from the account he sends it from."""
    given = {"to": to, "subject": subject, "body": body, **({"cc": cc} if cc else {}), **({"bcc": bcc} if bcc else {})}
    if account == COMPANY:
        cr.ask(cr.OF_SERVER + cr.SEND, [given | {"bodyType": "text"}])
    else:
        cr.ask(cr.OF_GMAIL + "send_message", [given])


def movable(ids: list[str], to: str) -> None:
    """``Refused`` for what no account can do. The connector to the company takes mail to the trash and to folders, and never to the junk."""
    if to == "spam" and any(account_of(id) == COMPANY for id in ids):
        raise Refused("회사 메일은 스팸함으로 옮길 수 없다. 연결된 Microsoft 365가 허락하지 않는다. 휴지통(trash)이나 보관함(archive)으로 옮길 수 있고, 스팸 신고는 Outlook에서 직접 해야 한다고 말한다")


def move(ids: list[str], to: str) -> int:
    """These to the trash, the archive or the spam of the account each is in; how many of them were not moved. Nothing is removed for good: the trash of both keeps it."""
    own = [id for id in ids if account_of(id) == OWN]
    theirs = [unquote(id.partition(":")[2]) for id in ids if account_of(id) == COMPANY]  # the id Graph knows the mail by
    if own:
        tool, more = {"trash": ("trash_thread", {}), "spam": ("mark_thread_spam", {}), "archive": ("unlabel_thread", {"labelIds": ["INBOX"]})}[to]
        cr.ask(cr.OF_GMAIL + tool, [{"threadId": id, **more} for id in own])
    if theirs:
        try:
            if to == "trash":
                parts = cr.ask(cr.OF_SERVER + cr.BIN, [{"messageIds": theirs[n:n + 50]} for n in range(0, len(theirs), 50)])
            else:
                parts = cr.ask(cr.OF_SERVER + cr.FILE, [{"messageIds": theirs[n:n + 5], "moveToFolderId": to} for n in range(0, len(theirs), 5)])
        except cr.Unread as exc:
            if not (own and exc.undone):
                raise
            return len(theirs)  # those of the other account have been moved: "nothing was done" would be wrong
        return _missed(parts, len(theirs))
    return 0


def _missed(parts: list[list[dict]], count: int) -> int:
    """How many of them the connector says it has not moved; none when it says nothing of it."""
    told = [part for answer in parts for part in answer if isinstance(part.get("movedCount"), int)]
    return max(0, count - sum(part["movedCount"] + int(part.get("alreadyTrashedCount") or 0) for part in told)) if told else 0
