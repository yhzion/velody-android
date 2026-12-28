"""His company account at Microsoft 365, to be read and nothing else, with a sign-in of Velody's own: how he signs in, his calendar and his mail.

He signs in on Microsoft's page, in the browser of his phone. The gateway keeps what proves that it began this (``begin``) and exchanges the code
that comes back for tokens (``finish``). They lie in one file of this machine that nobody else may read, and are in no log, no error, no answer and
no prompt: what Microsoft says is never passed on, only what is made of it here. A refresh token is spent by its use, so there is one lock for every
process that may want a new one, the gateway and the brokers of the agent, and the new one is on the disk before it is used.

His mail and his calendar are approved by an administrator of the company, perhaps not on the same day. Asked for one that is
not approved, Microsoft lets nobody in. So the sign-in itself asks for neither; which of them may be read shows when a token for it is asked for
(``_renew``), and one goes without the other. Once he is signed in, the page is opened for what is missing: there he can ask the administrator for it.

Graph is asked with GET and nowhere else than at ``GRAPH``. What is read is not written down here."""

from __future__ import annotations

import base64
import contextlib
import fcntl
import hashlib
import http.client
import json
import logging
import os
import re
import secrets
import threading
import time
import urllib.error
import urllib.request
from dataclasses import dataclass
from datetime import datetime, timedelta, timezone
from pathlib import Path
from urllib.parse import quote, urlencode

from agent_reach import line
from company_read import BODY_CHARS, HERE, Unread, plain, who

log = logging.getLogger("velody.microsoft")
LOGIN, GRAPH = "https://login.microsoftonline.com", "https://graph.microsoft.com"
FOLDER = Path(os.environ.get("VELODY_MICROSOFT", Path.home() / ".config" / "velody"))
APP, KEPT, LOCK = "microsoft.json", "microsoft-token.json", "microsoft.lock"  # which app of the company it is; what he has signed in with
ALWAYS = "openid profile offline_access"  # who he is, and that he stays signed in
SCOPES = {"mail": "Mail.Read", "calendar": "Calendars.Read"}  # all that is ever asked for, by the means it serves
SIGNATURE = "kV2GU8xT7ZPyjzpLzuv8/+9mDoA="  # of the released app, as Entra asks for it
REDIRECT = f"msauth://io.github.yhzion.velody/{quote(SIGNATURE, safe='')}"

SIGN_IN_S = 15 * 60.0  # so long he has for the page, with a second factor to look for
EARLY_S = 120.0  # a token is renewed so long before its end
AGAIN_S = 60.0  # so long after a look nobody looks again by itself whether an administrator has approved
TIMEOUT_S = 8.0
MOST_BYTES = 20 << 20
PAGES = 20
# That an administrator has to approve is told by a number (learn.microsoft.com/entra/identity-platform/reference-error-codes).
ADMIN_CODES = {"65001", "90008", "90094", "90095", "900941"}
OVER = {"invalid_grant", "interaction_required", "login_required", "consent_required"}  # no refresh will help any more

AWAY = "회사 마이크로소프트 계정에 지금은 닿지 못했다"
NO_APP = "Your organization has not registered this app yet. Connect here after registration."


class Trouble(Unread):
    """It did not work. The text is for the mind, or for him when he signs in, and never holds anything that Microsoft or the phone has sent."""

    def __init__(self, why: str = AWAY):
        super().__init__("", text=why)


class NotSignedIn(Trouble):
    """A sign-in failure for settings. The label is empty when the card itself explains it."""

    def __init__(self, label: str):
        super().__init__(label)
        self.label = label


class Shut(Trouble):
    """It will not work before he, or an administrator, has done something."""


class _Denied(Exception):
    """The sign-in service has said no. ``admin``: an administrator has to say yes first; ``over``: he has to sign in again."""

    def __init__(self, error: str, codes: set[str]):
        super().__init__("denied")
        self.admin = error == "consent_required" or bool(codes & ADMIN_CODES)
        self.over = error in OVER


def _signed_out() -> Shut:
    return Shut("회사 마이크로소프트 계정의 로그인이 풀려 있다. 앱 설정의 연결에서 다시 로그인해야 읽을 수 있다")


# ------------------------------------------------------ the app, and what is kept


@dataclass(frozen=True)
class App:
    client: str
    tenant: str


def app() -> App | None:
    """The app the company has registered for Velody; None as long as nobody has named it."""
    try:
        said = json.loads((FOLDER / APP).read_text())
        found = App(str(said["client_id"]).strip(), str(said["tenant"]).strip())
    except FileNotFoundError:
        return None
    except (OSError, ValueError, KeyError, TypeError) as exc:
        log.warning("%s cannot be read: %s", APP, type(exc).__name__)
        return None
    if re.fullmatch(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}", found.client) and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9.-]*", found.tenant):
        return found
    log.warning("%s names no app", APP)
    return None


@contextlib.contextmanager
def _alone():
    """One at a time, in all processes and threads: every opening of the file is a lock of its own."""
    FOLDER.mkdir(parents=True, exist_ok=True)
    with open(os.open(FOLDER / LOCK, os.O_RDWR | os.O_CREAT, 0o600), "w") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        yield


def _kept() -> dict:
    """What he has signed in with, if it was with the app that is named now."""
    with contextlib.suppress(OSError, ValueError):
        kept, now = json.loads((FOLDER / KEPT).read_text()), app()
        if isinstance(kept, dict) and now is not None and (kept.get("client"), kept.get("tenant")) == (now.client, now.tenant):
            return kept
    return {}


def _keep(now: App, **what) -> dict:
    """Only under the lock. It is wholly on the disk before anything uses it: the token before it is worth nothing any more."""
    kept = {**what, "client": now.client, "tenant": now.tenant}
    part = FOLDER / f"{KEPT}.{secrets.token_hex(4)}"
    try:
        with open(os.open(part, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as out:
            json.dump(kept, out)
            out.flush()
            os.fsync(out.fileno())
        part.replace(FOLDER / KEPT)
    finally:
        part.unlink(missing_ok=True)
    return kept


def _end(now: App, kept: dict) -> None:
    """The tokens are worth nothing any more. Whose they were, and for what, is remembered."""
    _keep(now, state="expired", account=kept.get("account", ""), granted=kept.get("granted", []))


def state() -> str:
    """"unregistered", "off", "on", "expired" (he has to sign in again) or "admin" (nothing can be read before an administrator approves)."""
    if app() is None:
        return "unregistered"
    kept = _kept()
    return "admin" if kept.get("state") == "on" and not kept["granted"] else kept.get("state", "off")


def account() -> str:
    return _kept().get("account", "")


def reads(name: str) -> bool:
    """Whether his ``name`` ("mail", "calendar") can be read with this sign-in now."""
    kept = _kept()
    return kept.get("state") == "on" and name in kept["granted"]


def lapsed(name: str) -> bool:
    """Whether it was read here until he had to sign in again."""
    kept = _kept()
    return kept.get("state") == "expired" and name in kept["granted"]


def missing() -> list[str]:
    """What an administrator still has to approve, now that he has signed in."""
    kept = _kept()
    return [name for name in SCOPES if name not in kept["granted"]] if kept.get("state") == "on" else []


def forget() -> None:
    """He signs out: nothing is left that could read anything."""
    with _alone(), _began_lock:
        (FOLDER / KEPT).unlink(missing_ok=True)
        _began.clear()


# ---------------------------------------------------------------- signing in


@dataclass(frozen=True)
class _Began:
    device: str
    app: App
    scope: str
    verifier: str
    until: float


_began: dict[str, _Began] = {}  # by ``state``
_began_lock = threading.Lock()


def begin(device: str) -> str:
    """The address of Microsoft's page for the phone on which he has pressed the button. What belongs to it stays here."""
    now = app()
    if now is None:
        raise NotSignedIn(NO_APP)
    if not device:
        raise NotSignedIn("Could not identify this phone. Try again.")
    scope = " ".join([ALWAYS, *SCOPES.values()]) if missing() else ALWAYS
    mark, verifier = f"microsoft.{secrets.token_urlsafe(32)}", secrets.token_urlsafe(64)
    with _began_lock:
        for old in [old for old, began in _began.items() if began.device == device or began.until < time.monotonic()]:
            del _began[old]
        _began[mark] = _Began(device, now, scope, verifier, time.monotonic() + SIGN_IN_S)
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    return f"{LOGIN}/{now.tenant}/oauth2/v2.0/authorize?" + urlencode({
        "client_id": now.client, "response_type": "code", "redirect_uri": REDIRECT, "response_mode": "query", "scope": scope, "state": mark,
        "code_challenge": challenge, "code_challenge_method": "S256", "prompt": "select_account"}, quote_via=quote)


def waits(device: str) -> bool:
    """Whether the page is open for this phone."""
    with _began_lock:
        return any(began.device == device and began.until > time.monotonic() for began in _began.values())


def finish(device: str, answer: dict) -> None:
    """What the page has sent back to the phone. A ``state`` counts once, for a while, and only from the phone that began."""
    with _began_lock:
        began = _began.pop(str(answer.get("state") or ""), None)
    if began is None or began.device != device or began.until < time.monotonic() or began.app != app():
        log.warning("an answer to no sign-in of this phone")
        raise NotSignedIn("This sign-in expired or started on another phone. Select Connect again.")
    try:
        if not answer.get("code"):
            raise _denied("authorize", str(answer.get("error") or ""), re.findall(r"AADSTS(\d{4,8})", str(answer.get("error_description") or "")))
        got = _tokens(began.app, grant_type="authorization_code", code=str(answer["code"]), redirect_uri=REDIRECT, code_verifier=began.verifier, scope=began.scope)
    except _Denied as exc:
        if exc.admin:
            with _alone():
                if _kept().get("state") != "on":
                    _keep(began.app, state="admin", account=account(), granted=[])
                works = _kept().get("state") == "on" and not missing()
            raise NotSignedIn("This sign-in needs admin approval. The account that is already connected still works." if works else "") from None  # else the card says it
        raise NotSignedIn("Could not complete sign-in. If Microsoft requested admin approval, contact your administrator.") from None
    except Trouble:
        raise NotSignedIn("Could not reach Microsoft. Select Connect again in a moment.") from None
    name = _name(got.pop("id_token"))
    with _alone():
        kept = _keep(began.app, **{**got, "state": "on", "account": name, "granted": []})
        with contextlib.suppress(Trouble):  # then it is looked at again when something is to be read
            _renew(began.app, kept)
    log.info("signed in")


def check(again: bool = False) -> None:
    """Whether an administrator has approved meanwhile what is missing. ``again``: he asks, however short ago the last look was."""
    with contextlib.suppress(Trouble), _alone():
        kept = _kept()
        if missing() and (again or time.time() - kept.get("looked", 0.0) > AGAIN_S):
            _renew(app(), kept)


def admin_link() -> str:
    """Where an administrator of the company approves what is read with this app, once. Microsoft wants an address that is registered to lead back to:
    his browser cannot open the one there is, but by then it is done."""
    if (now := app()) is None:
        return ""
    scopes = " ".join([*(f"{GRAPH}/{scope}" for scope in SCOPES.values()), ALWAYS])
    return f"{LOGIN}/{now.tenant}/v2.0/adminconsent?" + urlencode({"client_id": now.client, "scope": scopes, "redirect_uri": REDIRECT}, quote_via=quote)


def _name(id_token: str) -> str:
    """The address he has signed in with. The token has come straight from Microsoft, so its signature says nothing more."""
    with contextlib.suppress(ValueError, IndexError, AttributeError):
        middle = id_token.split(".")[1]
        return line(json.loads(base64.urlsafe_b64decode(middle + "=" * (-len(middle) % 4))).get("preferred_username") or "", 80)
    return ""


def _denied(what: str, error: str, codes) -> _Denied:
    error, codes = error if re.fullmatch(r"[a-z_]{1,40}", error) else "unknown", {str(code) for code in codes if str(code).isdecimal()}
    log.warning("%s: %s %s", what, error, " ".join(sorted(codes)))
    return _Denied(error, codes)


def _tokens(now: App, **form) -> dict:
    """What is to be kept of new tokens, and the ``id_token`` and the scopes they are for."""
    request = urllib.request.Request(f"{LOGIN}/{now.tenant}/oauth2/v2.0/token", urlencode({"client_id": now.client, **form}).encode(), {"Content-Type": "application/x-www-form-urlencoded"})
    try:
        try:
            with _open(request, timeout=TIMEOUT_S) as response:
                said = json.loads(response.read(1 << 20))
        except urllib.error.HTTPError as exc:
            with exc:
                if exc.code not in (400, 401, 403):
                    log.warning("no token: HTTP %d", exc.code)
                    raise Trouble from None
                said = json.loads(exc.read(1 << 20))
            raise _denied("token", str(said["suberror"] if said.get("suberror") == "consent_required" else said["error"]), said.get("error_codes") or ()) from None
        got = {"access": str(said["access_token"]), "until": time.time() + int(said["expires_in"]), "id_token": str(said.get("id_token") or ""),
               "granted": {scope.rpartition("/")[2] for scope in str(said.get("scope") or "").split()}}
        return got | ({"refresh": str(said["refresh_token"])} if said.get("refresh_token") else {})
    except (OSError, http.client.HTTPException, ValueError, KeyError, TypeError, AttributeError) as exc:  # its words may hold what came
        log.warning("no token: %s", type(exc).__name__)
        raise Trouble from None


def _renew(now: App, kept: dict) -> dict:
    """New tokens, for as much of ``SCOPES`` as is approved: Microsoft gives none at all when one of those asked for is not. Only under the lock."""
    for names in (list(SCOPES), *([name] for name in reversed(SCOPES)), []):
        try:
            got = _tokens(now, grant_type="refresh_token", refresh_token=kept.get("refresh", ""), scope=" ".join([ALWAYS, *(SCOPES[name] for name in names)]))
        except _Denied as exc:
            if exc.admin and names:
                continue
            if not exc.over:
                raise Trouble from None
            _end(now, kept)
            raise _signed_out() from None
        got.pop("id_token")
        return _keep(now, **{**kept, **got, "granted": [name for name in SCOPES if SCOPES[name] in got["granted"]], "looked": time.time()})


def _token(name: str, refused: str = "") -> str:
    """A token that is good now to read ``name``. ``refused``: one that Graph has not taken, whatever its time."""
    with _alone():
        kept = _kept()
        if kept.get("state") != "on":
            raise _signed_out()
        if kept["access"] == refused or kept["until"] - time.time() < EARLY_S:
            kept = _renew(app(), kept)
        if name not in kept["granted"]:
            raise Shut(f"회사 {'메일' if name == 'mail' else '일정'}은 회사 관리자가 아직 승인하지 않아서 읽을 수 없다. 앱 설정의 연결에서 승인 링크를 보낼 수 있다")
        return kept["access"]


def _is_over(token: str) -> None:
    """Graph does not take even a new one: he has been signed out there."""
    with _alone():
        if (kept := _kept()).get("access") == token:
            _end(app(), kept)


# -------------------------------------------------------------------- reading


class _Stays(urllib.request.HTTPRedirectHandler):
    """A token goes nowhere else."""

    def redirect_request(self, *_):
        return None


_open = urllib.request.build_opener(_Stays).open


def _get(name: str, path: str, query: dict, prefer: str = "", patience: float = 30.0) -> dict:
    """``name``: what of his this is, "mail" or "calendar". ``path``: below the first version of Graph, or the whole address of a next page.
    ``patience``: how long to wait, in all, when Graph asks for it."""
    url = path if "://" in path else f"{GRAPH}/v1.0{path}?{urlencode(query, quote_via=quote, safe='$')}"
    if not url.startswith(f"{GRAPH}/"):
        log.warning("led away from Graph")
        raise Trouble
    refused = ""
    while True:
        token = _token(name, refused)
        request = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}", "Accept": "application/json", **({"Prefer": prefer} if prefer else {})}, method="GET")
        try:
            with _open(request, timeout=TIMEOUT_S) as response:
                body = response.read(MOST_BYTES + 1)
            if len(body) > MOST_BYTES:
                raise OSError("too large")
            return json.loads(body)
        except urllib.error.HTTPError as exc:
            with exc:
                code, pause = exc.code, exc.headers.get("Retry-After") or ""
        except (OSError, http.client.HTTPException, ValueError) as exc:
            log.warning("graph: %s", type(exc).__name__)
            raise Trouble from None
        if code == 401 and not refused:
            refused = token
            continue
        if code == 401:
            _is_over(token)
            raise _signed_out()
        if code in (429, 503, 504) and (seconds := float(pause) if pause.isdecimal() else 2.0) <= patience:
            patience -= max(seconds, 0.5)
            time.sleep(seconds)
            continue
        log.warning("graph: HTTP %d", code)
        raise Trouble({403: "회사 마이크로소프트 계정이 이것을 읽도록 허락하지 않는다", 404: "그런 것이 회사 마이크로소프트 계정에 없다",
                       429: "마이크로소프트가 잠시 뒤에 다시 물어보라고 한다. 몇 분 뒤에 다시 읽을 수 있다"}.get(code, AWAY))


def _all(name: str, path: str, query: dict, prefer: str = "", patience: float = 30.0):
    """Everything on all pages; what is too much to be read whole is a failure and no smaller answer."""
    for _ in range(PAGES):
        page = _get(name, path, query, prefer, patience)
        yield from page.get("value") or ()
        if not (path := page.get("@odata.nextLink")):
            return
    log.warning("more than %d pages", PAGES)
    raise Trouble


def events(first: datetime, last: datetime) -> list[dict]:
    """The entries of his calendar that touch this time, as ``company_read.events`` gives them."""
    found = _all("calendar", "/me/calendarView", {"startDateTime": first.replace(tzinfo=HERE).isoformat(), "endDateTime": last.replace(tzinfo=HERE).isoformat(), "$top": 100, "$orderby": "start/dateTime",
                                                  "$select": "subject,start,end,isAllDay,isCancelled,sensitivity,location"}, 'outlook.timezone="Asia/Seoul"', patience=3.0)
    return [event | {"location": (event.get("location") or {}).get("displayName") or "", "private": event.get("sensitivity") != "normal"} for event in found if not event.get("isCancelled")]


ID = "microsoft:"  # before the id of a mail: which way it leads back
FOLDERS = {"inbox": "/me/mailFolders/inbox/messages", "sent": "/me/mailFolders/sentitems/messages", "all": "/me/messages"}
LOOKED_IN = {"inbox": "the inbox", "sent": "the sent mails", "all": "all folders but deleted and junk mail"}


def mails(asked: dict) -> dict:
    """The mails that fit, as ``company_read.mails`` gives them."""
    marks = [mark + word for mark, key in (("", "words"), ("from:", "from"), ("to:", "to"), ("subject:", "subject")) for word in asked[key]]
    query = {"$top": 50, "$select": "id,subject,from,receivedDateTime,isRead,isDraft,hasAttachments,bodyPreview,parentFolderId"}
    since, until = asked["since"], asked["until"]
    if marks:  # goes together with no filter and no order of ours; its days may be those of another zone
        days = [f"received{sign}{at + timedelta(days=by):%Y-%m-%d}" for sign, at, by in ((">=", since, -1), ("<=", until, 1)) if at]
        query["$search"] = f'"{" AND ".join([*marks, *days])}"'
    else:
        tests = [f"receivedDateTime ge {_utc(since or datetime(1990, 1, 1, tzinfo=HERE))}", *([f"receivedDateTime lt {_utc(until)}"] if until else []),
                 *(["isRead eq false"] if asked["unread"] else []), *(["hasAttachments eq true"] if asked["attachments"] else [])]
        query |= {"$filter": " and ".join(tests), "$orderby": "receivedDateTime desc"}
    shut = {_get("mail", f"/me/mailFolders/{folder}", {"$select": "id"}).get("id") for folder in ("junkemail", "deleteditems")} if asked["where"] == "all" else set()
    found, more = [], False
    for mail_ in _all("mail", FOLDERS[asked["where"]], query):
        at = _at(mail_)
        if (mail_.get("isDraft") or mail_.get("parentFolderId") in shut or since and at < since or until and at >= until
                or asked["unread"] and mail_.get("isRead") or asked["attachments"] and not mail_.get("hasAttachments")):
            continue
        if more := len(found) == asked["max"]:
            break
        found.append({"id": ID + mail_["id"], "subject": mail_.get("subject") or "", "from": _whom(mail_.get("from")), "at": f"{at:%Y-%m-%d %H:%M}", "unread": mail_.get("isRead") is False,
                      "attachments": mail_.get("hasAttachments") is True, "begins": " ".join((mail_.get("bodyPreview") or "").split())[:300]})
    return {"mails": found, "more": more, "looked_in": LOOKED_IN[asked["where"]]}


def mail(id: str) -> dict:
    """One mail, as ``company_read.mail`` gives it."""
    if not id.startswith(ID) or not re.fullmatch(r"[A-Za-z0-9+/=_-]+", id[len(ID):]):
        raise Trouble("그런 메일이 없다")
    place = f"/me/messages/{quote(id[len(ID):], safe='')}"
    said = _get("mail", place, {"$select": "subject,from,toRecipients,ccRecipients,receivedDateTime,hasAttachments,body"}, 'outlook.body-content-type="text"')
    body = said.get("body") or {}
    text = plain(body.get("content") or "") if body.get("contentType") == "html" else body.get("content") or ""
    names = [one.get("name") or "" for one in _all("mail", f"{place}/attachments", {"$select": "name,isInline"}) if not one.get("isInline")] if said.get("hasAttachments") else []
    return {"id": id, "subject": said.get("subject") or "", "from": _whom(said.get("from")), "to": [_whom(one) for one in (said.get("toRecipients") or ())[:20]], "cc": [_whom(one) for one in (said.get("ccRecipients") or ())[:20]],
            "at": f"{_at(said):%Y-%m-%d %H:%M}", "text": text[:BODY_CHARS] + (" [...]" if len(text) > BODY_CHARS else ""), **({"attachments": names} if names else {})}


def _utc(at: datetime) -> str:
    return f"{at.astimezone(timezone.utc):%Y-%m-%dT%H:%M:%SZ}"


def _at(one: dict) -> datetime:
    return datetime.fromisoformat(one["receivedDateTime"]).astimezone(HERE)


def _whom(one: dict | None) -> str:
    return who(**((one or {}).get("emailAddress") or {}))
