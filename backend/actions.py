"""Intent -> action lane for the voice gateway.

Runs off the audio path: every recognised utterance is classified by the
router; intents that need hands are executed here while Haru keeps talking.
Results are delivered as cards to the phone and as a spoken ``report`` to the
boss through a Haru session rollover.
"""

from __future__ import annotations

import asyncio
import json
import logging
import re
import subprocess
import time
from typing import Any

import protocol
from voice_gateway import PhoneSession

log = logging.getLogger("velody.actions")

MUSIC_MEDIA_URL = "http://100.97.34.29:8120/media/"


def _summarize_sessions(snapshot: list[dict], limit: int = 6) -> str:
    if not snapshot:
        return "열린 Rex 세션이 없다."
    parts = []
    for session in snapshot[:limit]:
        label = session.get("label") or session.get("session_id", "")[:8]
        blocks = session.get("blocks") or []
        if not blocks:
            parts.append(f"{label}(탭 없음)")
            continue
        states = [str(b.get("state") or "idle") for b in blocks]
        working = sum(1 for s in states if s in ("working", "waiting_user", "waiting_external", "blocked", "failed"))
        waiting = [b for b in blocks if b.get("waiting_user")]
        detail = f"작업 중 {working}개" if working else "대기"
        if waiting:
            question = str(waiting[0].get("pending_question") or "")[:120]
            detail += f", 보스 결정 대기: {question}"
        parts.append(f"{label}({detail})")
    return "; ".join(parts)


def session_card(snapshot: list[dict]) -> dict:
    blocks = []
    if not snapshot:
        blocks.append(protocol_block_text("열린 Rex 세션이 없어요."))
    for session in snapshot[:4]:
        label = session.get("label") or session.get("session_id", "")[:8]
        items = []
        for b in (session.get("blocks") or [])[:5]:
            title = b.get("flow_title") or b.get("title") or b.get("block_label") or "탭"
            items.append({"title": title[:60], "subtitle": str(b.get("pending_question") or b.get("last_activity") or "")[:80],
                          "status": str(b.get("state") or "idle")})
        blocks.append({"type": "list", "title": label, "items": items} if False else
                      {"type": "text", "text": f"{label}: " + ", ".join(i["title"] for i in items)[:200], "size": "m"})
    return {"id": "sessions", "kind": "briefing", "title": "Rex 세션", "blocks": blocks}


def protocol_block_text(text: str, size: str = "m") -> dict:
    return {"type": "text", "text": text, "size": size}


async def _rex(command: list[str], timeout: float = 25.0) -> Any:
    def call():
        out = subprocess.run(["rex", *command], capture_output=True, text=True, timeout=timeout)
        return out.stdout

    return await asyncio.to_thread(call)


async def rex_snapshot() -> list[dict]:
    try:
        raw = await _rex(["ls", "--json"], 12)
        data = json.loads(raw)
    except Exception as exc:
        log.warning("rex ls failed: %s", exc)
        return []
    out = []
    for s in data.get("sessions", []):
        entry = {"session_id": s.get("session_id"), "label": s.get("label") or ""}
        try:
            blocks = json.loads(await _rex(["block", "ls", "-s", entry["session_id"], "--json"], 12))
            entry["blocks"] = [{"block_id": b.get("block_id"), "block_label": b.get("label"), "state": b.get("state") or "idle",
                                "title": b.get("title") or ""} for b in blocks.get("blocks", [])]
        except Exception:
            entry["blocks"] = []
        out.append(entry)
    return out


async def run_omp(prompt: str, timeout: float = 240.0) -> str:
    def call():
        out = subprocess.run(
            ["omp", "-p", "--no-session", "--no-title", "--auto-approve", "--model", "opencodex/local/dmvm-flash",
             "--thinking", "low", prompt],
            capture_output=True, text=True, timeout=timeout, cwd="/home/feel_so_good/yhzion/velody-android")
        return (out.stdout or "").strip()

    return await asyncio.to_thread(call)


def install(deps) -> None:
    from datetime import datetime

    import router
    import scenes
    import weather as weather_mod

    async def on_user_text(session: PhoneSession, text: str) -> None:
        intent = await asyncio.to_thread(
            router.classify, text, {"transcript": session.transcript[-6:], "pending": bool(session.context.get("pending"))})
        log.info("intent %s for %r", intent.kind, text[:60])
        if intent.kind == "chat":
            return
        if intent.kind in ("approve", "reject"):
            await resolve_offer(session, intent.kind == "approve")
            return
        if intent.kind == "memory":
            found = deps.memory.detect_correction(text) if deps.memory is not None else None
            if found:
                wrong, right = found
                deps.memory.learn_correction(wrong, right)
                await session.report(f"앞으로 '{wrong}'을(를) '{right}'으로 알아듣겠다.")
            return
        if intent.kind == "rex_status":
            session.busy_actions += 1
            try:
                snap = await rex_snapshot()
                await session.send_json(protocol.msg("card", card=session_card(snap)))
                await session.report("Rex 세션 조회 결과: " + _summarize_sessions(snap))
            finally:
                session.busy_actions -= 1
            return
        if intent.kind == "weather":
            session.busy_actions += 1
            try:
                loc = session.location or {"lat": 36.3272, "lon": 127.4453}
                w = await asyncio.to_thread(weather_mod.current, loc["lat"], loc["lon"])
                place = await asyncio.to_thread(weather_mod.place_name, loc["lat"], loc["lon"])
                card = weather_mod.weather_card(w, place)
                await session.send_json(protocol.msg("card", card=card))
                scene = scenes.scene_for({"weather": w, "now": datetime.now()}, history=session.context.setdefault("scenes", []))
                session.context["scenes"].append(scene)
                await session.send_json(protocol.msg("scene", scene=scene))
                await session.report(f"{place or '현재 위치'} 날씨: {w.label_ko}, 기온 {w.temp_c:.0f}도, 체감 {w.feels_c:.0f}도.")
            finally:
                session.busy_actions -= 1
            return
        if intent.kind == "music":
            await handle_music(session, intent.args.get("action") or "play", intent.args.get("query") or intent.query)
            return
        if intent.kind == "scene":
            scene = scenes.scene_for({"request": intent.query, "now": datetime.now()}, history=session.context.setdefault("scenes", []))
            session.context["scenes"].append(scene)
            await session.send_json(protocol.msg("scene", scene=scene))
            await session.report(f"'{intent.query}' 분위기로 화면을 바꿨다.")
            return
        if intent.kind in ("rex_command", "dev", "research"):
            session.busy_actions += 1
            try:
                await session.send_json(protocol.msg("assistant_text", delta="확인하고 있어요. "))
                answer = await run_omp(text)
                await session.report(answer[:500])
            finally:
                session.busy_actions -= 1
            return

    async def resolve_offer(session: PhoneSession, approved: bool) -> None:
        offer = session.context.pop("pending", None)
        if not offer:
            await session.report("승인을 기다리는 제안이 없다.")
            return
        if not approved:
            await session.send_json(protocol.msg("music", action="stop"))
            await session.report("알겠어요. 다른 노래를 찾아볼게요.")
            return
        await session.send_json(protocol.msg("music", action="play", track=offer["track"], tracks=offer["tracks"]))
        await session.report(f"{offer['track']['title']}부터 틀게요.")

    async def handle_music(session: PhoneSession, action: str, query: str) -> None:
        import music as music_mod

        session.busy_actions += 1
        try:
            if action == "stop":
                session.context.pop("pending", None)
                await session.send_json(protocol.msg("music", action="stop"))
                await session.report("노래를 멈췄어요.")
                return
            if action == "next":
                await session.send_json(protocol.msg("music", action="next"))
                await session.report("다음 곡으로 넘어갈게요.")
                return
            tracks = await asyncio.to_thread(music_mod.search, query or "신나는 노래", 5)
            if not tracks:
                await session.report("그런 노래를 찾지 못했어요. 다른 걸로 볼까요?")
                return
            lyrics = await asyncio.to_thread(music_mod.lyrics, tracks[0]["title"], tracks[0]["artist"], tracks[0]["duration_ms"])
            if lyrics:
                tracks[0]["lyrics"] = lyrics
            if len(tracks) > 1:
                offer = {"track": tracks[0], "tracks": tracks[:4]}
                session.context["pending"] = offer
                await session.send_json(protocol.msg("music", action="offer", tracks=tracks[:4]))
                await session.send_json(protocol.msg("card", card={
                    "id": "music-offer", "kind": "approval", "title": "이 노래들로 틀어드릴까요?",
                    "blocks": [{"type": "list", "items": [{"title": f"{t['title']} — {t['artist']}"} for t in tracks[:4]]},
                               {"type": "actions", "actions": [{"id": "approve", "label": "이걸로 틀어줘", "style": "primary"},
                                                                 {"id": "reject", "label": "다른 노래", "style": "secondary"}]}]}))
                await session.report(f"'{tracks[0]['title']}' 포함 {min(4, len(tracks))}곡을 찾았어요. 이 중에 틀어드릴까요?")
            else:
                await session.send_json(protocol.msg("music", action="play", track=tracks[0], tracks=[tracks[0]]))
                await session.report(f"'{tracks[0]['title']}' 틀게요.")
        finally:
            session.busy_actions -= 1

    async def on_control(session: PhoneSession, data: dict) -> None:
        kind = data.get("type")
        if kind == "card_action":
            card_id, action = str(data.get("card_id") or ""), str(data.get("action") or "")
            if card_id == "music-offer":
                await resolve_offer(session, action == "approve")
            elif card_id == "sessions" and action.startswith("open:"):
                await session.send_json(protocol.msg("card", card={"id": "detail", "kind": "text", "title": action[5:],
                                                                   "blocks": [{"type": "text", "text": "탭 상세는 다음 단계에서 연결됩니다."}]}))
        elif kind == "music":
            await handle_music(session, str(data.get("action") or ""), "")

    deps.on_user_text = on_user_text
    deps.on_control = on_control
