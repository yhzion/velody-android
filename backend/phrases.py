"""Temporary wake/stop matching until the router worker's module lands."""
import re


def _norm(text: str) -> str:
    return re.sub(r"[\s,.!?~·'\"’‘“”]+", "", (text or "").lower())


def match_wake(text: str) -> bool:
    t = _norm(text)
    return bool(re.match(r"^(헤이|에이|hey)\s*(벨로디|멜로디|velody|melody)", t)) or t.startswith(("벨로디야", "벨로디안녕"))


def match_stop(text: str) -> bool:
    t = _norm(text)
    return any(p in t for p in ("그만하자", "그만할게", "연속대화중지", "연속대화꺼", "대화끝", "이따다시부를게",
                                "나중에부를게", "이제됐어", "잘자", "수고했어벨로디"))
