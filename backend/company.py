"""His company's mail and calendar, whichever way they are read: with the sign-in of Velody's own (``microsoft``), which costs him nothing, or else
through the connector of his Claude account (``company_read``). The second is not asked at all for what the first can read, and goes on when that has
lapsed or was never approved. Both give the same."""

from __future__ import annotations

import logging
from datetime import datetime
from types import ModuleType

import company_read
import means
import microsoft
from company_read import Unread

log = logging.getLogger("velody.company")


def way(name: str) -> ModuleType | None:
    """By which way his ``name`` ("mail", "calendar") is read now. A sign-in that has lapsed is one when there is no other: it says what he has to do."""
    if microsoft.reads(name):
        return microsoft
    return company_read if company_read.there() else microsoft if microsoft.lapsed(name) else None


def look() -> None:
    """Whether the way through Claude is there, when something needs it."""
    if any(not microsoft.reads(name) for name in means.COMPANY):
        company_read.look()


def reads(name: str) -> bool:
    """Whether his ``name`` is read somewhere, and he lets it be."""
    return way(name) is not None and means.reads_company(name)


def consents() -> list[str]:
    """What a job may read of it, by the names of ``means.COMPANY``."""
    return [consent for name, consent in means.COMPANY.items() if reads(name)]


def quick() -> bool:
    """Whether the calendar comes in a moment, and may be asked for as often as he likes."""
    return way("calendar") is microsoft


def _by(name: str, what: str, *given):
    if (first := way(name)) is None:
        raise Unread(company_read.GONE)
    try:
        return getattr(first, what)(*given)
    except microsoft.Shut as exc:
        if (then := way(name)) in (first, None):
            raise
        log.warning("the other way instead: %s", exc)
        return getattr(then, what)(*given)


def events(first: datetime, last: datetime) -> list[dict]:
    return _by("calendar", "events", first, last)


def mails(asked: dict) -> dict:
    return _by("mail", "mails", asked)


IDS = (microsoft.ID, company_read.ID)


def mail(id: str) -> dict:
    """It is read the way it was found."""
    return (microsoft if id.startswith(microsoft.ID) else company_read).mail(id)
