"""Intent -> action lane for the voice gateway.

Runs off the audio path: every recognised utterance is classified by the
router; intents that need hands are executed here while Haru keeps talking.
Results reach the phone as cards/scenes/music and the boss's ears as an exact
spoken report (``PhoneSession.report``).
"""

from __future__ import annotations

import asyncio
import contextlib
import dataclasses
import json
import logging
import os
import re
import time
from datetime import date, datetime
from pathlib import Path
from typing import Any

import phrases
import protocol
from weather import WEEKDAYS

log = logging.getLogger("velody.actions")

PUBLIC_HOST = os.environ.get("VELODY_PUBLIC_HOST", "100.97.34.29")
MEDIA_BASE = f"http://{PUBLIC_HOST}:8120/media/"
OFFER_TTL_S = {"music": 180, "update": 900, "dev": 6 * 3600}
# "#41·#39·#37", "PR #36", "이슈 #35": numbers the boss never sees, so Velody never says them.
ISSUE_REF_RE = re.compile(r"(?:(?:PR|이슈)\s*)?#\d+(?:\s*[·,/]\s*#\d+)*")
# Requests whose answer must be checked first: the conversation is held while the action runs.
ACK_TEXT = {
    "weather": "네, 확인해 볼게요.",
    "time": "네, 알려 드릴게요.",
    "rex_status": "네, 확인해 볼게요.",
    "research": "알겠어요. 찾아 볼게요.",
    "rex_command": "네, 전달해 볼게요.",
    "dev": "알겠어요. 시작할게요.",
    "music": "네, 찾아 볼게요.",
    "recall": "잠시만요.",
}
ACK_DELAY_S = 0.6  # answer faster than this and no acknowledgement is spoken
# Questions about what was just said or known; a "memory" intent on these is a classifier mistake.
RECALL_QUESTION_RE = re.compile(r"(?:했지|했잖아|뭐라고|몇\s*도|무슨 말|어떤 노래|누가|언제|어디서|알았어)\??$|[?？]$")
STATE_FILE = Path.home() / ".local/share/velody/state.json"


def load_state() -> dict:
    with contextlib.suppress(Exception):
        return json.loads(STATE_FILE.read_text())
    return {}


def save_state(state: dict) -> None:
    STATE_FILE.parent.mkdir(parents=True, exist_ok=True)
    tmp = STATE_FILE.with_suffix(".tmp")
    tmp.write_text(json.dumps(state, ensure_ascii=False))
    tmp.chmod(0o600)
    tmp.replace(STATE_FILE)


def _has_batchim(word: str) -> bool:
    """True when the last spoken syllable ends in a consonant (받침).

    Hangul uses the jamo; digits and Latin letters use their Korean reading."""
    for ch in reversed(word.strip()):
        if "가" <= ch <= "힣":
            return (ord(ch) - 0xAC00) % 28 != 0
        if ch.isdigit():
            return ch in "013678"
        if ch.isalpha():
            return ch.lower() in "lmnr"
        if ch in ")]}\"'」』":
            continue
        return False
    return False


def josa(word: str, with_batchim: str, without: str) -> str:
    """Attach the particle that fits ``word`` (은/는, 이/가, 으로/로, 이에요/예요)."""
    if with_batchim == "으로" and word and "가" <= word[-1] <= "힣" and (ord(word[-1]) - 0xAC00) % 28 == 8:
        return word + without
    return word + (with_batchim if _has_batchim(word) else without)


def _norm(text: str) -> str:
    return re.sub(r"[^0-9a-z가-힣]+", "", (text or "").lower())


def temp_ko(celsius: float) -> str:
    value = round(celsius)
    return f"영하 {-value}도" if value < 0 else f"{value}도"


def time_ko(now: datetime) -> str:
    """Spoken Korean clock time: '오후 3시 7분'."""
    period = "오전" if now.hour < 12 else "오후"
    hour = now.hour % 12 or 12
    if now.minute == 0:
        return f"{period} {hour}시"
    return f"{period} {hour}시 {now.minute}분"


def short_title(track: dict) -> str:
    title = str(track.get("title") or "")
    try:
        import music

        title = music._clean_title(title) or title
    except Exception:
        pass
    if " - " in title:
        title = title.split(" - ", 1)[1].strip() or title
    return title[:40]


def speech_brief(text: str, limit: int = 160) -> str:
    """First sentences of ``text`` that fit ``limit`` characters, for speaking."""
    text = " ".join((text or "").split())
    if len(text) <= limit:
        return text
    out = ""
    for part in text.replace("다. ", "다.|").replace("요. ", "요.|").split("|"):
        if len(out) + len(part) > limit:
            break
        out += part + " "
    return (out.strip() or text[:limit]).strip()


def without_issue_refs(text: str) -> str:
    """``text`` without issue and PR numbers, which mean nothing to the boss when spoken."""
    return re.sub(r"[ \t]{2,}", " ", ISSUE_REF_RE.sub("", text or ""))


def answers_by_clip(session, intent, text: str) -> bool:
    """Chat that Velody answers with a spoken clip instead of the conversation: any question, and
    anything said while a song plays (the conversation is closed then)."""
    return intent.kind == "chat" and (session.music_playing or phrases.asks(text))


class Actions:
    """Executes intents for one gateway; one instance shared by all phones."""

    def __init__(self, deps, *, router=None, roles=None, music=None, weather=None, scenes=None, observer=None,
                 devloop=None, agent=None):
        self.deps = deps
        self.router = router
        self.roles = roles
        self.music = music
        self.weather = weather
        self.scenes = scenes
        self.observer = observer
        self.devloop = devloop
        self.agent = agent
        self.state = load_state()
        self._dev_watch: asyncio.Task | None = None
        self._ready: dict[str, asyncio.Future] = {}
        self._playlist = 0  # which playlist prefetch work belongs to
        self._background: set[asyncio.Task] = set()

    # ------------------------------------------------------------ helpers

    def spawn(self, coro) -> asyncio.Task:
        """Fire-and-forget work (scenes, prefetch) that must not delay speech."""
        task = asyncio.ensure_future(coro)
        self._background.add(task)
        task.add_done_callback(self._background.discard)
        return task

    async def card(self, session, card: dict) -> None:
        errors = protocol.validate_card(card)
        if errors:
            log.warning("invalid card %s: %s", card.get("id"), errors)
            return
        await session.send_json(protocol.msg("card", card=card))

    async def scene(self, session, ctx: dict) -> None:
        if self.scenes is None:
            return
        history = session.context.setdefault("scenes", [])
        ctx.setdefault("now", datetime.now())
        scene = await asyncio.to_thread(self.scenes.scene_for, ctx, list(history[-6:]), None, self.creative)
        history.append(scene)
        await session.send_json(protocol.msg("scene", scene=scene))

    def creative(self, prompt: str) -> str:
        return self.roles.call_role("creative", [{"role": "user", "content": prompt}], max_tokens=300).text

    def location(self, session) -> dict | None:
        loc = session.location
        if loc and loc.get("lat") is not None:
            self.state["location"] = {"lat": loc["lat"], "lon": loc["lon"], "ts": time.time()}
            save_state(self.state)
            return loc
        return self.state.get("location")

    async def busy(self, session, coro):
        session.busy_actions += 1
        try:
            return await coro
        finally:
            session.busy_actions -= 1

    # ------------------------------------------------------------- intents

    async def on_user_text(self, session, text: str) -> None:
        offers = self.live_offers(session)
        newest = max(offers, key=lambda kind: offers[kind]["at"]) if offers else None
        offer = {"kind": newest, "kinds": sorted(offers), "query": offers[newest].get("query", "")} if newest else None
        if offer and newest == "dev":
            offer["id"] = offers["dev"].get("task_id")
        ctx = {"turns": session.transcript[-6:], "pending_offer": offer}
        intent = await asyncio.to_thread(self.router.classify, text, ctx)
        log.info("intent %s (%s %.2f) for %r", intent.kind, intent.source, intent.confidence, text[:80])
        if session.early_held:
            # The look-ahead stopped the conversation; keep it stopped only for checked requests.
            session.early_held = False
            if intent.kind not in ACK_TEXT:
                await session.release_haru()
        handler = getattr(self, f"do_{intent.kind}", None)
        if handler is None:
            return
        ack = None
        # The conversation must not guess at facts being checked, nor comment on an approval: the
        # action speaks for itself (a result, or music starting).
        stop_haru = intent.kind in ACK_TEXT or intent.kind in ("approve", "reject") or answers_by_clip(session, intent, text)
        try:
            if stop_haru:
                await session.hold_haru()
            if intent.kind in ACK_TEXT:
                ack = asyncio.create_task(self.acknowledge(session, intent.kind))
            await self.busy(session, handler(session, intent, text))
        except Exception as exc:
            log.exception("action %s failed", intent.kind)
            await session.report("앗, 그건 처리하다가 문제가 생겼어요. 다시 한 번 말씀해 주실래요?")
        finally:
            if ack is not None:
                ack.cancel()
            if stop_haru:
                await session.release_haru()

    async def acknowledge(self, session, kind: str) -> None:
        await asyncio.sleep(ACK_DELAY_S)
        if session.held:
            await session.ack(ACK_TEXT[kind])

    # ------------------------------------------------------------ offers
    #
    # One slot per kind. A casual "응"/"좋아 틀어줘" answers the newest music or
    # update offer; a pull request is merged or closed only by an explicit phrase
    # ("승인", "머지", "반려" -> intent.args.target == "dev") or the card button.

    def offer(self, session, kind: str, **data) -> None:
        session.context.setdefault("offers", {})[kind] = {**data, "at": time.time()}

    def live_offers(self, session) -> dict[str, dict]:
        offers = session.context.setdefault("offers", {})
        now = time.time()
        for kind in [k for k, o in offers.items() if now - o.get("at", 0) > OFFER_TTL_S.get(k, 300)]:
            offers.pop(kind)
        return offers

    async def do_approve(self, session, intent, text):
        await self.answer_offer(session, intent, True, text)

    async def do_reject(self, session, intent, text):
        await self.answer_offer(session, intent, False, text)

    async def answer_offer(self, session, intent, approved: bool, text: str = "") -> None:
        offers = self.live_offers(session)
        if (intent.args or {}).get("target") == "dev":
            said_for = (intent.args or {}).get("task_id")
            if "dev" not in offers:
                await session.report("지금 승인을 기다리는 PR은 없어요.")
            elif said_for and offers["dev"].get("task_id") != said_for:
                # Another PR took the slot while the boss was speaking: never let the decision land on it.
                await session.report("확인하려던 PR이 방금 바뀌었어요. 카드를 보고 다시 말씀해 주세요.")
            else:
                await self.resolve_offer(session, "dev", approved)
            return
        casual = [kind for kind in ("music", "update") if kind in offers]
        if casual:
            kind = max(casual, key=lambda k: offers[k]["at"])
            if kind == "music" and not approved and intent.source != "rules":
                # "여섯 곡을 고르면 안 돼", "고르지 말고 차트대로": not a plain no but how to pick again.
                query = offers["music"].get("query", "")
                again = dataclasses.replace(intent, kind="music", query=query, args={"action": "play", "query": query})
                await self.do_music(session, again, f"{text} (앞서 요청: {query})")
                return
            await self.resolve_offer(session, kind, approved)
        elif "dev" in offers:
            await session.report("PR은 '승인' 또는 '반려'라고 분명히 말씀하시거나 카드의 버튼을 눌러 주세요.")
        else:
            await session.report("지금 기다리고 있는 제안은 없어요.")

    async def do_chat(self, session, intent, text):
        """Small talk stays with the conversation, which answers on its own. Questions are answered
        here with a clip written from the conversation record: the speech model guesses their
        answers or re-reads old reports (measured 2026-12-22). While a song plays the conversation is
        closed, so Velody answers whenever the boss is talking to it; the microphone hears lyrics too."""
        if not answers_by_clip(session, intent, text):
            return
        if session.music_playing and not session.addressed():
            log.info("ignored while music plays (Velody not called): %r", text[:60])
            return
        history = "\n".join(f"{'보스' if role == 'user' else '벨로디'}: {line}" for role, line in session.transcript[-12:])
        listening = " 보스는 지금 음악을 듣고 있다." if session.music_playing else ""
        prompt = (
            f"너는 벨로디, 보스의 Rex 세션 관리자이자 다정한 개인 비서다.{listening}\n"
            f"대화 기록:\n{without_issue_refs(history) or '(없음)'}\n\n보스가 방금 한 말: {text}\n"
            "보스에게 말하듯 한국어 해요체 한두 문장으로 짧게 답한다. 대화 기록에 근거해 답하고, 확인하지 않은 사실, "
            "작업 결과, 숫자는 지어내지 않으며 모르면 확인해 보겠다고 한다. 이슈나 PR 번호 같은 식별자는 말하지 않는다. "
            "답만 쓴다."
        )
        reply = await asyncio.to_thread(self.roles.call_role, "quick", [{"role": "user", "content": prompt}], 200)
        answer = speech_brief(without_issue_refs(reply.text), 200)
        if answer:
            await session.report(answer)

    async def do_memory(self, session, intent, text):
        memory = self.deps.memory
        found = memory.detect_correction(text) if memory is not None else None
        if found:
            wrong, right = found
            memory.learn_correction(wrong, right)
            await session.report(f"알겠어요. 앞으로 {josa(wrong, '은', '는')} {josa(right, '으로', '로')} 알아들을게요.")
            return
        if intent.source != "rules" and RECALL_QUESTION_RE.search(text):
            # The classifier mistook a question about what was just said for a remember request.
            # Nothing to store: the conversation answers it from the transcript.
            return
        if memory is not None:
            memory.record("user", text, session.id, source="remember")
        await session.report("기억해 둘게요.")

    async def do_recall(self, session, intent, text):
        """Answer a question about what was just said from the transcript itself (exact numbers)."""
        history = "\n".join(f"{'보스' if role == 'user' else '벨로디'}: {line}" for role, line in session.transcript[-12:])
        prompt = (
            f"대화 기록:\n{history or '(없음)'}\n\n보스의 후속 질문: {text}\n"
            "기록에만 근거해 보스에게 말하듯 한두 문장으로 답한다. 기록에 없는 내용은 보충하지 않는다. "
            '답이 기록에 없으면 found를 false로 둔다. 반드시 JSON 하나만: {"found": true, "answer": "..."}'
        )
        found, answer = False, ""
        try:
            raw = await asyncio.to_thread(self.roles.call_role, "quick", [{"role": "user", "content": prompt}], 400, True)
            data = json.loads(raw.text)
            found, answer = bool(data.get("found")), str(data.get("answer") or "").strip()
        except Exception as exc:
            log.warning("recall failed: %s", exc)
        if not found or not answer:
            await session.report("그건 제가 방금 말하지 않았어요. 새로 확인해 볼까요?")
            return
        await session.report(answer)

    async def do_rex_status(self, session, intent, text):
        lines: list[str] = []
        waiting: list[dict] = []
        if self.observer is not None:
            lines = await asyncio.to_thread(self.observer.tab_brief, 8)
            waiting = await asyncio.to_thread(self.observer.waiting_decisions)
        items = [{"title": line.lstrip("- ")[:90], "status": ""} for line in lines[:8]]
        card = {"id": "rex-status", "kind": "briefing", "title": "Rex 작업 현황",
                "subtitle": f"탭 {len(lines)}개 · 결정 대기 {len(waiting)}개",
                "blocks": [{"type": "metric", "label": "결정 대기", "value": str(len(waiting)), "unit": "개"},
                           {"type": "list", "items": items or [{"title": "관찰된 탭이 아직 없어요"}]}]}
        await self.card(session, card)
        if not lines:
            await session.report("아직 관찰된 Rex 탭이 없어요.")
            return
        said = "\n".join(line for role, line in session.transcript[-12:] if role == "assistant")[-1200:]
        summary = await asyncio.to_thread(self.summarize_for_speech, "Rex 탭 현황", "\n".join(lines), text, said)
        await session.report(summary)

    def summarize_for_speech(self, topic: str, facts: str, question: str, said: str = "") -> str:
        facts, said = without_issue_refs(facts), without_issue_refs(said)
        earlier = f"벨로디가 이 대화에서 이미 한 말:\n{said}\n\n" if said else ""
        prompt = (
            f"보스의 질문: {question}\n\n{earlier}{topic} 원자료:\n{facts[:6000]}\n\n"
            "벨로디가 보스에게 소리 내어 말할 답을 한국어 해요체 2~3문장, 140자 이내로 써라. "
            "보스의 질문에 곧바로 답한다. 결정이 필요한 것이 있으면 그것부터 말하되, 이미 한 말과 같은 내용이면 "
            "'아까 말씀드린 그대로예요'처럼 짧게 줄이고 되풀이하지 않는다. 결정 대기는 그 탭의 에이전트가 탭에서 "
            "보스의 답을 기다린다는 뜻이고, 벨로디와 나눈 대화는 그 탭에 전달되지 않는다. "
            "이슈나 PR 번호, 해시 같은 식별자는 말하지 않고 무슨 작업인지 쉬운 말로 말한다. "
            "이름은 원자료 그대로. 원자료에 없는 내용은 쓰지 않는다. 답만 출력."
        )
        try:
            answer = self.roles.call_role("quick", [{"role": "user", "content": prompt}], max_tokens=300).text
            return speech_brief(without_issue_refs(answer), 200)
        except Exception as exc:
            log.warning("speech summary failed: %s", exc)
            return speech_brief(facts, 160)

    async def do_weather(self, session, intent, text):
        loc = self.location(session)
        if not loc:
            await session.report("아직 위치를 못 받았어요. 휴대폰 위치 권한을 켜 주시면 바로 알려 드릴게요.")
            return
        when = (intent.args or {}).get("when")
        days = self.weather.day_offsets(when, date.today())
        if days != [0]:
            await self.forecast_days(session, loc, days, when)
            return
        w = await asyncio.to_thread(self.weather.current, loc["lat"], loc["lon"])
        place = await asyncio.to_thread(self.weather.place_name, loc["lat"], loc["lon"])
        await self.card(session, self.weather.weather_card(w, place))
        rain = max((h.precip_prob for h in w.hourly), default=0)
        tail = f" 오늘 강수 확률은 최대 {rain:.0f}퍼센트예요." if rain else ""
        where = place or "지금 계신 곳"
        await session.report(f"{josa(where, '은', '는')} {josa(w.label_ko, '이고', '고')}, {temp_ko(w.temp_c)}예요. "
                             f"체감은 {temp_ko(w.feels_c)}고요.{tail}")
        self.spawn(self.scene(session, {"weather": w}))

    async def forecast_days(self, session, loc, days: list[int], when: str | None = None) -> None:
        """"내일 비 와?", "금요일 날씨", "주말 날씨": that day's forecast, never today's weather relabelled."""
        asked = (when or "").replace(" ", "")
        spoken = next((name for name in WEEKDAYS if name in asked), None)  # "금요일" stays "금요일", not "글피"
        place = await asyncio.to_thread(self.weather.place_name, loc["lat"], loc["lon"])
        where = place or "지금 계신 곳"
        for day in days[:2]:
            f = await asyncio.to_thread(self.weather.forecast, loc["lat"], loc["lon"], day, label=spoken)
            await self.card(session, self.weather.day_card(f, place))
            period = f.label
            if len(days) > 1:
                period = "월화수목금토일"[date.fromisoformat(f.date).weekday()] + "요일"
            if f.precip_max >= 30:
                rain = f" {f.peak_hour}쯤 {'눈' if f.is_snow else '비'} 올 확률이 {f.precip_max:.0f}퍼센트예요."
            else:
                rain = " 비 소식은 없어요."
            await session.report(
                f"{josa(where, '은', '는')} {period} {josa(f.label_ko, '이고', '고')}, 최고 {temp_ko(f.temp_max)}예요. "
                f"최저는 {temp_ko(f.temp_min)}고요.{rain}"
            )

    async def do_time(self, session, intent, text):
        await session.report(f"지금은 {josa(time_ko(datetime.now()), '이에요', '예요')}.")

    async def do_scene(self, session, intent, text):
        ctx: dict[str, Any] = {"request": intent.query or text}
        if "날씨" in text:
            loc = self.location(session)
            if loc:
                ctx["weather"] = await asyncio.to_thread(self.weather.current, loc["lat"], loc["lon"])
        await self.scene(session, ctx)
        await session.report("이런 분위기 어때요?")

    async def do_music(self, session, intent, text):
        action = (intent.args or {}).get("action") or "play"
        if action in ("stop", "pause", "resume", "next"):
            if action in ("resume", "next"):
                await session.music_requested()
            await session.send_json(protocol.msg("music", action="stop" if action == "stop" else action, track=None, tracks=[]))
            if action == "stop":
                await session.report("음악을 멈췄어요.")
            return
        args = intent.args or {}
        query = " ".join(part for part in (args.get("mood"), args.get("query") or intent.query or text) if part)
        request = session.context["music_request"] = session.context.get("music_request", 0) + 1
        tracks = await self.curate(session, query, text)
        if tracks is None:
            # The boss named a chart or list the conversation has not covered yet: look it up first,
            # then pick from what was found.
            await session.report("먼저 그 목록부터 확인해 볼게요.")
            tracks = (await self.curate(session, query, text) or []) if await self.research_list(session, text) else []
        if len(tracks) < 2:
            tracks = await asyncio.to_thread(self.music.playlist, query, 6)
        if request != session.context.get("music_request"):
            return  # a newer music request took over while this one was being prepared
        if not tracks:
            await session.report("딱 맞는 노래를 못 찾았어요. 다른 느낌으로 말씀해 주실래요?")
            return
        self.offer(session, "music", tracks=tracks, query=query)
        self.ready(tracks[0])
        await session.send_json(protocol.msg("music", action="offer", track=None, tracks=tracks))
        first = tracks[0]
        name = f"{first['artist']}의 {short_title(first)}" if first.get("artist") else short_title(first)
        await session.report(f"{len(tracks)}곡을 준비했어요. 첫 곡은 {josa(name, '이에요', '예요')}. 이대로 틀어 드릴까요?")

    async def curate(self, session, query: str, text: str, count: int = 6) -> list[dict] | None:
        """Pick real songs like a DJ (LLM), then find one clean upload per song.

        A chart or list from the conversation is played as it is, in its order and length; None
        means the boss named one the conversation has not covered yet. Otherwise the boss's taste
        and recent plays steer the pick so every request sounds a little different."""
        played = [f"{t['artist']} - {t['title']}" for t in self.state.get("played", [])[-30:]]
        taste = ""
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                taste = self.deps.memory.card_context(400)
        hits: list[dict] = []
        with contextlib.suppress(Exception):
            hits = await asyncio.to_thread(self.music.search, query, 8)
        heard = "\n".join(f"- {h['title']} ({h.get('artist', '')})" for h in hits) or "(없음)"
        history = "\n".join(f"{'보스' if role == 'user' else '벨로디'}: {line}" for role, line in session.transcript[-10:])
        research = without_issue_refs(session.context.get("research", ""))[:2500]
        prompt = (
            f"보스가 음악을 요청했다: \"{text}\" (핵심: {query}).\n"
            f"최근 대화:\n{without_issue_refs(history) or '(없음)'}\n"
            f"최근 조사 결과(전문):\n{research or '(없음)'}\n"
            f"유튜브에서 같은 말로 찾은 영상:\n{heard}\n"
            "말은 음성 인식을 거쳤으니 가수나 곡 이름의 철자가 틀렸을 수 있다(예: '리셋느'는 '리센느'). 가수나 곡을 "
            "말했으면 위 검색 결과에서 그 가수와 곡을 찾아 정확한 이름으로 쓴다.\n"
            "보스가 대화나 조사 결과에 나온 차트나 목록을 말하면('아까 그 차트', '1위부터 10위까지', '탑텐') 새로 고르지 "
            "말고 그 곡을 그 순서 그대로, 말한 수만큼 쓴다. 차트나 순위를 말했는데 최근 대화와 조사 결과에 그 목록이 "
            "없으면 songs를 비우고 need_list를 true로 둔다.\n"
            f"보스에 대해 아는 것: {taste or '아직 없음'}\n"
            f"최근에 들은 곡(겹치지 않게): {', '.join(played) or '없음'}\n"
            f"특정 곡을 말했으면 그 곡을 첫 번째로 넣고 어울리는 곡을 잇는다. 가수를 말했으면 그 가수의 곡으로 고른다. "
            f"분위기 요청이면 실제로 존재하는 곡 {count + 2}개를 다양한 가수로 고른다. 지난번과 똑같은 선곡은 피한다. "
            "원곡 제목과 원곡 가수를 정확히 쓴다. count에는 틀 곡 수를 쓴다(목록이면 그 길이, 아니면 "
            f"{count}).\n"
            '반드시 JSON 하나만: {"need_list": false, "count": 6, "songs": [{"title": "...", "artist": "..."}]}'
        )
        try:
            raw = await asyncio.to_thread(self.roles.call_role, "quick", [{"role": "user", "content": prompt}], 900, True)
            data = json.loads(raw.text)
            if data.get("need_list"):
                return None
            songs = [s for s in data.get("songs", []) if s.get("title") and s.get("artist")]
            count = max(1, min(int(data.get("count") or count), 12))
        except Exception as exc:
            log.warning("music curation failed: %s", exc)
            return []
        songs = songs[: count + 2]
        found = await asyncio.gather(*(asyncio.to_thread(self.music.search, f"{s['artist']} {s['title']} 가사", 4)
                                       for s in songs), return_exceptions=True)
        tracks, seen = [], set()
        for song, hits in zip(songs, found):
            if isinstance(hits, BaseException) or not hits:
                continue
            key = _norm(song["title"])
            hit = next((h for h in hits if key and key in _norm(h["title"]) and h["id"] not in seen), None)
            if hit is None:
                continue
            seen.add(hit["id"])
            tracks.append({**hit, "title": song["title"].strip(), "artist": song["artist"].strip()})
        return tracks[:count]

    def ready(self, track: dict) -> asyncio.Future:
        """Download + lyrics once per track; concurrent callers share the work."""
        task = self._ready.get(track["id"])
        if task is not None and task.done() and not task.cancelled() and task.exception() is None \
                and not Path(track.get("_path", "")).is_file():
            task = None  # the media file was evicted from the cache: download again
            self._ready.pop(track["id"], None)
        if task is None:
            task = asyncio.ensure_future(self._prepare(track))
            self._ready[track["id"]] = task
        return task

    async def _prepare(self, track: dict) -> dict:
        try:
            path = await asyncio.to_thread(self.music.prepare, track["id"])
        except Exception:
            self._ready.pop(track["id"], None)
            raise
        lyrics = None
        with contextlib.suppress(Exception):
            lyrics = await asyncio.to_thread(self.music.lyrics, track["title"], track.get("artist", ""),
                                             track.get("duration_ms", 0))
        track["lyrics"] = lyrics or []
        track["url"] = MEDIA_BASE + Path(path).name
        track["_path"] = str(path)
        return track

    async def resolve_offer(self, session, kind: str, approved: bool) -> None:
        offers = self.live_offers(session)
        # A music offer is only consumed once its first song is actually ready (see below).
        offer = offers.get(kind) if kind == "music" else offers.pop(kind, None)
        if not offer:
            await session.report("지금 기다리고 있는 제안은 없어요.")
            return
        if kind == "dev":
            await self.dev_decision(session, offer["task_id"], approved)
            return
        if kind == "update":
            if approved:
                await session.send_json(protocol.msg("app_update", version=offer.get("version", "")))
                await session.report("업데이트를 받을게요. 설치 화면이 뜨면 설치를 눌러 주세요.")
            else:
                await session.report("알겠어요. 업데이트는 설정에서 언제든 받을 수 있어요.")
            return
        if not approved:
            offers.pop("music", None)
            await session.send_json(protocol.msg("music", action="offer", track=None, tracks=[]))
            await session.report("알겠어요. 어떤 느낌으로 다시 찾아볼까요?")
            return
        tracks = offer["tracks"]
        try:
            first = await self.ready(tracks[0])
        except Exception as exc:
            # Keep the offer: the boss can say "틀어줘" again (or tap the card) once the download works.
            log.warning("music prepare failed for %s: %s", tracks[0].get("id"), exc)
            await session.report("그 곡을 받아 오다가 문제가 생겼어요. 다시 말씀해 주시면 한 번 더 해 볼게요.")
            return
        offers.pop("music", None)
        play = {k: v for k, v in first.items() if not k.startswith("_")}
        await session.music_requested()
        await session.send_json(protocol.msg("music", action="play", track=play, tracks=[play]))
        self.remember_played(first)
        await self.scene(session, {"music": {"title": first["title"], "artist": first.get("artist", ""), "mood": offer.get("query", "")}})
        session.context["playlist"] = {"tracks": tracks, "query": offer.get("query", "")}
        self._playlist += 1
        self.spawn(self.prefetch(session, tracks[1:], self._playlist))

    async def prefetch(self, session, tracks: list[dict], playlist: int) -> None:
        for track in tracks:
            try:
                ready = await self.ready(track)
            except Exception as exc:
                log.warning("prefetch %s failed: %s", track.get("id"), exc)
                continue
            if playlist != self._playlist:
                return  # another playlist took over while this song was downloading
            ready = {k: v for k, v in ready.items() if not k.startswith("_")}
            await session.send_json(protocol.msg("music", action="queue", track=ready, tracks=[ready]))

    def remember_played(self, track: dict) -> None:
        played = [t for t in self.state.get("played", []) if t.get("id") != track.get("id")]
        played.append({"id": track.get("id"), "title": track.get("title", ""), "artist": track.get("artist", ""),
                       "ts": time.time()})
        self.state["played"] = played[-100:]
        save_state(self.state)

    async def on_playback(self, session, data: dict) -> None:
        track_id = data.get("track_id")
        if not track_id or track_id == session.context.get("now_playing"):
            return
        session.context["now_playing"] = track_id
        playlist = session.context.get("playlist") or {}
        track = next((t for t in playlist.get("tracks", []) if t.get("id") == track_id), None)
        if track:
            self.remember_played(track)
            await self.scene(session, {"music": {"title": track["title"], "artist": track.get("artist", ""),
                                                 "mood": playlist.get("query", "")}})

    async def do_research(self, session, intent, text):
        await self.ask_agent(session, text, "조사")

    async def do_rex_command(self, session, intent, text):
        await self.ask_agent(session, text, "Rex 작업")

    async def ask_agent(self, session, text: str, topic: str) -> None:
        card_id = f"agent-{int(time.time())}"
        await self.card(session, {"id": card_id, "kind": "briefing", "title": f"{topic} 중", "subtitle": text[:60],
                                  "blocks": [{"type": "progress", "value": 0.2, "label": "벨로디가 확인하고 있어요"}]})
        context = []
        if self.observer is not None:
            with contextlib.suppress(Exception):
                context.append("Rex 탭 현황:\n" + "\n".join(await asyncio.to_thread(self.observer.tab_brief, 12)))
        if self.deps.memory is not None:
            with contextlib.suppress(Exception):
                context.append("보스에 대해 아는 것:\n" + self.deps.memory.agent_context(2000))
        loc = self.location(session)
        if loc:
            context.append(f"휴대폰 위치: 위도 {loc['lat']}, 경도 {loc['lon']}")
        context.append(f"현재 시각: {datetime.now():%Y-%m-%d %H:%M}")
        prompt = "\n\n".join(context) + f"\n\n보스의 요청(음성): {text}\n최종 답은 소리 내어 읽기 좋은 한국어 2~4문장으로."
        result = await asyncio.to_thread(self.agent.ask, prompt, 300.0)
        answer = str(result.get("answer") or "").strip() if result.get("ok") else ""
        if not answer:
            await session.send_json(protocol.msg("card_patch", id=card_id, ops=[{"op": "remove"}]))
            await session.report("이번 건은 답을 못 만들었어요. 조금 다르게 말씀해 주실래요?")
            return
        session.context["research"] = answer  # in full: speech keeps only the first sentences
        await session.send_json(protocol.msg("card_patch", id=card_id, ops=[
            {"op": "set", "key": "title", "value": topic},
            {"op": "set_block", "index": 0, "block": {"type": "text", "text": answer[:1200], "size": "m"}}]))
        await session.report(speech_brief(answer, 220))

    async def research_list(self, session, text: str) -> bool:
        """Look up the whole chart or ranking the boss named, to pick songs from it; speaks nothing."""
        prompt = (
            f"현재 시각: {datetime.now():%Y-%m-%d %H:%M}\n\n보스의 요청(음성): {text}\n"
            "요청한 차트나 순위의 곡을 하나도 빠짐없이 순위 순서대로 '순위. 가수 - 제목' 한 줄씩 쓴다. 기준(차트 이름, 시각)을 첫 줄에 쓴다."
        )
        result = await asyncio.to_thread(self.agent.ask, prompt, 300.0)
        answer = str(result.get("answer") or "").strip() if result.get("ok") else ""
        if answer:
            session.context["research"] = answer
        return bool(answer)

    # ------------------------------------------------------------ dev loop

    async def polish(self, text: str, turns: list) -> str:
        """The boss's words as he meant them, for the caption: spacing, spelling and misheard names fixed."""
        history = "\n".join(f"{'보스' if role == 'user' else '벨로디'}: {line}" for role, line in turns)
        prompt = (
            f"최근 대화:\n{without_issue_refs(history) or '(없음)'}\n\n음성 인식이 받아 적은 보스의 말: {text}\n"
            "보스가 실제로 한 말로 다듬어라. 띄어쓰기, 맞춤법, 문장부호를 고치고 앞뒤 대화와 가수·곡·앱·탭 이름에 비추어 "
            "잘못 들린 단어만 바로잡는다. 뜻을 바꾸거나 말을 보태거나 빼지 않는다. 다듬은 문장 하나만 쓴다."
        )
        result = await asyncio.to_thread(self.roles.call_role, "quick", [{"role": "user", "content": prompt}], 120)
        return result.text.strip().strip('"')

    async def do_dev(self, session, intent, text):
        if self.devloop is None:
            await session.report("개발 루프가 아직 준비되지 않았어요.")
            return
        title = text
        with contextlib.suppress(Exception):
            raw = await asyncio.to_thread(self.roles.call_role, "quick", [{"role": "user", "content":
                f"Write a concise English GitHub issue title (max 70 chars) for this Korean request. Title only.\n\n{text}"}], 60)
            title = raw.text.strip().strip('"')[:80]
        task = await asyncio.to_thread(self.devloop.start, text, title)
        await self.card(session, self.devloop.card(task))
        await session.report(self.devloop.speech(task))
        self.watch_dev(session)

    def watch_dev(self, session) -> None:
        if self._dev_watch is None or self._dev_watch.done():
            self._dev_watch = asyncio.create_task(self._dev_loop(session))

    async def _dev_loop(self, session) -> None:
        seen: dict[str, str] = {}
        while True:
            await asyncio.sleep(15)
            tasks = await asyncio.to_thread(self.devloop.active)
            if not tasks:
                return
            for task in tasks:
                if task.stage == "merged":
                    task = await asyncio.to_thread(self.devloop.release_status, task)
                else:
                    task = await asyncio.to_thread(self.devloop.poll, task)
                if seen.get(task.id) == task.stage:
                    continue
                seen[task.id] = task.stage
                await self.card(session, self.devloop.card(task))
                if task.stage == "awaiting_approval":
                    self.offer(session, "dev", task_id=task.id)
                elif task.stage == "released" and task.version:
                    self.offer(session, "update", version=task.version)
                if task.stage in ("awaiting_approval", "released", "failed"):
                    await session.report(self.devloop.speech(task))

    async def dev_decision(self, session, task_id: str, approved: bool) -> None:
        task = next((t for t in await asyncio.to_thread(self.devloop.active) if t.id == task_id), None)
        if task is None:
            await session.report("그 개발 건을 찾지 못했어요.")
            return
        if approved:
            await session.report("CI 통과를 기다리고 있어요.")
        task = await asyncio.to_thread(self.devloop.approve if approved else self.devloop.reject, task,
                                       *(() if approved else ("보스가 음성으로 반려",)))
        await self.card(session, self.devloop.card(task))
        await session.report(self.devloop.speech(task))
        self.watch_dev(session)

    # ------------------------------------------------------------- control

    async def on_control(self, session, data: dict) -> None:
        kind = data.get("type")
        if kind == "card_action":
            card_id, action = str(data.get("card_id") or ""), str(data.get("action") or "")
            if action in ("install_update", "later"):
                # The phone installs whatever the latest release manifest says, so the
                # button works even after the spoken offer expired.
                if "update" not in self.live_offers(session):
                    self.offer(session, "update", version="")
                await self.busy(session, self.resolve_offer(session, "update", action == "install_update"))
            elif card_id.startswith("dev-") and action in ("approve", "reject"):
                self.offer(session, "dev", task_id=card_id[4:])
                await self.busy(session, self.resolve_offer(session, "dev", action == "approve"))
            elif card_id == "music-offer":
                await self.busy(session, self.resolve_offer(session, "music", action == "approve"))
        elif kind == "playback":
            await self.on_playback(session, data)


def install(deps) -> Actions:
    import agent_tmux
    import music
    import roles
    import router
    import scenes
    import weather

    observer = None
    with contextlib.suppress(Exception):
        import rex_observer

        observer = rex_observer.RexObserver()
        observer.run_forever(30)
    devloop = None
    with contextlib.suppress(Exception):
        import dev_loop

        devloop = dev_loop.DevLoop()
    actions = Actions(deps, router=router, roles=roles, music=music, weather=weather, scenes=scenes,
                      observer=observer, devloop=devloop, agent=agent_tmux)
    deps.on_user_text = actions.on_user_text
    deps.polish = actions.polish
    deps.is_check = lambda text: router.rule_kind(text) in ACK_TEXT or phrases.asks(text)
    deps.on_control = actions.on_control
    return actions
