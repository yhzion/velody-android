"""Two-stage intent router: fast Korean keyword rules, then classify model pool."""

from __future__ import annotations

import dataclasses
import json
import math
import re
from dataclasses import dataclass, field

import phrases
import roles

KINDS = (
    "chat",
    "recall",
    "rex_status",
    "rex_command",
    "music",
    "weather",
    "time",
    "scene",
    "dev",
    "memory",
    "research",
    "approve",
    "reject",
)


@dataclass
class Intent:
    kind: str
    query: str = ""
    args: dict = field(default_factory=dict)
    confidence: float = 0.0
    source: str = "rules"


# ---------------------------------------------------------------------------
# context helpers


def _is_present(value) -> bool:
    if value is None:
        return False
    if isinstance(value, str):
        return bool(value.strip())
    if isinstance(value, (list, tuple, dict, set)):
        return bool(value)
    return True


def _offer_kinds(offer) -> set[str]:
    if isinstance(offer, dict):
        kinds = offer.get("kinds")
        if isinstance(kinds, (list, tuple, set)):
            return {str(k) for k in kinds}
        if offer.get("kind"):
            return {str(offer["kind"])}
    return set()


def _context_parts(context) -> tuple[list, object]:
    if context is None:
        return [], None
    if isinstance(context, dict):
        turns = context.get("turns")
        if turns is None:
            turns = context.get("history")
        if not isinstance(turns, (list, tuple)):
            turns = []
        offer = context.get("pending_offer")
        if not _is_present(offer):
            offer = context.get("offer")
        if not _is_present(offer):
            offer = None
        return list(turns), offer
    if isinstance(context, (list, tuple)):
        return list(context), None
    return [], None


def _turn_line(turn) -> str:
    if isinstance(turn, dict):
        role = str(turn.get("role") or turn.get("speaker") or "turn")
        content = turn.get("content")
        if content is None:
            content = turn.get("text") or ""
        if not isinstance(content, str):
            content = json.dumps(content, ensure_ascii=False)
    else:
        role = "turn"
        content = str(turn)
    content = " ".join(content.split())
    if len(content) > 200:
        content = content[:200] + "…"
    return f"- {role}: {content}"


# ---------------------------------------------------------------------------
# rule helpers


def _intent(kind: str, text: str, args: dict | None = None, query: str | None = None, confidence: float = 0.94) -> Intent:
    return Intent(
        kind=kind,
        query=text.strip() if query is None else query,
        args=args or {},
        confidence=confidence,
        source="rules",
    )


_WAKE_PREFIX_RE = re.compile(
    r"^\s*(?:(?:헤이|에이|hey|해이|헤에)\s*)?(?:벨로디|멜로디|velody|melody)(?:야)?(?=\s|[,!.?]|$)\s*[,!.?]*\s*",
    re.IGNORECASE,
)


def _strip_wake(text: str) -> str:
    return _WAKE_PREFIX_RE.sub("", text, count=1).strip()


# --- approve / reject (only with a pending offer) ---

_REJECT_EXACT = {
    "아니다른거",
    "아니그거말고",
    "아니그거아니야",
    "아니그거아니",
    "다른거",
    "다른거틀어줘",
    "다른거보여줘",
    "다른거해줘",
    "그거말고",
    "그거말고다른거",
    "아니됐어",
    "됐어",
    "아니야",
    "아니",
    "아뇨",
    "취소",
    "취소해",
}
_REJECT_RE = re.compile(
    r"^(?:아니|아니야|아뇨|노)(?:그거말고|다른거)?(?:됐어|틀어줘|보여줘|해줘)?$"
)
_APPROVE_EXACT = {
    "그걸로해",
    "그걸로해줘",
    "그걸로하자",
    "그걸로할게",
    "그렇게해",
    "그렇게해줘",
    "그렇게하자",
    "그렇게할게",
    "오케이그걸로",
    "ㅇㅋ그걸로",
    "그래그걸로",
}
# A short run of yes/play words ("응 좋아 틀어줘", STT's "용조아 틀어줘") answers the
# pending offer; anything with real content ("아이유 노래 틀어줘") is a new request.
_APPROVE_RE = re.compile(
    r"^(?:응|웅|용|어|네|넵|예|좋아|조아|좋습니다|그래|오케이|ㅇㅋ|콜|그걸로|그렇게|그거|이걸로|이거|바로|"
    r"틀어|틀어줘|틀어주세요|재생|재생해|재생해줘|해|해줘|하자|할게|보여줘|보내줘|줘|요){1,6}$"
)


# A pull request is merged or closed only by a short imperative that is the whole
# utterance ("승인해", "PR 머지해 줘", "반려해"). Questions and status requests that
# merely mention 승인/머지 ("내가 승인해야 하는 거 있어?") never match.
_PR_SUBJECT = r"(?:(?:응|네|그래|좋아|오케이)?(?:pr|피알|이거|그거|이pr|그pr)?)"
_PR_DO = r"(?:해|해줘|해주세요|하자|할게|합니다)?"
_PR_APPROVE_RE = re.compile(
    rf"^{_PR_SUBJECT}(?:(?:승인|머지|병합){_PR_DO}(?:하고릴리즈{_PR_DO})?|릴리즈(?:해|해줘|하자|진행해))$"
)
_PR_REJECT_RE = re.compile(rf"^{_PR_SUBJECT}(?:반려{_PR_DO}|닫아|닫아줘|닫자)$")


def _rule_pr_decision(text: str, n: str, kinds: set[str], offer_id: str | None = None) -> Intent | None:
    if "dev" not in kinds:
        return None
    n = phrases.normalize(_strip_wake(text))
    args = {"target": "dev", "task_id": offer_id}
    if _PR_REJECT_RE.match(n):
        return _intent("reject", text, args, confidence=0.96)
    if _PR_APPROVE_RE.match(n):
        return _intent("approve", text, args, confidence=0.96)
    return None


def _rule_offer(text: str, n: str, has_offer: bool) -> Intent | None:
    if not has_offer:
        return None
    if n in _REJECT_EXACT or _REJECT_RE.match(n):
        return _intent("reject", text, {}, confidence=0.95)
    if n in _APPROVE_EXACT or _APPROVE_RE.match(n):
        return _intent("approve", text, {}, confidence=0.95)
    return None


# --- rex_command ---

_CREATE_RE = re.compile(
    r"(?:새|새로운)?(?:탭|세션)(?:하나|하나만|새로)?(?:만들어|만들|생성|추가|열어|열|띄워)"
)
_CREATE_INSTRUCTION_RE = re.compile(r"(?:새|새로운)\s*(?:탭|세션)\s*에서\s*(.+)$")
_SEND_RE = re.compile(
    r"(?:세션|탭|블록|터미널|에이전트|창)(?:에게|한테|에|로)(?!대해|관해|관한).*"
    r"(?:전해|보내|말해|전달|지시|입력|명령|물어|알려|실행|돌려|시켜)"
)
_SEND_TARGET_RE = re.compile(
    r"(?:(?P<name>[A-Za-z0-9_.-]+)\s+)?(?P<noun>세션|탭|블록|터미널|에이전트|창)\s*(?:에게|한테|에|로)(?!\s*대해|\s*관해|\s*관한)"
)
_SEND_TAIL_RE = re.compile(
    r"\s*(?:전해|보내|말해|전달해|지시해|입력해|명령해|물어봐|알려|실행해|돌려|시켜)\s*(?:줘|주세요|라|요)?\s*$"
)


def _rule_rex_command(text: str, n: str) -> Intent | None:
    stripped = text.strip()
    if n.startswith(("새탭", "새로운탭", "새세션", "새로운세션")) or _CREATE_RE.search(n):
        action = "create_session" if ("세션" in n and "탭" not in n) else "create_tab"
        args = {"action": action}
        match = _CREATE_INSTRUCTION_RE.search(stripped)
        instruction = match.group(1).strip(" .,!?") if match else ""
        if instruction:
            args["instruction"] = instruction
        return _intent("rex_command", text, args, query=instruction or stripped)
    if not _SEND_RE.search(n):
        return None
    target_match = _SEND_TARGET_RE.search(stripped)
    if target_match is None:
        target = "세션"
        before, after = "", stripped
    else:
        name = target_match.group("name")
        noun = target_match.group("noun")
        before = stripped[: target_match.start()].strip(" ,.!?")
        after = stripped[target_match.end() :]
        cleaned_after = _SEND_TAIL_RE.sub("", after).strip(" ,.!?")
        if name:
            target = f"{name} {noun}"
            instruction = cleaned_after or before
        elif len(before.split()) > 1:
            target = noun
            instruction = before or cleaned_after
        elif before:
            target = f"{before} {noun}"
            instruction = cleaned_after
        else:
            target = noun
            instruction = cleaned_after
    args = {"action": "send", "target": target, "instruction": instruction}
    return _intent("rex_command", text, args, query=instruction or stripped)


# --- dev ---

_DEV_STRONG = (
    "기능넣어",
    "기능추가",
    "기능구현",
    "구현해",
    "버그고쳐",
    "버그수정",
    "고쳐줘",
    "고쳐봐",
    "수정해줘",
    "수정해",
    "빌드해줘",
    "빌드돌려",
    "빌드해",
    "릴리즈해줘",
    "릴리즈해",
    "릴리즈하자",
    "릴리즈",
    "배포해줘",
    "배포해",
    "커밋해줘",
    "커밋해",
    "테스트돌려",
    "테스트실행",
    "테스트해줘",
    "리팩터",
    "코드짜",
    "코드작성",
    "앱만들어",
)
_DEV_TARGET_VERBS = (
    "넣어",
    "추가",
    "구현",
    "고쳐",
    "수정",
    "빌드",
    "릴리즈",
    "배포",
    "커밋",
    "테스트",
    "리팩터",
    "만들어",
    "작업해",
    "바꿔",
)


def _rule_dev(text: str, n: str) -> Intent | None:
    strong = any(keyword in n for keyword in _DEV_STRONG)
    addressed = "벨로디" in n and any(verb in n for verb in _DEV_TARGET_VERBS)
    if not (strong or addressed):
        return None
    if any(keyword in n for keyword in ("릴리즈", "배포")):
        action = "release"
    elif any(keyword in n for keyword in ("빌드", "컴파일")):
        action = "build"
    elif "커밋" in n:
        action = "commit"
    elif "테스트" in n:
        action = "test"
    elif any(keyword in n for keyword in ("버그", "고쳐", "수정", "에러", "오류")):
        action = "fix"
    elif any(keyword in n for keyword in ("기능", "구현", "추가", "넣어", "만들어")):
        action = "feature"
    else:
        action = "dev"
    target = "velody" if "벨로디" in n else "repo"
    return _intent("dev", text, {"action": action, "target": target}, confidence=0.93)


# --- memory ---

_CORRECT_RE = re.compile(r".+(?:아니라|아니고)(.+)$")
_REMEMBER_MARKERS = ("기억해", "잊지마", "잊어버리지마", "메모해", "내이름은")


def _memory_fact(text: str, action: str) -> str:
    stripped = text.strip().rstrip(".!?。！？")
    if action == "correct":
        match = re.search(r"(?:아니라|아니고)\s*(.+)$", stripped)
        return match.group(1).strip() if match else stripped
    match = re.search(r"내\s*이름은\s*(.+)$", stripped)
    if match:
        return match.group(1).strip()
    match = re.search(r"기억해(?:줘|둬)?\s*[:,]?\s*(.+)$", stripped)
    if match and match.group(1).strip():
        return match.group(1).strip()
    return stripped


def _rule_memory(text: str, n: str) -> Intent | None:
    if _CORRECT_RE.match(n) or "잘못알아들" in n or "잘못들었" in n:
        action = "correct"
    elif any(marker in n for marker in _REMEMBER_MARKERS):
        action = "remember"
    else:
        return None
    fact = _memory_fact(text, action)
    return _intent("memory", text, {"action": action, "fact": fact}, confidence=0.93)


# --- rex_status ---

_STATUS_TRIGGERS = (
    "브리핑",
    "세션목록",
    "세션상태",
    "세션현황",
    "세션들",
    "세션이뭐",
    "세션뭐가",
    "어떤세션",
    "무슨세션",
    "탭목록",
    "탭상태",
    "탭들",
    "블록상태",
    "블록목록",
    "결정기다리",
    "결정할거",
    "결정사항",
    "결정이필요",
    "결정해야",
    "승인기다리",
    "승인할거",
    "승인대기",
    "승인해야",
    "내가봐야",
    "내가볼",
    "내가승인",
    "진행상황",
    "작업상태",
)


def _rule_rex_status(text: str, n: str) -> Intent | None:
    if not any(trigger in n for trigger in _STATUS_TRIGGERS):
        return None
    if any(keyword in n for keyword in ("결정", "승인", "내가봐야", "내가볼", "내가승인")):
        focus = "decisions"
    elif any(keyword in n for keyword in ("브리핑", "요약", "정리", "상황")):
        focus = "briefing"
    else:
        focus = "sessions"
    return _intent("rex_status", text, {"focus": focus}, confidence=0.94)


# --- music ---

_MUSIC_NOUNS = ("노래", "음악", "곡", "플레이리스트", "가요", "팝송", "트랙", "재생")
_MUSIC_MOODS = (
    ("잔잔", "잔잔한"),
    ("조용", "조용한"),
    ("신나", "신나는"),
    ("슬픈", "슬픈"),
    ("비오는", "비 오는 날"),
    ("비오", "비 오는 날"),
    ("카페", "카페"),
    ("드라이브", "드라이브"),
    ("운동", "운동"),
    ("클래식", "클래식"),
    ("재즈", "재즈"),
    ("로파이", "로파이"),
    ("수면", "수면"),
    ("힙합", "힙합"),
    ("발라드", "발라드"),
    ("크리스마스", "크리스마스"),
    ("여름", "여름"),
    ("겨울", "겨울"),
    ("가을", "가을"),
    ("봄", "봄"),
    ("파티", "파티"),
    ("기분전환", "기분 전환"),
)
_MUSIC_REMOVE_RE = re.compile(
    "|".join(
        (
            r"비\s*오는\s*날",
            r"비\s*오는",
            r"비\s*내리는",
            r"듣기\s*좋은",
            r"듣고\s*싶은",
            r"잔잔하게",
            r"잔잔한",
            r"조용하게",
            r"조용한",
            r"신나는",
            r"슬픈",
            r"기분\s*전환",
            r"플레이리스트",
            r"노래방",
            r"노래",
            r"음악",
            r"가요",
            r"팝송",
            r"트랙",
            r"곡",
            r"재생해\s*줘",
            r"재생",
            r"검색해\s*줘",
            r"검색",
            r"찾아\s*줘",
            r"찾아봐",
            r"찾아",
            r"틀어\s*줘",
            r"틀어",
            r"들려\s*줘",
            r"들려",
            r"듣고\s*싶어",
            r"듣고\s*싶다",
            r"넘겨\s*줘",
            r"넘겨",
            r"멈춰\s*줘",
            r"멈춰",
            r"꺼\s*줘",
            r"꺼",
            r"플레이해\s*줘",
            r"플레이",
            r"시작해\s*줘",
            r"시작",
            r"켜\s*줘",
            r"켜",
            r"추천해\s*줘",
            r"추천",
            r"해\s*줘",
            r"해줘",
            r"좀",
            r"하나",
            r"한\s*곡",
            r"쯤",
        )
    )
)


def _clean_music_query(text: str) -> str:
    stripped = _strip_wake(text)
    query = _MUSIC_REMOVE_RE.sub(" ", stripped)
    query = re.sub(r"[^\w가-힣\s-]", " ", query)
    return " ".join(query.split())


def _rule_music(text: str, n: str) -> Intent | None:
    has_noun = any(noun in n for noun in _MUSIC_NOUNS)
    if any(keyword in n for keyword in ("다음노래", "다음곡", "다음트랙", "노래넘겨", "곡넘겨", "다음거틀어", "넥스트")):
        action = "next"
    elif any(
        keyword in n
        for keyword in (
            "음악꺼",
            "노래꺼",
            "음악끄",
            "노래끄",
            "음악멈춰",
            "노래멈춰",
            "음악정지",
            "노래정지",
            "재생중지",
            "재생멈춰",
            "음악그만",
            "노래그만",
            "음악중지",
            "노래중지",
        )
    ):
        action = "stop"
    elif has_noun and any(keyword in n for keyword in ("검색", "찾아")):
        action = "search"
    elif (has_noun and any(keyword in n for keyword in ("틀어", "재생", "들려", "듣고싶", "플레이", "시작", "켜", "들어"))) or n in {
        "틀어줘",
        "틀어",
        "재생해줘",
    }:
        action = "play"
    else:
        return None
    mood = ""
    for pattern, label in _MUSIC_MOODS:
        if pattern in n:
            mood = label
            break
    query = _clean_music_query(text) if action in ("play", "search") else ""
    args = {"action": action, "query": query, "mood": mood}
    return _intent("music", text, args, query=query, confidence=0.95)


# --- scene ---

_SCENE_THEMES = (
    ("크리스마스", "christmas"),
    ("산타", "christmas"),
    ("xmas", "christmas"),
    ("눈오는", "snow"),
    ("눈내리는", "snow"),
    ("스노우", "snow"),
    ("snow", "snow"),
    ("겨울", "snow"),
    ("비오는", "rain"),
    ("비내리는", "rain"),
    ("장맛비", "rain"),
    ("rain", "rain"),
    ("폭풍", "storm"),
    ("천둥", "storm"),
    ("번개", "storm"),
    ("뇌우", "storm"),
    ("storm", "storm"),
    ("우주", "stars"),
    ("은하", "stars"),
    ("별밤", "stars"),
    ("별빛", "stars"),
    ("stars", "stars"),
    ("space", "stars"),
    ("galaxy", "stars"),
    ("파티", "confetti"),
    ("축하", "confetti"),
    ("생일", "confetti"),
    ("축제", "confetti"),
    ("confetti", "confetti"),
    ("가을", "leaves"),
    ("낙엽", "leaves"),
    ("단풍", "leaves"),
    ("leaves", "leaves"),
    ("반딧불", "fireflies"),
    ("여름밤", "fireflies"),
    ("fireflies", "fireflies"),
    ("노을", "sunset"),
    ("석양", "sunset"),
    ("일몰", "sunset"),
    ("sunset", "sunset"),
    ("바다", "ocean"),
    ("해변", "ocean"),
    ("파도", "ocean"),
    ("ocean", "ocean"),
    ("sea", "ocean"),
    ("오로라", "aurora"),
    ("aurora", "aurora"),
    ("사이버", "cyber"),
    ("네온", "cyber"),
    ("cyber", "cyber"),
    ("neon", "cyber"),
    ("숲", "forest"),
    ("forest", "forest"),
    ("벚꽃", "spring"),
    ("봄", "spring"),
    ("spring", "spring"),
    ("할로윈", "halloween"),
    ("halloween", "halloween"),
    ("야간", "night"),
    ("밤", "night"),
    ("night", "night"),
    ("기본", "default"),
    ("default", "default"),
)
_SCENE_WORDS = ("분위기", "테마", "배경", "화면", "씬")
_SCENE_VERBS = ("바꿔", "바꾸", "전환", "설정", "적용", "꾸며", "입혀", "해줘", "해봐", "보여줘", "틀어줘")


def _rule_scene(text: str, n: str) -> Intent | None:
    has_word = any(word in n for word in _SCENE_WORDS)
    if not has_word:
        return None
    theme = ""
    for pattern, label in _SCENE_THEMES:
        if pattern in n:
            theme = label
            break
    has_verb = any(verb in n for verb in _SCENE_VERBS)
    if not (has_verb or (theme and any(word in n for word in ("분위기", "테마", "배경")))):
        return None
    return _intent("scene", text, {"theme": theme}, confidence=0.93)


# --- weather ---

_WEATHER_WORDS = (
    "날씨",
    "기온",
    "일기예보",
    "예보",
    "미세먼지",
    "초미세먼지",
    "황사",
    "습도",
    "강수",
    "우산",
    "태풍",
)
_WEATHER_PRECIP_RE = re.compile(r"(?:비|눈)[가이좀은는]*(?:와|왔|올|오(?!는)|내려|그쳐)")
_WHEN_KEYS = (
    ("이번주말", "이번 주말"),
    ("이번주", "이번 주"),
    ("주말", "주말"),
    ("오늘", "오늘"),
    ("내일", "내일"),
    ("모레", "모레"),
    ("지금", "지금"),
    ("현재", "지금"),
    ("월요일", "월요일"),
    ("화요일", "화요일"),
    ("수요일", "수요일"),
    ("목요일", "목요일"),
    ("금요일", "금요일"),
    ("토요일", "토요일"),
    ("일요일", "일요일"),
)


def _rule_weather(text: str, n: str) -> Intent | None:
    if not (any(word in n for word in _WEATHER_WORDS) or _WEATHER_PRECIP_RE.search(n)):
        return None
    when = "오늘"
    for key, label in _WHEN_KEYS:
        if key in n:
            when = label
            break
    return _intent("weather", text, {"when": when}, confidence=0.94)


# --- time ---

_TIME_WORD_RE = re.compile(r"몇시(?!간|에(?!요))|(?:지금|현재)(?:시각|시간)")


def _rule_time(text: str, n: str) -> Intent | None:
    if _TIME_WORD_RE.search(n) is None:
        return None
    return _intent("time", text, {}, confidence=0.95)


# --- research ---

_RESEARCH_TRIGGERS = (
    "검색해",
    "찾아봐",
    "알아봐",
    "조사해",
    "분석해",
    "비교해",
    "웹검색",
    "인터넷",
    "뉴스",
    "논문",
    "리서치",
    "시장조사",
    "통계",
    "자료찾아",
    "공부해",
    "원인조사",
    "원인을알아",
    "찾아줘",
)


def _rule_research(text: str, n: str) -> Intent | None:
    if not any(trigger in n for trigger in _RESEARCH_TRIGGERS):
        return None
    mode = "analysis" if ("분석" in n or "비교" in n) else "search"
    return _intent("research", text, {"mode": mode}, confidence=0.92)


# --- chat ---

_CHAT_EXACT = {
    "안녕",
    "안녕하세요",
    "안녕벨로디",
    "안녕하세요벨로디",
    "반가워",
    "반가워요",
    "고마워",
    "고마워요",
    "고맙습니다",
    "감사합니다",
    "잘지내",
    "잘지내요",
    "잘지냈어",
    "뭐해",
    "뭐하고있어",
    "심심해",
    "놀아줘",
    "이야기해줘",
    "재밌는얘기해줘",
    "농담해줘",
    "사랑해",
    "멋있어",
    "기분좋아",
    "오늘기분어때",
    "기분어때",
    "너는누구야",
    "넌누구야",
    "이름이뭐야",
    "자기소개해줘",
    "수고했어",
}


def _rule_chat(text: str, n: str) -> Intent | None:
    if n in _CHAT_EXACT or (n.startswith(("안녕", "반가워", "고마워")) and len(n) <= 12):
        return _intent("chat", text, {}, confidence=0.9)
    return None


# Asking again about something already said or reported ("아까 날씨 뭐라고 했어?", "방금 말한
# 노래 다시 말해 줘") is not a new request: the action rules must not run again for it.
_RECALL_RE = re.compile(r"(?:뭐라고|몇도|몇명|누가|언제|어디서)(?:라고|이라고)?했|방금(?:말한|보고한)|아까(?:말한|보고한)|다시말해")
_PAST_TAG_RE = re.compile(r"([가-힣])(?:지요|지|죠|잖아)$")

def _is_past_question(n: str) -> bool:
    """'불렀지', '틀어줬잖아', '했죠': a past-tense verb (final ㅆ) followed by a question tag."""
    match = _PAST_TAG_RE.search(n)
    return match is not None and (ord(match.group(1)) - 0xAC00) % 28 == 20


def rule_kind(text: str) -> str | None:
    """Kind decided by the fast rules alone (no pending offer, no model call)."""
    intent = _match_rules(text, False, frozenset())
    return intent.kind if intent is not None else None


def is_recall(text: str) -> bool:
    """True for utterances that ask again about something already said or reported."""
    n = phrases.normalize(text)
    return bool(_RECALL_RE.search(n)) or _is_past_question(n)


def _match_rules(text: str, has_offer: bool, kinds: set[str] = frozenset(), offer_id: str | None = None) -> Intent | None:
    n = phrases.normalize(text)
    checks = [
        lambda: _rule_pr_decision(text, n, kinds, offer_id),
        lambda: _rule_offer(text, n, has_offer),
    ]
    if is_recall(text):
        checks.append(lambda: _rule_chat(text, n))
    else:
        checks += [
            lambda: _rule_rex_command(text, n),
            lambda: _rule_dev(text, n),
            lambda: _rule_rex_status(text, n),
            lambda: _rule_memory(text, n),
            lambda: _rule_music(text, n),
            lambda: _rule_scene(text, n),
            lambda: _rule_weather(text, n),
            lambda: _rule_time(text, n),
            lambda: _rule_research(text, n),
            lambda: _rule_chat(text, n),
        ]
    for check in checks:
        intent = check()
        if intent is not None:
            return intent
    return None


# ---------------------------------------------------------------------------
# LLM stage

_CLASSIFY_SYSTEM = (
    "너는 한국어 음성 비서 'Velody'의 발화 의도 분류기다.\n"
    "다음 kind 중 정확히 하나를 고른다: chat, recall, rex_status, rex_command, music, weather, time, scene, dev, memory, research, approve, reject.\n"
    "- chat: 잡담, 인사, 감정 표현, 농담 (Haru가 직접 답한다)\n"
    "- recall: 방금 대화하거나 보고한 내용을 다시 묻는 후속 질문(예: '아까 말한 체감 온도는 몇 도야?', '그 노래 누가 불러?')\n"
    "- rex_status: 세션/탭 목록, 브리핑, 결정·승인 대기 조회\n"
    "- rex_command: 세션이나 탭에 지시 전달(args.action=send, target, instruction), 새 탭/세션 생성(args.action=create_tab|create_session)\n"
    "- music: 노래 재생/검색/정지/다음 곡(args.action=play|search|stop|next, query, mood)\n"
    "- scene: 화면 분위기·테마 변경(args.theme)\n"
    "- dev: Velody나 다른 저장소의 기능 추가, 버그 수정, 빌드, 릴리즈\n"
    "- weather: 지금 날씨를 새로 확인해야 하는 질문(args.when). 방금 보고한 수치를 되묻는 말은 weather가 아니라 recall이다\n"
    "- time: 지금 몇 시인지, 현재 시각을 묻는 질문\n"
    "- memory: 보스가 '기억해', '잊지마'로 사실 저장을 부탁하거나 'X가 아니라 Y야'로 잘못 알아들은 말을 바로잡을 때만. 방금 한 말을 되묻는 질문은 memory가 아니라 recall이다\n"
    "- research: 웹 검색이나 분석이 필요한 질문\n"
    "- approve / reject: 대기 중인 제안에 대한 승인/거절. pending_offer가 있을 때만 고른다.\n"
    'JSON 객체 하나만 출력한다: {"kind":"...","query":"...","args":{},"confidence":0.0}'
)


def _build_llm_messages(text: str, turns: list, offer) -> list[dict]:
    lines = []
    if _is_present(offer):
        if isinstance(offer, str):
            offer_text = offer
        else:
            offer_text = json.dumps(offer, ensure_ascii=False)
        if len(offer_text) > 500:
            offer_text = offer_text[:500] + "…"
        lines.append("대기 중인 제안(pending_offer): " + offer_text)
    else:
        lines.append("대기 중인 제안(pending_offer): 없음")
    recent = turns[-6:]
    if recent:
        lines.append("최근 대화:")
        lines.extend(_turn_line(turn) for turn in recent)
    lines.append("발화: " + text.strip())
    return [
        {"role": "system", "content": _CLASSIFY_SYSTEM},
        {"role": "user", "content": "\n".join(lines)},
    ]


def _fallback_chat(text: str) -> Intent:
    return Intent(kind="chat", query=text.strip(), args={}, confidence=0.0, source="fallback")


def _parse_llm_intent(text: str, result_text: str) -> Intent | None:
    try:
        data = json.loads(result_text)
    except (json.JSONDecodeError, TypeError):
        return None
    if not isinstance(data, dict):
        return None
    kind = data.get("kind")
    if kind not in KINDS:
        return None
    query = data.get("query")
    if not isinstance(query, str) or not query.strip():
        query = text.strip()
    else:
        query = query.strip()
    args = data.get("args")
    if not isinstance(args, dict):
        args = {}
    try:
        confidence = float(data.get("confidence", 0.5))
    except (TypeError, ValueError):
        confidence = 0.5
    if not math.isfinite(confidence):
        confidence = 0.5
    confidence = max(0.0, min(1.0, confidence))
    return Intent(kind=kind, query=query, args=args, confidence=confidence, source="llm")


def classify(text: str, context=None, transport=None) -> Intent:
    """Classify an utterance into an Intent using rules first, then the classify role."""
    if not isinstance(text, str) or not text.strip():
        return Intent(kind="chat", query="", args={}, confidence=0.0, source="fallback")
    turns, offer = _context_parts(context)
    offer_id = offer.get("id") if isinstance(offer, dict) else None
    rule_intent = _match_rules(text, _is_present(offer), _offer_kinds(offer), offer_id)
    if rule_intent is not None:
        return rule_intent
    messages = _build_llm_messages(text, turns, offer)
    try:
        result = roles.call_role(
            "classify",
            messages,
            max_tokens=250,
            json_mode=True,
            transport=transport,
        )
    except roles.RoleError:
        return _fallback_chat(text)
    intent = _parse_llm_intent(text, result.text)
    if intent is None:
        return _fallback_chat(text)
    if is_recall(text) and intent.kind == "chat":
        intent = dataclasses.replace(intent, kind="recall")
    if intent.kind == "recall" and not (is_recall(text) or phrases.asks(text)):
        # A recall answers a question about what was said; a fragment such as "설정해야 되는 것"
        # asks nothing and belongs to the conversation.
        intent = dataclasses.replace(intent, kind="chat")
    if intent.kind in ("approve", "reject"):
        intent.args.pop("target", None)  # only the explicit rules may address a pull request
    return intent
