"""The mail and the calendar of his company, and his own calendar at Google, through the connectors to them that his Claude account has.

    company_read.py          whether the company's can be read, for the one who has just set it up; of what is there it tells only how much

Claude Code on this machine can use those connectors. It is asked one fixed thing at a time (``ask``): to call one tool with an input that is made
here. What the tool gives is taken out of the stream as it comes, not in the words of the model, and only when it was called with that very input.
Every call is let through only with the input Velody has made (a hook of Claude Code, ``_command``): the model cannot put anything else in, and so
what changes something outside cannot be changed by it either. What is changed, and when, is decided by a frozen proposal of the agent's that the
boss has pressed for (``agent_acts``): a run of its own may only read.

The company connector can also send, delete and change mail. So the run has one tool, the one that is asked for: every other is denied by name, one nobody
knows yet ends the run before anything is asked (``_run``), and what is not allowed by name is refused by Claude Code itself. It has none of Claude Code's own
tools, none of his settings, hooks, skills, memories and other servers, and one turn: it is over when the tool has answered, so the model never sees what
strangers have written, and could do nothing with it.

What is read is not written down here, and Claude Code keeps no transcript of it. What it notes of a run (which server, how long) goes to a folder
in memory that is removed. Each run costs him some of his Claude quota."""

from __future__ import annotations

import html
import json
import logging
import os
import queue
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from datetime import datetime, timedelta
from pathlib import Path
from zoneinfo import ZoneInfo

log = logging.getLogger("velody.company")
CLAUDE = os.environ.get("VELODY_CLAUDE") or shutil.which("claude") or str(Path.home() / ".local/bin/claude")
STATE = Path(os.environ.get("VELODY_COMPANY_STATE", Path.home() / ".local/state/velody/company.json"))  # how the last run went, and nothing of what it read
GOOGLE_STATE = Path(os.environ.get("VELODY_GOOGLE_STATE", Path.home() / ".local/state/velody/google.json"))  # the same, of the calendar connector of his own
GMAIL_STATE = Path(os.environ.get("VELODY_GMAIL_STATE", Path.home() / ".local/state/velody/gmail.json"))  # and of its mail
SERVER, OF_SERVER = "claude.ai Microsoft 365", "mcp__claude_ai_Microsoft_365__"
GOOGLE, OF_GOOGLE = "claude.ai Google Calendar", "mcp__claude_ai_Google_Calendar__"
GMAIL, OF_GMAIL = "claude.ai Gmail", "mcp__claude_ai_Gmail__"
PREFIX = {SERVER: OF_SERVER, GOOGLE: OF_GOOGLE, GMAIL: OF_GMAIL}  # by which tools of a connector are named
NAMES = {SERVER: "Microsoft 365", GOOGLE: "Google Calendar", GMAIL: "Gmail"}
HIS = {SERVER: "회사 메일과 일정", GOOGLE: "구글 일정", GMAIL: "지메일"}
READING = CALENDAR, MAILS, WHOLE = "outlook_calendar_search", "outlook_email_search", "read_resource"  # of his company
PUT, MOVE, RID = "outlook_create_event", "outlook_update_event", "outlook_delete_event"  # of an entry of his company
SEND, BIN, FILE = "outlook_send_mail", "outlook_batch_delete_messages", "outlook_batch_modify_labels"  # of his company's mail: ``BIN`` moves to Deleted Items
WRITING = PUT, MOVE, RID, SEND, BIN, FILE  # on his press only (``agent_acts``)
# What a run may be for, by the tool's own name. Anything else of these connectors is never asked for.
KNOWN = {OF_SERVER: (*READING, *WRITING), OF_GOOGLE: ("list_events", "create_event", "update_event", "delete_event"),
         OF_GMAIL: ("search_threads", "get_thread", "send_message", "trash_thread", "mark_thread_spam", "unlabel_thread")}
_READ_ONLY = {OF_SERVER + name for name in READING} | {OF_GOOGLE + "list_events", OF_GMAIL + "search_threads", OF_GMAIL + "get_thread"}
HERE = ZoneInfo("Asia/Seoul")
MODEL = "haiku"
LIMIT_S = 40.0
PAGE, PAGES = 25, 8  # so many at once is the most the connector gives
OTHERS = """chat_message_search find_meeting_availability get_granted_scopes get_me outlook_create_draft outlook_create_filter outlook_create_label outlook_create_reply_all_draft outlook_create_reply_draft outlook_delete_draft
outlook_delete_filter outlook_delete_label outlook_find_available_time outlook_forward_mail outlook_modify_labels outlook_modify_thread_labels outlook_respond_to_event outlook_send_draft outlook_set_vacation
outlook_trash_thread outlook_untrash_thread outlook_update_draft outlook_update_label search_people sharepoint_copy_item sharepoint_create_folder sharepoint_delete_item
sharepoint_find_site sharepoint_folder_search sharepoint_move_item sharepoint_rename_item sharepoint_search sharepoint_update_file sharepoint_upload_file teams_create_chat
teams_list_channel_messages teams_list_channels teams_list_chats teams_list_teams teams_reply_channel_message teams_send_channel_message teams_send_chat_message""".split()
assert not (set(READING) | set(WRITING)) & set(OTHERS)  # what a run may be for is denied for no run
# Every tool of the three connectors by name, so that a run has only the one it is for.
TOOLS = {OF_SERVER: (*READING, *WRITING, *OTHERS),
         OF_GOOGLE: ("list_events", "search_events", "get_event", "create_event", "update_event", "delete_event", "list_calendars", "respond_to_event", "suggest_time"),
         OF_GMAIL: """apply_sensitive_message_label apply_sensitive_thread_label create_draft create_label delete_draft delete_label download_gmail_attachment forward get_draft get_message get_thread label_message label_thread
list_drafts list_labels mark_message_spam mark_thread_spam reply search_threads send_message trash_message trash_thread unlabel_message unlabel_thread unmark_message_spam unmark_thread_spam untrash_message
untrash_thread update_draft update_label update_message_labels""".split()}
# Those, and every other connector of his account whole; and whatever turns out to be there besides.
_denied = {prefix + name for prefix, names in TOOLS.items() for name in names} | {f"mcp__claude_ai_{name}" for name in ("Claude_Docs", "Claude_Fleets", "Google_Drive", "Notion", "Canva", "Supabase", "Context7", "Mermaid_Chart",
                                                                                                                    "Hugging_Face", "PDF_Viewer", "Three_js_3D_Viewer")}
# Nothing of a run is kept on the disk, large answers neither, and it waits for the connector before it begins.
SURROUNDINGS = {"MCP_CONNECTION_NONBLOCKING": "0", "ENABLE_TOOL_SEARCH": "false", "ENABLE_MCP_LARGE_OUTPUT_FILES": "false", "MAX_MCP_OUTPUT_TOKENS": "200000", "CLAUDE_CODE_SKIP_PROMPT_HISTORY": "1",
                "CLAUDE_CODE_DISABLE_AUTO_MEMORY": "1", "CLAUDE_CODE_SKIP_PLUGIN_MCP_SERVERS": "1", "DISABLE_AUTOUPDATER": "1", "DISABLE_TELEMETRY": "1", "DISABLE_ERROR_REPORTING": "1"}

SIGNED_OUT, GONE, SPENT, AWAY = "signed_out", "gone", "spent", "away"  # "" is none of them: only this one thing could not be read
RESTS_S = {SIGNED_OUT: 300.0, GONE: 300.0, SPENT: 1800.0, AWAY: 30.0}  # so long after a failure nobody tries again


def why(of: str = SERVER, state: str = "") -> str:
    """Why ``state`` cannot be read, in plain words, and of which connector."""
    his = HIS[of]
    return {SIGNED_OUT: f"이 컴퓨터의 Claude 로그인이 풀려서 {his}을 읽을 수 없다. 컴퓨터에서 Claude에 다시 로그인해야 한다",
            GONE: f"Claude에 연결해 둔 {NAMES[of]}가 끊겨서 {his}을 읽을 수 없다. claude.ai의 커넥터 설정에서 다시 연결해야 한다",
            SPENT: f"Claude 사용량을 다 써서 지금은 {his}을 읽을 수 없다", AWAY: f"{his}에 지금은 닿지 못했다"}.get(state, "")


# The one hook of every run: it lets the tool be called only with an input of the file it is given, each one once, and nothing else: what the model
# writes on its own never reaches a connector that changes something of his. It stands in the folder of the run, in memory, and goes with it.
EXACT = """import json, os, sys
try:
    allowed = [json.loads(line) for line in open(sys.argv[1]) if line.strip()]
    asked = json.load(sys.stdin).get("tool_input")
    for n, one in enumerate(allowed):
        if one == asked:
            try:
                os.close(os.open(f"{sys.argv[1]}.used{n}", os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600))
                sys.exit(0)
            except FileExistsError:
                pass  # this one has been called: an entry is not put in twice, a mail not sent twice
    print("벨로디가 만든 입력이 아니거나 이미 한 번 불렀다. 받은 입력을 한 번씩 그대로 쓴다.", file=sys.stderr)
except Exception:
    print("입력을 확인하지 못했다.", file=sys.stderr)
sys.exit(2)
"""


class Unread(Exception):
    """It cannot be read now. The text is for him and the mind, and holds nothing of what has come."""

    def __init__(self, state: str = "", until: float = 0.0, of: str = SERVER, text: str = "", undone: bool = False):
        said = text or why(of, state) or f"{'회사' if of == SERVER else '구글'} 계정에서 이것을 읽지 못했다"
        super().__init__(said + (f". {moment(until)}에 다시 쓸 수 있다" if state == SPENT and until > time.time() else ""))
        self.state, self.until, self.of = state, until, of
        self.undone = undone  # it is known that nothing was called: what would have changed something has not


def moment(at: float) -> str:
    when = datetime.fromtimestamp(at, HERE)
    return f"{when.month}월 {when.day}일 {'오전' if when.hour < 12 else '오후'} {when.hour % 12 or 12}시" + (f" {when.minute}분" if when.minute else "")


# ------------------------------------------------------------- how it stands


def _kept_at(of: str) -> Path:
    return {SERVER: STATE, GOOGLE: GOOGLE_STATE, GMAIL: GMAIL_STATE}[of]


def state(of: str = SERVER) -> dict:
    """``state``: "" (never tried), "on" or why the last try failed; ``at`` when that was; ``until`` when his quota is back; ``read`` when something was last read."""
    kept = _kept_at(of)
    try:
        read = json.loads(kept.read_text())
        return read if isinstance(read, dict) and read.get("state") in ("on", SIGNED_OUT, GONE, SPENT, AWAY) else {"state": ""}
    except (OSError, ValueError):
        return {"state": ""}


def there(of: str = SERVER) -> bool:
    """Whether there is such a connector, also when it cannot be used just now."""
    return state(of)["state"] not in ("", GONE)


def _note(state_: str, until: float = 0.0, read: bool = False, of: str = SERVER) -> None:
    now, before = time.time(), state(of)
    if state_ == AWAY and before["state"] in ("", GONE):  # that says nothing about whether there is one
        state_ = before["state"] or GONE
    kept = {"state": state_, "at": now, "until": until, "read": now if read else before.get("read", 0.0)}
    try:
        kept_path = _kept_at(of)
        kept_path.parent.mkdir(parents=True, exist_ok=True)
        part = kept_path.with_name(f"{kept_path.name}.{os.getpid()}.{threading.get_ident()}")
        part.write_text(json.dumps(kept))
        part.replace(kept_path)
    except OSError as exc:
        log.warning("the state is not kept: %s", type(exc).__name__)


def look(of: str = SERVER, again: bool = False) -> None:
    """Whether the connector is there and he is signed in. It starts Claude Code and stops it before anything is asked, so it costs nothing of his quota."""
    last = state(of)
    if again or last["state"] in ("", GONE, SIGNED_OUT) and time.time() - last.get("at", 0.0) > RESTS_S[GONE]:
        try:
            _run(PREFIX[of] + {SERVER: CALENDAR, GOOGLE: "list_events", GMAIL: "search_threads"}[of], None)
            if state(of)["state"] != SPENT or state(of)["until"] < time.time():  # this does not show that it is spent
                _note("on", of=of)
        except Unread as exc:
            _note(exc.state, exc.until, of=of)


# ------------------------------------------------------------------- one run


def ask(tool: str, inputs: list[dict]) -> list[list[dict]]:
    """What ``tool`` gives for each of ``inputs``, all asked for at once: the parts of its answer, as it gave them."""
    of = next(of for of, prefix in PREFIX.items() if tool.startswith(prefix))
    last = state(of)
    if last["state"] in (SIGNED_OUT, GONE, SPENT, AWAY) and time.time() < last["at"] + RESTS_S[last["state"]]:
        raise Unread(last["state"], last["until"], of=of, undone=True)
    started = time.monotonic()
    try:
        found = _run(tool, inputs)
    except Unread as exc:
        if exc.state:
            _note(exc.state, exc.until, of=of)
        raise
    _note("on", read=True, of=of)
    log.info("%s: %d parts in %.1fs", tool.rpartition("__")[2], sum(map(len, found)), time.monotonic() - started)
    return found


def _shut(tool: str) -> str:
    """``--disallowedTools`` of a run: every tool beside its own, by name, and every connector it is not of."""
    mine = tool.rpartition("__")[0]
    return ",".join(sorted((_denied | {prefix[:-2] for prefix in TOOLS if prefix[:-2] != mine}) - {tool}))


def _command(tool: str, asked: Path) -> list[str]:
    """One turn, one tool, and the hook that lets it be called only with an input of ``asked``: what the model writes besides never reaches it."""
    gate = {"hooks": {"PreToolUse": [{"matcher": tool, "hooks": [{"type": "command", "command": f"{sys.executable} {asked.parent / 'exact.py'} {asked}", "timeout": 10}]}]}}
    return [CLAUDE, "-p", "--model", MODEL, "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--max-turns", "1", "--tools", "", "--setting-sources", "", "--disable-slash-commands",
            "--no-chrome", "--permission-mode", "dontAsk", "--permission-prompts", "none", "--settings", json.dumps(gate),
            "--system-prompt", "You call the tool you are told to call, with exactly the inputs you are given, all in one message. You say nothing.",
            "--allowedTools", tool, "--disallowedTools", _shut(tool)]


def _run(tool: str, inputs: list[dict] | None) -> list[list[dict]]:
    """``inputs`` None: only whether it could be asked."""
    if tool.rpartition("__")[2] not in KNOWN.get(tool.rpartition("__")[0] + "__", ()):
        raise ValueError("no such way")
    of = next(of for of, prefix in PREFIX.items() if tool.startswith(prefix))
    for attempt in range(2):
        try:
            return _once(tool, inputs)
        except _More as exc:  # denied by name from now on
            log.warning("tools nobody knew: %s", ", ".join(sorted(exc.args[0]))[:400])
            _denied.update(exc.args[0])
            # The prompt was sent before init. Even if we never saw the call, retrying a write could do it twice.
            if inputs is not None and tool not in _READ_ONLY:
                raise Unread(AWAY, of=of) from None
        except Unread as exc:  # it says of which connector it speaks
            raise Unread(exc.state, exc.until, of=of, undone=attempt == 0 and exc.undone) from None
    raise Unread(AWAY, of=of)


class _More(Exception):
    """The run has tools besides the one it is for."""


def _once(tool: str, inputs: list[dict] | None) -> list[list[dict]]:
    memory = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"))
    folder = Path(tempfile.mkdtemp(prefix="velody-company-", dir=memory if memory.is_dir() else None))
    (folder / "empty").mkdir()
    asked = folder / "asked.jsonl"  # the inputs alone: what the hook lets through, and nothing else
    asked.write_text("".join(json.dumps(one, ensure_ascii=False) + "\n" for one in inputs or ()))
    (folder / "exact.py").write_text(EXACT)
    env = {key: value for key, value in os.environ.items() if key in ("HOME", "PATH", "USER", "LANG")} | SURROUNDINGS | {"XDG_CACHE_HOME": str(folder / "cache"), "CLAUDE_CODE_TMPDIR": str(folder)}
    prompt = "" if inputs is None else f"Call {tool} {len(inputs)} time(s), once with each of these inputs:\n" + "\n".join(json.dumps(one, ensure_ascii=False) for one in inputs)
    run = None
    try:
        # What he looks for goes in through the pipe: a command line can be read by every program of this machine.
        run = subprocess.Popen(_command(tool, asked), cwd=folder / "empty", env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, start_new_session=True)
        threading.Thread(target=_give, args=(run, prompt or "."), daemon=True).start()
        lines: queue.Queue = queue.Queue()
        threading.Thread(target=_take, args=(run, lines), daemon=True).start()
        return _follow(lines, tool, inputs)
    except OSError as exc:
        log.warning("claude does not start: %s", type(exc).__name__)
        raise Unread(GONE, undone=run is None) from None
    finally:
        threading.Thread(target=_end, args=(run, folder)).start()  # nobody waits for that


def _give(run: subprocess.Popen, prompt: str) -> None:
    try:
        run.stdin.write(prompt.encode())
        run.stdin.close()
    except OSError:
        pass  # it has ended


def _take(run: subprocess.Popen, lines: queue.Queue) -> None:
    for row in run.stdout:
        lines.put(row)
    lines.put(None)


def _end(run: subprocess.Popen | None, folder: Path) -> None:
    """Asked to end, it clears away what it has noted about itself."""
    if run is not None:
        for sign in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(run.pid, sign)
                run.wait(3)
            except ProcessLookupError:
                break
            except subprocess.TimeoutExpired:
                continue
        run.wait()
        run.stdout.close()
    shutil.rmtree(folder, ignore_errors=True)


def _follow(lines: queue.Queue, tool: str, inputs: list[dict] | None) -> list[list[dict]]:
    until, asked, found, spent = time.monotonic() + LIMIT_S, {}, {}, 0.0
    while True:
        try:
            row = lines.get(timeout=max(until - time.monotonic(), 0.0))
        except queue.Empty:
            log.warning("no answer in %.0fs", LIMIT_S)
            raise Unread(AWAY) from None
        if row is None:
            log.warning("claude ended without an answer")
            raise Unread(SPENT, spent, undone=not asked) if spent else Unread(AWAY)
        try:
            event = json.loads(row)
            kind = event["type"]
        except (ValueError, KeyError, TypeError):
            continue
        if kind == "system" and event.get("subtype") == "init":
            stands = {server.get("name"): server.get("status") for server in event.get("mcp_servers") or ()}
            if tool not in event["tools"]:
                log.warning("no connector: %s", stands.get(next(name for name, prefix in PREFIX.items() if tool.startswith(prefix))))
                raise Unread(GONE if stands else SIGNED_OUT, undone=True)
            if more := set(event["tools"]) - {tool}:
                raise _More(more)
            if inputs is None:
                return []
        elif kind == "rate_limit_event":
            about = event.get("rate_limit_info") or {}
            spent = float(about.get("resetsAt") or 0.0) or 1.0 if about.get("status") == "rejected" else 0.0
        elif kind == "assistant":
            if event.get("error"):
                log.warning("claude says no: %.40s", event["error"])
                raise Unread({"authentication_failed": SIGNED_OUT, "oauth_org_not_allowed": SIGNED_OUT, "rate_limit": SPENT, "billing_error": SPENT}.get(event["error"], AWAY), spent, undone=not asked)
            for part in event["message"]["content"]:
                if part.get("type") == "tool_use":
                    if part.get("name") != tool or part.get("input") not in inputs:
                        log.warning("it was not asked what it should have been")
                        raise Unread("", undone=not asked)  # the hook refuses that input
                    if part["input"] not in asked.values():  # a second call with the same input is refused by the hook, and its refusal is nobody's answer
                        asked[part["id"]] = part["input"]
        elif kind == "user":
            for part in event["message"]["content"]:
                if isinstance(part, dict) and part.get("type") == "tool_result" and part.get("tool_use_id") in asked:
                    if part.get("is_error"):
                        said = part.get("content")
                        if isinstance(said, list):
                            said = " ".join(one.get("text", "") for one in said if isinstance(one, dict))
                        if "needs to be connected in claude.ai" in str(said):  # the connector is on the account and is not connected: nobody can use it
                            raise Unread(GONE, undone=len(inputs or ()) == 1)  # of several, another may have been done
                        log.warning("the tool has failed")
                        raise Unread("")
                    found[inputs.index(asked[part["tool_use_id"]])] = _parts(part.get("content"))
            if len(found) == len(inputs):
                return [found[n] for n in range(len(inputs))]
        elif kind == "result":
            log.warning("claude is done and has not asked: %.40s", event.get("subtype"))
            raise Unread(SPENT, spent, undone=not asked) if spent else Unread(AWAY, undone=not asked)


def _parts(content) -> list[dict]:
    """Every part of an answer is a piece of JSON; what is none is a remark of the connector (``remark``), and that nothing came is no part at all."""
    found = []
    for part in [{"text": content}] if isinstance(content, str) else content or ():
        if str(part.get("text") or "").endswith("completed with no output)"):  # Claude Code says so for an answer with nothing in it
            continue
        text = str(part.get("text") or "")
        try:
            said = json.loads(text[text.find("\n{") + 1:] if not text.startswith(("{", "[")) and "\n{" in text else text)  # a write answers in words, and then what it has done
        except ValueError:
            said = None
        found.append(said if isinstance(said, dict) else {"remark": len(part.get("text") or "")})
    return found


# ------------------------------------------------------------------ calendar

AROUND = timedelta(days=14)  # the connector finds only what begins and ends in the time it is asked about, and a holiday is longer than a day
SURE_S = 3600.0  # so long it is known of an entry whether it is private
_private: dict[str, tuple[bool, float]] = {}


def events(first: datetime, last: datetime) -> list[dict]:
    """The entries of his calendar that touch this time, every one of a series by itself: all of them, or none and why. What is called off is
    left out, and of each it is told whether it is ``private``."""
    about = {"query": "*", "afterDateTime": _iso(first - AROUND), "beforeDateTime": _iso(last + AROUND), "order": "oldest", "limit": PAGE}
    pages = ask(OF_SERVER + CALENDAR, [about | {"offset": PAGE * n} for n in range(2)])
    total = next((part["totalResultCount"] for part in pages[0] if isinstance(part.get("totalResultCount"), int)), None if pages[0] else 0)  # nothing at all came: there is nothing
    if total is None or total > PAGE * PAGES:
        log.warning("the number of entries is %s", "unknown" if total is None else "too large")
        raise Unread(AWAY)
    if total > 2 * PAGE:
        pages += ask(OF_SERVER + CALENDAR, [about | {"offset": at} for at in range(2 * PAGE, total, PAGE)])
    found = {part["id"]: part for page in pages for part in page if "start" in part}
    if len(found) < total:
        log.warning("%d of %d entries have come", len(found), total)
        raise Unread(AWAY)
    near = [event for event in found.values() if not event.get("isCancelled") and here(event["start"]) < last and here(event["end"]) >= first]
    return [event | {"private": private} for event, private in zip(near, _are_private(near))]


def _are_private(entries: list[dict]) -> list[bool]:
    """The list does not say it; each entry by itself does. Of its other contents nothing is looked at."""
    now = time.monotonic()
    new = [event for event in entries if event["id"] not in _private or now - _private[event["id"]][1] > SURE_S]
    for at in range(0, len(new), PAGE):
        for event, (said, *_) in zip(new[at:at + PAGE], ask(OF_SERVER + WHOLE, [{"uri": event["uri"]} for event in new[at:at + PAGE]])):
            if "sensitivity" not in said:
                raise Unread(AWAY)
            _private[event["id"]] = said["sensitivity"] != "normal", now
    return [_private[event["id"]][0] for event in entries]


def here(at: dict) -> datetime:
    """A time of the connector as it is on this clock."""
    return datetime.fromisoformat(at["dateTime"]).replace(tzinfo=ZoneInfo(at.get("ianaTimeZone") or at["timeZone"])).astimezone(HERE).replace(tzinfo=None)


def _iso(at: datetime) -> str:
    return (at if at.tzinfo else at.replace(tzinfo=HERE)).isoformat(timespec="seconds")


# ---------------------------------------------------------------------- mail

ID = "company:"  # before the id of a mail: which account it leads back to
BODY_CHARS = 20_000


def mails(asked: dict) -> dict:
    """The mails that fit (``private_read.search`` says what it is made of), the newest first."""
    # The index knows no field for the subject, and a folder goes with no days beside words: what it cannot be asked for is looked at here.
    words = [*asked["words"], *asked["subject"]]
    if any("@" not in one for one in asked["to"]) or len(asked["to"]) > 1:
        raise Unread("", text="회사 계정에서는 받는 사람을 메일 주소 하나로만 찾을 수 있다")
    about = {"limit": PAGE} | ({"query": " ".join(words)} if words else {}) | ({"recipient": asked["to"][0]} if asked["to"] else {}) | ({"sender": " ".join(asked["from"])} if asked["from"] else {})
    sent, by_index = asked["where"] == "sent", bool(words or asked["to"])
    if sent:
        about["folderName"] = "Sent Items"
    if not (sent and by_index):
        about |= {key: _iso(at) for key, at in (("afterDateTime", asked["since"]), ("beforeDateTime", asked["until"])) if at}
    if asked["where"] == "inbox" and not by_index and not asked["from"]:
        about["order"] = "newest"  # of the inbox alone
    more = (asked["unread"] or asked["attachments"] or asked["subject"] or asked["max"] > PAGE) and not (sent and by_index)  # such a search has no second page
    pages = ask(OF_SERVER + MAILS, [about | {"offset": PAGE * n} for n in range(3 if more else 1)])
    found = {part["uri"]: part for page in pages for part in page if str(part.get("uri")).startswith(MAIL)}
    fit = sorted((mail for mail in found.values() if not mail.get("isDraft") and _fits(mail, asked)), key=lambda mail: mail["receivedDateTime"], reverse=True)
    return {"mails": [{"id": ID + mail["uri"][len(MAIL):], "subject": mail.get("subject") or "", "from": who(mail.get("senderName"), mail.get("sender")), "at": f"{_at(mail):%Y-%m-%d %H:%M}", "unread": mail.get("isRead") is False,
                       "attachments": mail.get("hasAttachments") is True, "begins": " ".join((mail.get("summary") or "").split())[:300]} for mail in fit[:asked["max"]]],
            "more": len(fit) > asked["max"] or sum("uri" in part for part in pages[-1]) == PAGE, "looked_in": "the sent mails" if sent else "the inbox" if "order" in about else "all folders, deleted and junk mail too"}


MAIL = "mail:///messages/"


def _fits(mail: dict, asked: dict) -> bool:
    at, subject = _at(mail), (mail.get("subject") or "").lower()
    return not (asked["since"] and at < asked["since"] or asked["until"] and at >= asked["until"] or asked["unread"] and mail.get("isRead") or asked["attachments"] and not mail.get("hasAttachments")
                or any(word.lower() not in subject for word in asked["subject"]))


def mail(id: str) -> dict:
    """One mail: its text, bounded, with what it answers below it, and of what is attached the names."""
    if not id.startswith(ID) or not re.fullmatch(r"[A-Za-z0-9_%=+-]+", id[len(ID):]):
        raise Unread("", text="그런 메일이 없다")
    ((said, *_),) = ask(OF_SERVER + WHOLE, [{"uri": MAIL + id[len(ID):]}])
    if "body" not in said:
        raise Unread("", text="그런 메일이 없다")
    body = said["body"] or {}
    text = plain(body.get("content") or "") if body.get("contentType") == "html" else body.get("content") or ""
    names = [one.get("name") or "" for one in said.get("attachments") or () if not one.get("isInline")]
    return {"id": id, "subject": said.get("subject") or "", "from": who(**(said.get("sender") or {})), "to": [who(**one) for one in (said.get("toRecipients") or ())[:20]], "cc": [who(**one) for one in (said.get("ccRecipients") or ())[:20]],
            "at": f"{_at(said):%Y-%m-%d %H:%M}", "text": text[:BODY_CHARS] + (" [...]" if len(text) > BODY_CHARS else ""), **({"attachments": names} if names else {})}


def plain(page: str) -> str:
    page = re.sub(r"(?is)<(style|script|head)\b.*?</\1>|<!--.*?-->", "", page)
    page = html.unescape(re.sub(r"<[^>]*>", "", re.sub(r"(?i)<br\b[^>]*>|</(?:p|div|tr|li|h\d)>", "\n", page)))
    return re.sub(r"\s*\n\s*", "\n", re.sub(r"[^\S\n]+", " ", page)).strip()


def _at(mail: dict) -> datetime:
    return datetime.fromisoformat(mail["receivedDateTime"]).astimezone(HERE)


def who(name: str | None = "", address: str | None = "", **_) -> str:
    address = "" if address and address.upper().startswith("/O=") else address  # what Exchange names a sent copy by: no address anybody knows
    return f"{name} <{address}>" if name and address and name != address else address or name or ""


if __name__ == "__main__":
    today = datetime.now(HERE).replace(hour=0, minute=0, second=0, microsecond=0, tzinfo=None)
    try:
        print(f"회사 일정을 읽었습니다. 오늘부터 이레 동안 {len(events(today, today + timedelta(days=7)))}개입니다.")
    except Unread as exc:
        print(f"읽지 못했습니다. {exc}.")
        raise SystemExit(1) from None
