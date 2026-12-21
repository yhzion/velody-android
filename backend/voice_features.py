#!/usr/bin/env python3
"""velody voice features used by the bridge.

Everything here is workstation-side. The Fold8 app only records audio, captures
front-camera frames, uploads them, and waits for the result; embeddings,
speaker/face matching, STT, transcript refinement and conversation compaction
run here (voice service + opencodex/coralbricks deepseek-v4.1-flash-value).
"""

from __future__ import annotations

import base64
import hashlib
import json
import math
import os
import re
import secrets
import threading
import time
import urllib.error
import urllib.request
from typing import Any

VOICE_URL = os.environ.get("VELODY_VOICE_URL", "http://127.0.0.1:8130").rstrip("/")
LLM_URL = os.environ.get("VELODY_LLM_URL", "http://127.0.0.1:10100/v1/chat/completions")
LLM_MODEL = os.environ.get("VELODY_LLM_MODEL", "coralbricks/deepseek-v4.1-flash-value")
LLM_API_KEY = os.environ.get("VELODY_LLM_API_KEY", "opencodex-loopback")
LLM_REASONING = os.environ.get("VELODY_LLM_REASONING", "low")
GATE_TOKEN_TTL = float(os.environ.get("VELODY_GATE_TOKEN_TTL", "120"))

VOICE_EMBED_DIM = 192
FACE_EMBED_DIM = 128
VOICE_MODEL = "speechbrain/spkrec-ecapa-voxceleb"
FACE_MODEL = "opencv/yunet-2023mar+sface-2021dec"

FILLERS = {
    "어", "음", "으", "아", "응", "네", "예", "긁", "음미",
    "um", "uh", "hmm", "erm", "like", "you", "know",
    "그", "저", "좀", "뭐", "이", "그게", "그거", "저기",
}

SUMMARY_CATEGORIES = (
    ("decisions", "사용자 결정"),
    ("correction_dictionary", "교정 사전"),
    ("ongoing_work", "진행 중인 작업"),
    ("pending_questions", "대기 중인 질문"),
    ("recent_facts", "최근 사실"),
    ("rejected_requests", "거부된 요청"),
)


# ---------------------------------------------------------------------------
# HTTP helpers


def http_post_json(url: str, payload: dict, timeout: float = 60.0, headers: dict | None = None) -> dict:
    hdrs = {"Content-Type": "application/json"}
    if headers:
        hdrs.update(headers)
    req = urllib.request.Request(
        url,
        data=json.dumps(payload, ensure_ascii=False).encode("utf-8"),
        headers=hdrs,
        method="POST",
    )
    try:
        with urllib.request.urlopen(req, timeout=timeout) as r:
            return json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        body = e.read().decode("utf-8", "replace")[:800]
        raise RuntimeError(f"HTTP {e.code} from {url}: {body}") from e


def http_get_json(url: str, timeout: float = 3.0) -> dict:
    with urllib.request.urlopen(url, timeout=timeout) as r:
        return json.loads(r.read().decode("utf-8"))


def voice_call(path: str, payload: dict, timeout: float = 30.0) -> dict:
    return http_post_json(VOICE_URL + path, payload, timeout=timeout)


def call_llm(messages: list[dict], max_tokens: int = 600, timeout: float = 45.0, reasoning_effort: str | None = None) -> dict:
    payload = {
        "model": LLM_MODEL,
        "messages": messages,
        "max_tokens": max_tokens,
        "reasoning_effort": reasoning_effort or LLM_REASONING,
    }
    return http_post_json(LLM_URL, payload, timeout=timeout, headers={"Authorization": f"Bearer {LLM_API_KEY}"})


def voice_health() -> dict:
    try:
        return http_get_json(VOICE_URL + "/health", timeout=2.0)
    except Exception as e:
        return {"ok": False, "error": str(e)[:200]}


def llm_health() -> bool:
    try:
        with urllib.request.urlopen("http://127.0.0.1:10100/healthz", timeout=2.0) as r:
            return 200 <= r.status < 300
    except Exception:
        return False


# ---------------------------------------------------------------------------
# embeddings and gate tokens


def cosine(a, b) -> float:
    pairs = zip(a, b)
    dot = 0.0
    na = 0.0
    nb = 0.0
    for x, y in pairs:
        x = float(x)
        y = float(y)
        dot += x * y
        na += x * x
        nb += y * y
    if na <= 0 or nb <= 0:
        return 0.0
    return dot / math.sqrt(na * nb)


def normalize_embedding(values, dim: int) -> list[float]:
    if not isinstance(values, list) or len(values) != dim:
        raise ValueError(f"expected {dim}-dim embedding")
    arr = [float(v) for v in values]
    norm = math.sqrt(sum(v * v for v in arr))
    if norm <= 0:
        raise ValueError("zero embedding")
    return [v / norm for v in arr]


def mean_embedding(embeddings: list[list[float]]) -> list[float]:
    if not embeddings:
        raise ValueError("no embeddings")
    dim = len(embeddings[0])
    out = [0.0] * dim
    for emb in embeddings:
        for i, v in enumerate(emb):
            out[i] += float(v)
    norm = math.sqrt(sum(v * v for v in out))
    if norm <= 0:
        raise ValueError("zero mean embedding")
    return [v / norm for v in out]


def mean_pairwise(embeddings: list[list[float]]) -> float:
    if len(embeddings) < 2:
        return 1.0
    vals = []
    for i in range(len(embeddings)):
        for j in range(i + 1, len(embeddings)):
            vals.append(cosine(embeddings[i], embeddings[j]))
    return sum(vals) / len(vals) if vals else 1.0


def _clamp(value: float, low: float, high: float) -> float:
    return max(low, min(high, value))


_gate_lock = threading.Lock()
_gate_tokens: dict[str, dict] = {}


def _issue_gate_token(audio_sha: str) -> str:
    now = time.time()
    token = secrets.token_hex(24)
    with _gate_lock:
        for key, rec in list(_gate_tokens.items()):
            if rec.get("expires", 0) < now:
                _gate_tokens.pop(key, None)
        _gate_tokens[token] = {"audio_sha": audio_sha, "expires": now + GATE_TOKEN_TTL}
    return token


def _consume_gate_token(token: str, audio_sha: str) -> bool:
    if not token:
        return False
    with _gate_lock:
        rec = _gate_tokens.pop(token, None)
    return bool(rec and rec.get("audio_sha") == audio_sha and rec.get("expires", 0) >= time.time())


def _audio_sha(audio_b64: str) -> str:
    return hashlib.sha256(base64.b64decode(audio_b64 or "")).hexdigest()


def _profile_embeddings(profile: dict) -> tuple[list[float], list[float], float, float]:
    if not isinstance(profile, dict):
        raise ValueError("profile required")
    voice = normalize_embedding(profile.get("voice_embedding"), int(profile.get("voice_dim") or VOICE_EMBED_DIM))
    face = normalize_embedding(profile.get("face_embedding"), int(profile.get("face_dim") or FACE_EMBED_DIM))
    voice_threshold = float(profile.get("voice_threshold") or 0.60)
    face_threshold = float(profile.get("face_threshold") or 0.45)
    return voice, face, voice_threshold, face_threshold


# ---------------------------------------------------------------------------
# voiceprint enrollment and verification


def voiceprint_enroll(req: dict) -> dict:
    samples = req.get("samples")
    if not isinstance(samples, list) or not samples:
        return {"ok": False, "error": "no_samples", "detail": "등록할 음성·얼굴 샘플이 없습니다."}
    samples = samples[:5]
    voice_embeddings: list[list[float]] = []
    face_embeddings: list[list[float]] = []
    for idx, sample in enumerate(samples, 1):
        if not isinstance(sample, dict):
            return {"ok": False, "error": "invalid_sample", "detail": f"{idx}번째 샘플이 올바르지 않습니다."}
        audio_b64 = str(sample.get("audio_wav_b64") or sample.get("audio_b64") or "")
        face_b64 = str(sample.get("face_jpeg_b64") or sample.get("face_b64") or "")
        if not audio_b64:
            return {"ok": False, "error": "no_audio", "detail": f"{idx}번째 음성 샘플이 없습니다."}
        if not face_b64:
            return {"ok": False, "error": "no_face", "detail": "얼굴 이미지가 없습니다. 전면 카메라에 얼굴이 보여야 등록됩니다."}
        try:
            voice = voice_call("/embed", {"audio_wav_b64": audio_b64})
        except Exception as e:
            return {"ok": False, "error": "voice_service", "detail": str(e)[:300]}
        if not voice.get("ok"):
            return {"ok": False, "error": "voice_service", "detail": str(voice.get("error") or "embedding failed")[:300]}
        try:
            face = voice_call("/face_embed", {"face_jpeg_b64": face_b64, "rotation": int(sample.get("rotation") or 0)})
        except Exception as e:
            return {"ok": False, "error": "voice_service", "detail": str(e)[:300]}
        if not face.get("ok"):
            reason = face.get("error") or "no_face"
            detail = "얼굴이 여러 명 감지되었습니다. 혼자 다시 촬영해 주세요." if reason == "multiple_faces" else "전면 카메라에서 얼굴을 찾지 못했습니다. 얼굴이 화면에 잘 보이도록 해 주세요."
            return {"ok": False, "error": reason, "detail": detail, "face_count": face.get("face_count", 0)}
        voice_embeddings.append(normalize_embedding(voice.get("embedding"), VOICE_EMBED_DIM))
        face_embeddings.append(normalize_embedding(face.get("embedding"), FACE_EMBED_DIM))
    voice_mean = mean_embedding(voice_embeddings)
    face_mean = mean_embedding(face_embeddings)
    voice_self = mean_pairwise(voice_embeddings)
    face_self = mean_pairwise(face_embeddings)
    voice_threshold = round(_clamp(voice_self - 0.15, 0.55, 0.70), 3)
    face_threshold = round(_clamp(face_self - 0.25, 0.40, 0.55), 3)
    now = int(time.time())
    profile = {
        "version": 2,
        "voice_model": VOICE_MODEL,
        "face_model": FACE_MODEL,
        "voice_embedding": voice_mean,
        "face_embedding": face_mean,
        "voice_dim": VOICE_EMBED_DIM,
        "face_dim": FACE_EMBED_DIM,
        "voice_threshold": voice_threshold,
        "face_threshold": face_threshold,
        "sample_count": len(samples),
        "voice_self_similarity": round(voice_self, 3),
        "face_self_similarity": round(face_self, 3),
        "created_at": now,
        "updated_at": now,
    }
    return {
        "ok": True,
        "profile": profile,
        "sample_count": len(samples),
        "voice_self_similarity": round(voice_self, 3),
        "face_self_similarity": round(face_self, 3),
    }


def voiceprint_verify(req: dict) -> dict:
    profile = req.get("profile")
    audio_b64 = str(req.get("audio_wav_b64") or req.get("audio_b64") or "")
    face_b64 = str(req.get("face_jpeg_b64") or req.get("face_b64") or "")
    if not audio_b64:
        return {"ok": False, "error": "no_audio", "accepted": False, "reason": "no_audio"}
    if not face_b64:
        return {"ok": True, "accepted": False, "reason": "no_face", "detail": "전면 카메라 얼굴 확인이 필요합니다."}
    try:
        profile_voice, profile_face, voice_threshold, face_threshold = _profile_embeddings(profile)
    except Exception as e:
        return {"ok": False, "error": "invalid_profile", "accepted": False, "detail": str(e)[:300]}
    try:
        voice = voice_call("/embed", {"audio_wav_b64": audio_b64})
        face = voice_call("/face_embed", {"face_jpeg_b64": face_b64, "rotation": int(req.get("rotation") or 0)})
    except Exception as e:
        return {"ok": False, "error": "voice_service", "accepted": False, "detail": str(e)[:300]}
    if not voice.get("ok"):
        return {"ok": True, "accepted": False, "reason": "bad_audio", "detail": "음성을 인식하지 못했습니다."}
    if not face.get("ok"):
        reason = face.get("error") or "no_face"
        detail = "얼굴이 여러 명 감지되었습니다." if reason == "multiple_faces" else "전면 카메라에서 얼굴을 찾지 못했습니다."
        return {"ok": True, "accepted": False, "reason": reason, "detail": detail, "face_count": face.get("face_count", 0)}
    voice_score = cosine(profile_voice, normalize_embedding(voice.get("embedding"), VOICE_EMBED_DIM))
    face_score = cosine(profile_face, normalize_embedding(face.get("embedding"), FACE_EMBED_DIM))
    accepted = bool(voice_score >= voice_threshold and face_score >= face_threshold)
    reason = "ok"
    if not accepted:
        if face_score < face_threshold:
            reason = "face_mismatch"
        elif voice_score < voice_threshold:
            reason = "voice_mismatch"
    out = {
        "ok": True,
        "accepted": accepted,
        "reason": reason,
        "voice_score": round(voice_score, 4),
        "face_score": round(face_score, 4),
        "voice_threshold": voice_threshold,
        "face_threshold": face_threshold,
        "face_count": face.get("face_count", 1),
    }
    if accepted:
        out["gate_token"] = _issue_gate_token(_audio_sha(audio_b64))
        out["expires_in"] = int(GATE_TOKEN_TTL)
    return out


def stt(req: dict) -> dict:
    audio_b64 = str(req.get("audio_wav_b64") or req.get("audio_b64") or "")
    if not audio_b64:
        return {"ok": False, "error": "no_audio", "speech": "음성이 없습니다."}
    require_gate = bool(req.get("require_gate"))
    audio_sha = _audio_sha(audio_b64)
    if require_gate:
        token = str(req.get("gate_token") or "")
        if not _consume_gate_token(token, audio_sha):
            return {"ok": False, "error": "gate_required", "speech": "화자 확인이 필요합니다."}
    try:
        result = voice_call("/transcribe", {"audio_wav_b64": audio_b64}, timeout=30.0)
    except Exception as e:
        return {"ok": False, "error": "voice_service", "speech": "음성 인식 서버에 문제가 있습니다.", "detail": str(e)[:300]}
    result["ok"] = True
    result["gate_used"] = require_gate
    return result


# ---------------------------------------------------------------------------
# transcript refinement and correction dictionary


def _tokens(text: str) -> list[str]:
    return re.findall(r"[0-9A-Za-z가-힣]+", (text or "").lower())


def missing_tokens(cleaned: str, refined: str) -> list[str]:
    have = set(_tokens(refined))
    missing = []
    for token in _tokens(cleaned):
        if token in have or token in FILLERS:
            continue
        if token not in missing:
            missing.append(token)
    return missing


def added_tokens(cleaned: str, refined: str) -> list[str]:
    before = set(_tokens(cleaned))
    added = []
    for token in _tokens(refined):
        if token in before or token in FILLERS:
            continue
        if token not in added:
            added.append(token)
    return added


def dedupe_text(text: str) -> str:
    t = re.sub(r"\s+", " ", (text or "").strip())
    if not t:
        return ""
    words = t.split(" ")
    out: list[str] = []
    for word in words:
        if out and word.lower() == out[-1].lower():
            continue
        out.append(word)
    changed = True
    while changed and len(out) > 1:
        changed = False
        max_size = min(8, len(out) // 2)
        for size in range(max_size, 1, -1):
            for i in range(0, len(out) - 2 * size + 1):
                left = [w.lower() for w in out[i : i + size]]
                right = [w.lower() for w in out[i + size : i + 2 * size]]
                if left == right:
                    del out[i + size : i + 2 * size]
                    changed = True
                    break
            if changed:
                break
    result = " ".join(out)
    result = re.sub(r"([가-힣]{2,6})\1+", r"\1", result)
    result = re.sub(r"\s+([,.!?…])", r"\1", result)
    return result.strip()


def apply_corrections(text: str, corrections) -> tuple[str, list[dict]]:
    entries = []
    for item in corrections or []:
        if not isinstance(item, dict):
            continue
        wrong = str(item.get("wrong") or "").strip()
        right = str(item.get("right") or "").strip()
        if wrong and right and wrong.lower() != right.lower():
            entries.append((wrong, right))
    entries.sort(key=lambda pair: len(pair[0]), reverse=True)
    out = text
    applied = []
    for wrong, right in entries:
        if re.fullmatch(r"[A-Za-z0-9 _-]+", wrong):
            pattern = re.compile(r"(?<![A-Za-z0-9])" + re.escape(wrong) + r"(?![A-Za-z0-9])", re.IGNORECASE)
        else:
            pattern = re.compile(re.escape(wrong))
        new, count = pattern.subn(right, out)
        if count:
            out = new
            applied.append({"wrong": wrong, "right": right, "count": count})
    return out, applied


def _strip_correction_word(value: str) -> str:
    s = str(value or "")
    s = re.sub(r"[\"'“”‘’]", "", s).strip(" .,!?…~")
    s = re.sub(r"(?:이야|이라고|라고요|라고|입니다|이다|야|다)$", "", s).strip()
    s = re.sub(r"(?:은|는|이|가|을|를)$", "", s).strip()
    return s[:60]


def detect_explicit_correction(text: str) -> dict | None:
    patterns = [
        r"(.{1,40}?)(?:이|가)?\s*(?:아니라|아니고|말고)\s*(.{1,40}?)(?:이?야|이라고|라고요|라고|입니다)?[.!?…]?$",
        r"(.{1,40}?)(?:이|가)?\s*아니야[,.]?\s*(.{1,40}?)(?:이?야|입니다)?[.!?…]?$",
        r"정정[:\s]+(.{1,40}?)(?:이?야|라고|입니다)?[.!?…]?$",
    ]
    for pattern in patterns:
        match = re.search(pattern, text or "", flags=re.S)
        if not match:
            continue
        groups = [_strip_correction_word(g) for g in match.groups()]
        if len(groups) == 1:
            right = groups[0]
            wrong = ""
        else:
            wrong, right = groups[0], groups[1]
        if wrong and right and wrong.lower() != right.lower():
            return {"wrong": wrong, "right": right}
    return None


def _parse_llm_json(content: str) -> dict | None:
    text = (content or "").strip()
    text = re.sub(r"^```(?:json)?\s*", "", text)
    text = re.sub(r"\s*```$", "", text)
    try:
        obj = json.loads(text)
        return obj if isinstance(obj, dict) else None
    except Exception:
        start = text.find("{")
        end = text.rfind("}")
        if start < 0 or end <= start:
            return None
        try:
            obj = json.loads(text[start : end + 1])
            return obj if isinstance(obj, dict) else None
        except Exception:
            return None


def _history_block(history, limit: int = 12, max_chars: int = 600) -> str:
    lines = []
    for msg in (history or [])[-limit:]:
        if not isinstance(msg, dict):
            continue
        role = "사용자" if msg.get("role") == "user" else "velody"
        content = str(msg.get("content") or "").strip().replace("\n", " ")
        if content:
            lines.append(f"{role}: {content[:max_chars]}")
    return "\n".join(lines)


def _looks_like_correction(text: str) -> bool:
    t = (text or "").strip(" .!?…~\"'")
    if not t or len(t) > 48:
        return False
    if re.search(r"(야|이야|라고|라고요|라며|입니다)$", t):
        return True
    return bool(re.search(r"(아니라|아니고|말고|정정|아니야)", t))


def detect_correction_llm(text: str, history) -> dict | None:
    hist = _history_block(history, limit=6, max_chars=500)
    if not hist:
        return None
    messages = [
        {
            "role": "system",
            "content": (
                "너는 음성 인식 교정 판별기다. 사용자의 현재 발화가 이전 대화의 특정 단어를 바로잡는 교정인지 판단하라. "
                "현재 발화가 짧고 '~야/이야/라고'로 끝나며 이전 사용자 발화에 없는 새 표현을 제시하면, "
                "이전 발화의 해당 오인식 단어를 wrong, 새 표현을 right로 둔다. 교정이 아니면 null. JSON만 출력한다."
            ),
        },
        {
            "role": "user",
            "content": (
                f"[이전 대화]\n{hist}\n\n[현재 발화]\n{text}\n\n"
                '출력: {"correction":{"wrong":"...","right":"..."}|null,"reason":"..."}'
            ),
        },
    ]
    try:
        response = call_llm(messages, max_tokens=300, timeout=15.0)
        content = str(((response.get("choices") or [{}])[0].get("message") or {}).get("content") or "")
        obj = _parse_llm_json(content)
        candidate = obj.get("correction") if isinstance(obj, dict) else None
        if not isinstance(candidate, dict):
            return None
        wrong = _strip_correction_word(candidate.get("wrong"))
        right = _strip_correction_word(candidate.get("right"))
        if not wrong or not right or wrong.lower() == right.lower():
            return None
        if wrong.lower() not in hist.lower():
            return None
        return {"wrong": wrong, "right": right}
    except Exception:
        return None
def prepare_voice_transcript(
    raw_text: str,
    segments,
    history,
    location,
    corrections,
    tab_context: str = "",
) -> tuple[dict, dict | None]:
    raw = str(raw_text or "").strip()
    if not raw and isinstance(segments, list):
        raw = " ".join(str(seg.get("text") or "").strip() for seg in segments if isinstance(seg, dict) and seg.get("text")).strip()
    deduped = dedupe_text(raw)
    cleaned, applied = apply_corrections(deduped, corrections)
    audit = {
        "raw_text": raw,
        "deduped_text": deduped,
        "cleaned_text": cleaned,
        "refined_text": cleaned,
        "segments": segments if isinstance(segments, list) else [],
        "dictionary_applied": applied,
        "correction": None,
        "refinement": {
            "method": "not_needed",
            "preserved": True,
            "missing_tokens": [],
            "added_tokens": [],
            "edits": [],
            "latency_ms": 0,
        },
    }
    if not cleaned:
        audit["refinement"]["method"] = "empty"
        return audit, None
    started = time.time()
    explicit = detect_explicit_correction(cleaned)
    correction = None
    method = "llm"
    refined = cleaned
    edits: list[str] = []
    error = ""
    location_line = ""
    if isinstance(location, dict) and location.get("lat") is not None:
        location_line = f"현재 스마트폰 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}"
    messages = [
        {
            "role": "system",
            "content": (
                "너는 Fold8 음성 비서 velody의 전사 정제기다. 사용자 발화 원문의 뜻을 바꾸지 않고, "
                "STT 중복·반복·군더더기를 정리하고 이전 대화·현재 탭·위치로 모호한 표현만 보완한다. "
                "영어는 영어로, 한국어는 한국어로 유지하고 번역하지 않는다. 답변하지 말고 JSON만 출력한다."
            ),
        },
        {
            "role": "user",
            "content": (
                "지시:\n"
                "- refined_text: 사용자가 에이전트에게 보낼 정제된 요청 한 문장.\n"
                "- correction: 사용자가 이전 오인식을 바로잡은 경우에만 {\"wrong\":\"이전 오인식\",\"right\":\"바른 표현\"}. 아니면 null.\n"
                "- edits: 적용한 정리 항목을 짧은 한국어 문자열 배열로.\n"
                "- 원문에 없는 새 사실·명령을 만들지 마라. 원문의 단어를 빠뜨리지 마라.\n\n"
                f"[이전 대화]\n{_history_block(history)}\n\n"
                f"[현재 Rex 탭 요약]\n{tab_context or '없음'}\n\n"
                f"[위치]\n{location_line or '없음'}\n\n"
                f"[전사 원문]\n{raw}\n\n"
                f"[중복 제거 후]\n{deduped}\n\n"
                f"[교정 사전 적용 후]\n{cleaned}\n\n"
                "JSON 형식: {\"refined_text\":\"...\",\"correction\":{\"wrong\":\"...\",\"right\":\"...\"}|null,\"edits\":[\"...\"]}"
            ),
        },
    ]
    try:
        response = call_llm(messages, max_tokens=500, timeout=25.0)
        content = str(((response.get("choices") or [{}])[0].get("message") or {}).get("content") or "")
        obj = _parse_llm_json(content)
        if not obj:
            raise ValueError("invalid refinement JSON")
        refined = str(obj.get("refined_text") or "").strip()
        edits = [str(item)[:120] for item in (obj.get("edits") or []) if item][:12]
        candidate = obj.get("correction")
        if isinstance(candidate, dict):
            wrong = _strip_correction_word(candidate.get("wrong"))
            right = _strip_correction_word(candidate.get("right"))
            if wrong and right and wrong.lower() != right.lower():
                correction = {"wrong": wrong, "right": right}
        missing = missing_tokens(cleaned, refined)
        if not refined or missing:
            method = "llm_rejected"
            refined = cleaned
        audit["refinement"]["missing_tokens"] = missing
        audit["refinement"]["added_tokens"] = added_tokens(cleaned, refined)
    except Exception as e:
        method = "llm_error"
        refined = cleaned
        error = str(e)[:240]
        audit["refinement"]["missing_tokens"] = []
    audit["refinement"]["method"] = method
    audit["refinement"]["preserved"] = not audit["refinement"]["missing_tokens"]
    audit["refinement"]["edits"] = edits
    audit["refinement"]["latency_ms"] = int((time.time() - started) * 1000)
    if error:
        audit["refinement"]["error"] = error
    if explicit and not correction:
        correction = explicit
        audit["refinement"]["correction_source"] = "explicit"
    if not correction and _looks_like_correction(cleaned) and history:
        correction = detect_correction_llm(cleaned, history)
        if correction:
            audit["refinement"]["correction_source"] = "correction_llm"
    audit["refined_text"] = refined
    audit["correction"] = correction
    return audit, correction


def correction_speech(correction: dict) -> str:
    wrong = str(correction.get("wrong") or "").strip()
    right = str(correction.get("right") or "").strip()
    if wrong and wrong.lower() != right.lower():
        return f"알겠습니다. {wrong} 대신 {right}로 기억할게요."
    return f"알겠습니다. 앞으로 {right}로 알아듣겠습니다."


# ---------------------------------------------------------------------------
# conversation compaction


def _category_values(summary: dict, key: str) -> list:
    cats = summary.get("summary") if isinstance(summary.get("summary"), dict) else summary
    values = cats.get(key) if isinstance(cats, dict) else None
    return values if isinstance(values, list) else []


def _dedupe_values(values: list) -> list:
    out = []
    seen = set()
    for value in values:
        if isinstance(value, dict):
            key = json.dumps(value, ensure_ascii=False, sort_keys=True)
        else:
            key = str(value)
        if key in seen:
            continue
        seen.add(key)
        out.append(value)
    return out


def _merge_dictionary(values: list, corrections) -> list:
    merged = []
    seen = set()
    for value in values:
        if isinstance(value, dict):
            wrong = str(value.get("wrong") or "").strip()
            right = str(value.get("right") or "").strip()
        else:
            wrong, right = "", ""
        if wrong and right:
            key = (wrong.lower(), right.lower())
            if key not in seen:
                seen.add(key)
                merged.append({"wrong": wrong, "right": right})
    for item in corrections or []:
        if not isinstance(item, dict):
            continue
        wrong = str(item.get("wrong") or "").strip()
        right = str(item.get("right") or "").strip()
        if wrong and right:
            key = (wrong.lower(), right.lower())
            if key not in seen:
                seen.add(key)
                merged.append({"wrong": wrong, "right": right})
    return merged


def _deterministic_summary(history, existing: dict, corrections, location, tab_context: str) -> dict:
    cats = {
        "decisions": list(_category_values(existing, "decisions")),
        "correction_dictionary": _merge_dictionary(_category_values(existing, "correction_dictionary"), corrections),
        "ongoing_work": list(_category_values(existing, "ongoing_work")),
        "pending_questions": list(_category_values(existing, "pending_questions")),
        "recent_facts": list(_category_values(existing, "recent_facts")),
        "rejected_requests": list(_category_values(existing, "rejected_requests")),
    }
    for msg in history or []:
        if not isinstance(msg, dict) or msg.get("role") != "user":
            continue
        content = str(msg.get("content") or "").strip()
        if not content:
            continue
        if re.search(r"(결정|하기로|할게|했어|진행|승인|확인|좋아|그래)", content):
            cats["decisions"].append(content[:240])
        if re.search(r"(거부|취소|하지 마|안 해|싫어|필요 없|그만|됐어)", content):
            cats["rejected_requests"].append(content[:240])
        if re.search(r"(날씨|위치|오늘|내일|약속|시간|온도)", content):
            cats["recent_facts"].append(content[:240])
    for msg in history or []:
        if isinstance(msg, dict) and msg.get("role") != "user":
            content = str(msg.get("content") or "").strip()
            if content.endswith("?") or re.search(r"(할까요|까요\?|어떻게|어디|몇 시)", content):
                cats["pending_questions"].append(content[:240])
    if tab_context:
        for line in tab_context.splitlines()[:20]:
            if line.strip():
                cats["ongoing_work"].append(line.strip()[:240])
    if isinstance(location, dict) and location.get("lat") is not None:
        cats["recent_facts"].insert(0, f"스마트폰 현재 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}")
    for key in cats:
        cats[key] = _dedupe_values(cats[key])[:80]
    text = deterministic_summary_text(cats)
    return {"summary": cats, "text": text}


def deterministic_summary_text(cats: dict) -> str:
    lines = []
    for key, label in SUMMARY_CATEGORIES:
        values = cats.get(key) or []
        if not values:
            continue
        if key == "correction_dictionary":
            items = [f"{v.get('wrong')}→{v.get('right')}" for v in values if isinstance(v, dict)]
        else:
            items = [str(v) for v in values]
        lines.append(f"{label}: " + "; ".join(items[:30]))
    return "\n".join(lines)[:4000]


def summary_prompt_block(summary) -> str:
    if not summary:
        return ""
    if isinstance(summary, str):
        return "- 대화 컴팩트 요약:\n  " + summary[:4000]
    if not isinstance(summary, dict):
        return ""
    cats = summary.get("summary") if isinstance(summary.get("summary"), dict) else summary
    text = str(summary.get("text") or "").strip()
    lines = ["- 대화 컴팩트 요약(이전 대화의 결정·교정·진행·대기·사실·거부를 보존):"]
    if text:
        lines.append("  " + text[:3000])
    for key, label in SUMMARY_CATEGORIES:
        values = cats.get(key) if isinstance(cats, dict) else None
        if not isinstance(values, list) or not values:
            continue
        if key == "correction_dictionary":
            items = [f"{v.get('wrong')}→{v.get('right')}" for v in values if isinstance(v, dict)]
        else:
            items = [str(v)[:240] for v in values]
        lines.append(f"  {label}: " + "; ".join(items[:40]))
    return "\n".join(lines)


def compact_conversation(req: dict, tab_context: str = "") -> dict:
    history = req.get("history") if isinstance(req.get("history"), list) else []
    existing = req.get("existing_summary")
    if isinstance(existing, str):
        existing = {"summary": {}, "text": existing}
    if not isinstance(existing, dict):
        existing = {}
    corrections = req.get("corrections") if isinstance(req.get("corrections"), list) else []
    location = req.get("location") if isinstance(req.get("location"), dict) else None
    turn_count = int(req.get("turn_count") or max(1, len(history) // 2))
    existing_text = ""
    existing_cats = {}
    if existing:
        existing_text = str(existing.get("text") or "").strip()
        existing_cats = existing.get("summary") if isinstance(existing.get("summary"), dict) else {}
    history_lines = []
    for msg in history[-200:]:
        if not isinstance(msg, dict):
            continue
        role = "사용자" if msg.get("role") == "user" else "velody"
        content = str(msg.get("content") or "").strip().replace("\n", " ")
        if content:
            history_lines.append(f"{role}: {content[:800]}")
    location_line = ""
    if isinstance(location, dict) and location.get("lat") is not None:
        location_line = f"스마트폰 현재 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}"
    messages = [
        {
            "role": "system",
            "content": (
                "너는 velody의 대화 압축기다. 기존 요약과 새 대화를 합쳐 다음 심층 에이전트에 주입할 "
                "한국어 요약을 JSON으로만 만든다. 사실을 지어내지 않는다."
            ),
        },
        {
            "role": "user",
            "content": (
                "반드시 보존할 항목: 사용자 결정, 교정 사전(wrong/right 그대로), 진행 중인 작업, "
                "사용자 답을 기다리는 질문, 최근 사실(위치·날씨·날짜·약속), 거부·취소된 요청. "
                "기존 항목은 해결되거나 사용자가 번복하지 않는 한 삭제하지 않는다. 없는 항목은 빈 배열로 둔다.\n"
                '출력 JSON: {"decisions":[],"correction_dictionary":[{"wrong":"","right":""}],'
                '"ongoing_work":[],"pending_questions":[],"recent_facts":[],"rejected_requests":[],"text":"..."}\n'
                "text는 300~1200자의 한국어 요약이다.\n\n"
                f"[기존 요약]\n{existing_text or '없음'}\n"
                f"{json.dumps(existing_cats, ensure_ascii=False) if existing_cats else ''}\n\n"
                f"[새 대화 원문]\n" + ("\n".join(history_lines) or "없음") + "\n\n"
                f"[현재 교정 사전]\n{json.dumps(corrections, ensure_ascii=False) if corrections else '없음'}\n\n"
                f"[위치]\n{location_line or '없음'}\n\n"
                f"[현재 Rex 탭 요약]\n{tab_context or '없음'}"
            ),
        },
    ]
    cats = None
    text = ""
    error = ""
    try:
        response = call_llm(messages, max_tokens=1600, timeout=40.0)
        content = str(((response.get("choices") or [{}])[0].get("message") or {}).get("content") or "")
        obj = _parse_llm_json(content)
        if not obj:
            raise ValueError("invalid summary JSON")
        text = str(obj.get("text") or "").strip()
        candidate = {key: obj.get(key) for key, _ in SUMMARY_CATEGORIES}
        if not isinstance(candidate["correction_dictionary"], list):
            candidate["correction_dictionary"] = []
        cats = candidate
    except Exception as e:
        error = str(e)[:240]
    fallback = _deterministic_summary(history, existing, corrections, location, tab_context)
    if cats is None:
        cats = fallback["summary"]
        text = fallback["text"]
    else:
        merged = {}
        for key, _ in SUMMARY_CATEGORIES:
            previous = _category_values(existing, key)
            current = cats.get(key) if isinstance(cats.get(key), list) else []
            if key == "correction_dictionary":
                merged[key] = _merge_dictionary(previous + current, corrections)
            else:
                merged[key] = _dedupe_values(previous + current)[:80]
        if isinstance(location, dict) and location.get("lat") is not None:
            fact = f"스마트폰 현재 위치: 위도 {location.get('lat')}, 경도 {location.get('lon')}"
            if fact not in merged["recent_facts"]:
                merged["recent_facts"].insert(0, fact)
        cats = merged
        if not text:
            text = deterministic_summary_text(cats)
    now = int(time.time())
    summary = {
        "version": 1,
        "created_at": int(existing.get("created_at") or now),
        "updated_at": now,
        "compacted_message_count": len(history),
        "compacted_turns": turn_count,
        "summary": cats,
        "text": text,
    }
    return {
        "ok": True,
        "summary": summary,
        "method": "llm" if error == "" else "deterministic",
        "error": error,
    }
