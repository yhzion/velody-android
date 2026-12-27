//! The patterns of `backend/phrases.py`, matched with `crate::py::re`.

use crate::py::re::{Flags, Match, Re};
use crate::py::{num, text};
use std::collections::BTreeSet;

fn re(pattern: &str) -> Result<Re, String> {
    Re::new(pattern, Flags::EMPTY).map_err(|e| e.to_string())
}

fn hit(pattern: &Re, text: &str) -> bool {
    pattern.search(text).map(|m| m.is_some()).unwrap_or(false)
}

fn remove_first(pattern: &Re, text: &str) -> String {
    match pattern.search(text) {
        Ok(Some(m)) => match m.byte_span(0) {
            Some((s, e)) => {
                let mut out = String::with_capacity(text.len().saturating_sub(e.saturating_sub(s)));
                out.push_str(text.get(..s).unwrap_or(""));
                out.push_str(text.get(e..).unwrap_or(""));
                out
            }
            None => text.to_owned(),
        },
        _ => text.to_owned(),
    }
}

fn remove_all(pattern: &Re, text: &str) -> String {
    pattern.sub("", text).unwrap_or_else(|_| text.to_owned())
}

fn chars(s: &str) -> Vec<char> {
    s.chars().collect()
}

fn starts_at(cs: &[char], at: usize, pat: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let Some(rest) = cs.get(at..) else { return false };
    let Some(head) = rest.get(..p.len()) else { return false };
    head == p.as_slice()
}

fn at(cs: &[char], i: usize) -> char {
    cs.get(i).copied().unwrap_or(' ')
}

pub struct Patterns {
    in_3d: Re,
    takes_back: Re,
    address_lead: Re,
    address_tail: Re,
    question_word: Re,
    request: Re,
    call: Re,
    call_word: Re,
    whole: Re,
    maybe: Re,
    thing: Re,
    withdraws: Re,
    filler: Re,
    leans: Re,
    nth: Re,
    second: Re,
    subtitle: Re,
    moan: Re,
    wake_lead: Re,
    spoken_head: Re,
    spoken_parens: Re,
    spoken_space_punct: Re,
    unspeakable: Vec<Re>,
    number: Re,
    count: Re,
    stop_full: Re,
}

pub const BREATH: usize = 45;

impl Patterns {
    pub fn load() -> Result<Self, String> {
        let name = r"(?:벨로디|밸로디|베로디|빌로디|벨로지|벨로리|vell?od[yi]|belody)";
        let heard = r"(?:멜로디|melody)";
        let hey = r"(?:헤이|에이|hey|해이|헤에)";
        let hers = r"(?!\s+(?:탭|세션|프로젝트|앱|폴더|서버|저장소|레포|코드|버전|이슈|브랜치|릴리[즈스]))";
        let particle = r"(?:(?:에서는|에서|으로|까지|부터|이나|은|는|이|가|을|를|의|에|와|과|로|도|만)(?![가-힣]))?";
        let unspeakable: Vec<String> = vec![
            "https?://\\S+".to_owned(),
            format!(r"(?:(?:PR|이슈)\s*)?#\d+(?:\s*[·,/]\s*#\d+)*{particle}"),
            format!(r"(?:PR|이슈)\s*\d+번{particle}"),
            format!(r"PR\s*\d+(?=[은는이가을를의에도만과와]?(?![가-힣])){particle}"),
            format!(
                r"(?:[\w.~-]*/)*[\w-]+\.(?:py|kts?|java|md|jsonl?|m?js|tsx?|html|css|sh|toml|ya?ml|gradle|txt|log|apk|cpp|zig|rs|go)(?![A-Za-z0-9_]){particle}"
            ),
            format!(r"(?<![\w/])(?:~|/[A-Za-z][\w.-]*)(?:/[\w.-]+)*{particle}"),
            format!(r"(?<![\w-])--?[a-z][\w-]+{particle}"),
            format!(r"\b[A-Za-z][A-Za-z0-9]*(?:_[A-Za-z0-9]+)+{particle}"),
            format!(r"\b[A-Za-z][a-z0-9]+(?:[A-Z][a-z0-9]+){{2,}}{particle}"),
            format!(r"\bv\d+(?:\.\d+){{1,}}{particle}"),
            format!(r"\b(?=[0-9a-f]*\d)(?=[0-9a-f]*[a-f])[0-9a-f]{{7,40}}(?![A-Za-z0-9_]){particle}"),
        ];
        Ok(Self {
            in_3d: re(r"(?i)(?:3\s?d|[3삼]\s?차원|삼디|쓰리\s?디|입체)\s?(?:모델|모형|변환|만들|(?:적)?으?로(?![딩고봇]))")?,
            takes_back: re(
                r"(?:줘요?|주세요)[\s,.!?]+(?:(?:아니\S*|근데|그냥|그건|이건|그거)[\s,.!?]+)*(?:하지\s?(?:마|말|않)|안\s?할|말고|(?:아니\S*|취소\S*|됐\S*|그만\S*|관[두둬]\S*|싫\S*)(?:\s+(?:줘|주세요|할게|할래|하자|해))?[\s,.!?]*$|(?:나중에|다음에|이따가?|있다가|내일|모레|주말에|다음\s?(?:주|달|번)에?)(?:[\s,.!?]+\S+){0,2}[\s,.!?]*$)",
            )?,
            address_lead: re(r"^(?:헤이|에이)?벨로디야?")?,
            address_tail: re(r"(?:벨로디야?|야)$")?,
            question_word: re(r"뭐|무엇|무슨|누가|누구|언제|어디|몇|왜|어떻게|어땠|어때")?,
            call: re(&format!(
                r"(?i)(?:(?<![\uac00-\ud7a3a-z0-9])|(?<=헤이)|(?<=에이)|(?<=안녕)|(?<=안녕하세요)|(?<=야)){name}|(?<![\uac00-\ud7a3a-z0-9]){hey}[\s,]*{heard}|^\s*{heard}(?:야(?![가-힣])|\s*[,!]|[\s.]*$)"
            ))?,
            call_word: re(&format!(r"(?i)(?<![\uac00-\ud7a3a-z0-9])(?:{hey}[\s,]*(?:{name}|{heard})|{name}{hers})야?([,.!?]+)?(?=\s|$)"))?,
            request: re(r"(?:줘요?|주세요|주십시오|줄래요?|주라|달라고?|봐봐?|틀어라?|꺼라?|찾아|멈춰|추천해|시작해)$")?,
            whole: re(
                r"(?:해|해요|해라|하자|할래|할까|까요?|나요|죠|[어아여]요|니다|세요|시켜|[려켜꺼쳐춰워]|둬|놔|넣어|열어|닫아|읽어|바꿔|있어|없어)$",
            )?,
            maybe: re(r"[라자다대야지나래네어아와봐]$")?,
            thing: re(r"(?:노래|카메라|메시지|이미지|페이지|편지|언어|영어|한국어|단어|바다)$")?,
            withdraws: re(r"취소|그만|됐어|관둬|필요없|[가-힣]지마")?,
            filler: re(r"^(?:어+|으+음*|음+|흠+|엄+)[.,!…~]*$")?,
            leans: re(r"^(?:하라|하자|하고|하는|하래|한다|한대|할지|라고|이라|이란)")?,
            nth: nth_re()?,
            second: second_re()?,
            subtitle: re(r"자막제공|자막by|구독과좋아요|시청해주셔서감사|유료광고")?,
            moan: re(r"^(?!어+$)(?:[아어으음흠흐하허호오우에]+|m+h*m+|h+m+|(?:oh|ooh|ha|ho|uh|ah|wow)+)$")?,
            wake_lead: re(&format!(
                r"(?i)^\s*(?:(?:(?:야|{hey})[\s,]*)+{name}야?|{name}{hers}야?|{hey}[\s,]*{heard}야?|{heard}(?:야|(?=\s*[,!])|(?=[\s.]*$)))(?=\s|[,!.?]|$)[\s,!.?]*"
            ))?,
            spoken_head: re(r"(?m)[`*]+|^\s*(?:[-•]|#+)\s+")?,
            spoken_parens: re(r"\(\s*[,·/\s]*\)")?,
            spoken_space_punct: re(r"\s+([.,!?])")?,
            unspeakable: unspeakable.iter().map(|p| re(p)).collect::<Result<_, _>>()?,
            number: re(r"\d[\d,]*(?:[십백천만억][\d,십백천만억]*)?|[영공일이삼사오육륙칠팔구십백천만억]+")?,
            count: re(&format!("(열|스물|서른|마흔|쉰)?({})", sorted_counts().join("|")))?,
            stop_full: re(r"(?:나는|난|저는|전|오늘은|그럼)*이만(?:갈게|잘게|끊을게|들어갈게|가볼게)요?")?,
        })
    }
}

fn nth_re() -> Result<Re, String> {
    re(&format!(
        r"^(?:응|네|그럼|나는|난)?({}){}",
        ["첫번째", "첫째", "1번", "일번", "두번째", "둘째", "2번", "세번째", "셋째", "3번", "삼번", "네번째", "넷째", "4번", "사번"]
            .join("|"),
        nth_end()
    ))
}
fn second_re() -> Result<Re, String> {
    re(&format!(r"^(?:응|네|그럼|나는|난)?이번(?=으로|$){}", nth_end()))
}

fn nth_end() -> &'static str {
    r"(?:걸로|거로|것으로|으로|로|거|꺼|것)?(?:해|해줘|할게|할래|하자|갈게|가자|부탁해|틀어|틀어줘|좋아|좋겠어|요)*$"
}
fn sorted_counts() -> Vec<&'static str> {
    let mut v: Vec<(&str, i128)> = vec![
        ("한", 1),
        ("하나", 1),
        ("두", 2),
        ("둘", 2),
        ("세", 3),
        ("셋", 3),
        ("네", 4),
        ("넷", 4),
        ("다섯", 5),
        ("여섯", 6),
        ("일곱", 7),
        ("여덟", 8),
        ("아홉", 9),
        ("열", 10),
        ("스물", 20),
        ("스무", 20),
        ("서른", 30),
        ("마흔", 40),
        ("쉰", 50),
    ];
    // Python sorted(key=len, reverse=True) is stable: ties keep _COUNTS order.
    v.sort_by_key(|a| std::cmp::Reverse(a.0.len()));
    v.into_iter().map(|(w, _)| w).collect()
}

const CONFUSIONS: &[(&str, &str)] = &[
    ("vellody", "velody"),
    ("vellodi", "velody"),
    ("melody", "velody"),
    ("belody", "velody"),
    ("velodi", "velody"),
    ("velody", "벨로디"),
    ("멜로디", "벨로디"),
    ("밸로디", "벨로디"),
    ("베로디", "벨로디"),
    ("빌로디", "벨로디"),
    ("벨로지", "벨로디"),
    ("벨로리", "벨로디"),
    ("해이", "헤이"),
    ("헤에", "헤이"),
    ("hey", "헤이"),
];
const PHANTOMS: &[&str] =
    &["thankyou", "thankyouforwatching", "you", "okay", "whew", "bye", "byebye", "감사합니다", "다음영상에서만나요", "peace"];
const CANCELS_LIST: &[&str] =
    &["그만", "그만해", "그만해요", "그만하세요", "그만해줘", "그만둬", "취소", "취소해", "취소해줘", "하지마", "하지마요", "하지마세요"];

impl Patterns {
    pub fn normalize(&self, text: &str) -> String {
        if text.is_empty() {
            return String::new();
        }
        let folded: String = text::lower(&text::normalize("NFC", text).unwrap_or_else(|_| text.to_owned()));
        let mut compact: String =
            folded.chars().filter(|c| c.is_ascii_digit() || c.is_ascii_lowercase() || ('\u{ac00}'..='\u{d7a3}').contains(c)).collect();
        for (wrong, right) in CONFUSIONS {
            if compact.contains(wrong) {
                compact = compact.replace(wrong, right);
            }
        }
        compact
    }

    pub fn called(&self, text: &str) -> bool {
        hit(&self.call, &text::normalize("NFC", text).unwrap_or_else(|_| text.to_owned()))
    }
    pub fn match_wake(&self, text: &str) -> bool {
        self.called(text)
    }

    fn not_3d_at(&self, cs: &[char], pos: usize) -> bool {
        let mut i = pos;
        while i < cs.len() {
            if starts_at(cs, i, "말고") {
                return true;
            }
            if cs.get(i) == Some(&'지') {
                let mut j = i.saturating_add(1);
                if cs.get(j).is_some_and(|c| text::is_space(*c)) {
                    j = j.saturating_add(1);
                }
                if cs.get(j) == Some(&'마') || starts_at(cs, j, "말") {
                    return true;
                }
            }
            let Some(c) = cs.get(i) else { break };
            if ",.!?".contains(*c)
                || starts_at(cs, i, "줘")
                || starts_at(cs, i, "주세요")
                || (('\u{ac00}'..='\u{d7a3}').contains(c)
                    && starts_at(cs, i.saturating_add(1), "고")
                    && i.saturating_add(2) < cs.len()
                    && text::is_space(at(cs, i.saturating_add(2))))
            {
                break;
            }
            i = i.saturating_add(1);
        }
        false
    }

    pub fn in_3d(&self, words: &str) -> bool {
        let Ok(Some(m)) = self.in_3d.search(words) else { return false };
        let Some((_, end_byte)) = m.byte_span(0) else { return false };
        let end_char = words.get(..end_byte).unwrap_or("").chars().count();
        if self.not_3d_at(&chars(words), end_char) {
            return false;
        }
        !self.takes_back(words, i64::try_from(end_char).unwrap_or(i64::MAX))
    }

    pub fn takes_back(&self, words: &str, since: i64) -> bool {
        let cs_len = i64::try_from(words.chars().count()).unwrap_or(i64::MAX);
        let start_char: i64 = if since < 0 { 0 } else { since };
        if start_char > cs_len {
            return false;
        }
        let start_byte = words.char_indices().nth(usize::try_from(start_char).unwrap_or(usize::MAX)).map(|(b, _)| b).unwrap_or(words.len());
        self.takes_back.search_at(words, start_byte).map(|m| m.is_some()).unwrap_or(false)
    }

    pub fn strip_wake(&self, text: &str) -> Option<String> {
        let replaced = remove_first(&self.wake_lead, text);
        let rest = text::rstrip(replaced.trim_start_matches(|c| " ,!.?".contains(c))).to_owned();
        if rest == text::strip(text) { None } else { Some(rest) }
    }

    pub fn without_call(&self, text: &str) -> String {
        if !hit(&self.call_word, text) {
            return self.strip_wake(text).unwrap_or_else(|| text::strip(text).to_owned());
        }
        let out = self
            .call_word
            .sub_with(text, |m: &Match<'_>, _| {
                Ok(m.group(1).map(|s| if s.is_empty() { " ".to_owned() } else { s.to_owned() }).unwrap_or_else(|| " ".to_owned()))
            })
            .unwrap_or_else(|_| text.to_owned());
        let joined = text::split(&out).join(" ");
        let joined = joined.replace(" ,", ",");
        let joined = joined.trim_start_matches(|c| " ,;!?".contains(c)).to_owned();
        let joined = joined.replace(", ?", "?");
        joined.trim_end_matches(|c| " ,;".contains(c)).to_owned()
    }

    pub fn asks(&self, text: &str) -> bool {
        text::rstrip(text).ends_with('?') || hit(&self.question_word, &self.normalize(text))
    }
    pub fn requests(&self, text: &str) -> bool {
        hit(&self.request, &self.normalize(text))
    }
    pub fn needs_checking(&self, text: &str) -> bool {
        self.asks(text) || self.requests(text)
    }

    pub fn complete(&self, text: &str) -> Option<bool> {
        let n = self.normalize(&self.without_call(text));
        if self.requests(text) || self.asks(text) || hit(&self.whole, &n) {
            return Some(true);
        }
        if hit(&self.maybe, &n) && !hit(&self.thing, &n) { None } else { Some(false) }
    }

    pub fn withdraws(&self, text: &str) -> bool {
        hit(&self.withdraws, &self.normalize(text))
    }

    pub fn without_fillers(&self, text: &str) -> String {
        text::split(text).into_iter().filter(|w| !hit(&self.filler, w)).collect::<Vec<_>>().join(" ")
    }

    pub fn leans(&self, text: &str) -> bool {
        hit(&self.leans, &self.normalize(text))
    }

    pub fn nth_choice(&self, text: &str, numbered: bool) -> Option<i64> {
        let said = self.strip_address(&self.normalize(text));
        if let Ok(matches) = self.nth.finditer(&said)
            && let Some(m) = matches.first().and_then(|m| m.group(1))
        {
            for (i, ways) in NTH.iter().enumerate() {
                if ways.contains(&m) {
                    return Some(i64::try_from(i).unwrap_or(i64::MAX));
                }
            }
        }
        if numbered && hit(&self.second, &said) { Some(1) } else { None }
    }

    pub fn is_hallucination(&self, text: &str) -> bool {
        let n = self.normalize(text);
        let words: Vec<String> = text::split(text).iter().map(|w| self.normalize(w)).collect();
        let digit_count = n.chars().filter(|c| text::is_digit(*c)).count();
        PHANTOMS.contains(&n.as_str())
            || hit(&self.subtitle, &n)
            || hit(&self.moan, &n)
            || (words.len() > 2 && words.iter().collect::<BTreeSet<_>>().len() == 1)
            || (digit_count as f64) > (8f64).max(n.chars().count() as f64 * 0.7)
    }
}
const NTH: &[&[&str]] = &[
    &["첫번째", "첫째", "1번", "일번"],
    &["두번째", "둘째", "2번"],
    &["세번째", "셋째", "3번", "삼번"],
    &["네번째", "넷째", "4번", "사번"],
];

impl Patterns {
    pub fn is_session_instruction(&self, n: &str) -> bool {
        if !["세션에", "탭에", "세션에게", "탭에게"].iter().any(|m| n.contains(m)) {
            return false;
        }
        ["전해", "보내", "말해", "전달", "지시", "명령"].iter().any(|v| n.contains(v))
    }

    pub fn strip_address(&self, n: &str) -> String {
        remove_all(&self.address_tail, &remove_all(&self.address_lead, n))
    }

    fn strip_stop_prefix(&self, core: &str) -> String {
        let mut s = core.to_owned();
        loop {
            let mut hit: Option<&str> = None;
            for p in ["이제", "그럼", "자", "됐어", "오늘은", "대화"] {
                if s.starts_with(p) {
                    hit = Some(p);
                    break;
                }
            }
            match hit {
                Some(p) => s = s.get(p.len()..).unwrap_or("").to_owned(),
                None => return s,
            }
        }
    }

    pub fn stop_core(&self, core: &str) -> bool {
        if core.is_empty() {
            return false;
        }
        if matches!(self.strip_stop_prefix(core).as_str(), "그만하자" | "그만할게" | "그만할래") {
            return true;
        }
        if core.contains("연속대화중지") || core.contains("연속대화중단") || core.contains("연속대화꺼") {
            return true;
        }
        if core == "대화끝" || core.ends_with("대화끝") || core.contains("대화는여기까지") {
            return true;
        }
        if core.contains("이따다시부를게") || core.contains("나중에부를게") {
            return true;
        }
        if core.contains("이제됐어고마워") {
            return true;
        }
        if self.stop_full.fullmatch(core).is_ok_and(|m| m.is_some()) {
            return true;
        }
        if core == "잘자" || core.ends_with("잘자") {
            return true;
        }
        core.contains("수고해벨로디") || core.contains("수고했어벨로디") || core.contains("수고했어요벨로디")
    }

    pub fn match_stop(&self, text: &str) -> bool {
        let n = self.normalize(text);
        if n.is_empty() {
            return false;
        }
        if ["하지마", "하지말", "마세요", "말아줘", "하지않"].iter().any(|p| n.contains(p)) {
            return false;
        }
        if self.is_session_instruction(&n) {
            return false;
        }
        if n.contains("수고해벨로디") || n.contains("수고했어벨로디") || n.contains("수고했어요벨로디") {
            return true;
        }
        if self.stop_core(&n) {
            return true;
        }
        let core = self.strip_address(&n);
        core != n && self.stop_core(&core)
    }
}

pub fn hour_ko(hour: i64) -> String {
    let h = match hour.rem_euclid(12) {
        0 => 12,
        r => r,
    };
    format!("{} {}시", if hour < 12 { "오전" } else { "오후" }, h)
}

pub fn split_after_punct(text: &str, punct: &str) -> Vec<String> {
    let cs = chars(text);
    let mut out: Vec<String> = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < cs.len() {
        if punct.contains(at(&cs, i)) && i.saturating_add(1) < cs.len() && text::is_space(at(&cs, i.saturating_add(1))) {
            let mut j = i.saturating_add(1);
            while j < cs.len() && text::is_space(at(&cs, j)) {
                j = j.saturating_add(1);
            }
            out.push(cs.get(start..i.saturating_add(1)).unwrap_or(&[]).iter().collect());
            start = j;
            i = j;
        } else {
            i = i.saturating_add(1);
        }
    }
    out.push(cs.get(start..).unwrap_or(&[]).iter().collect());
    out
}

impl Patterns {
    pub fn sentences(&self, text: &str) -> Vec<String> {
        split_after_punct(text::strip(text), ".!?").into_iter().filter(|s| !s.is_empty()).collect()
    }

    pub fn breaths(&self, text: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for clause in split_after_punct(text::strip(text), ".!?,") {
            if !out.is_empty()
                && (out.last().map(|s| s.chars().count()).unwrap_or(0) < 12
                    || (out.len() > 1
                        && out.last().map(|s| s.chars().count()).unwrap_or(0).saturating_add(clause.chars().count()) < BREATH))
            {
                if let Some(last) = out.last_mut() {
                    *last = format!("{last} {clause}");
                }
            } else {
                out.push(clause);
            }
        }
        out
    }

    pub fn so_far(&self, text: &str, share: f64) -> String {
        let end = num::round_half_even(text.chars().count() as f64 * share);
        if end >= text.chars().count() as i128 {
            return text.to_owned();
        }
        let end_i64 = i64::try_from(end.saturating_add(1)).unwrap_or(i64::MAX);
        let prefix = text::slice_chars(text, Some(0), Some(end_i64));
        match prefix.rfind(' ') {
            Some(pos) => prefix.get(..pos).unwrap_or("").to_owned(),
            None => String::new(),
        }
    }

    pub fn brief(&self, text: &str, limit: i64) -> String {
        let joined = text::split(text).join(" ");
        let mut out = String::new();
        for sentence in self.sentences(&joined) {
            let out_len = i64::try_from(out.chars().count()).unwrap_or(i64::MAX);
            let sentence_len = i64::try_from(sentence.chars().count()).unwrap_or(i64::MAX);
            if !out.is_empty() && out_len.saturating_add(sentence_len) > limit {
                break;
            }
            out.push_str(&sentence);
            out.push(' ');
        }
        text::strip(&out).to_owned()
    }

    pub fn not_yet_said(&self, text: &str, before: &str) -> String {
        let said: BTreeSet<String> = self.sentences(before).iter().map(|s| self.normalize(s)).collect();
        let mine = self.sentences(text);
        if mine.iter().all(|s| said.contains(&self.normalize(s))) {
            return String::new();
        }
        mine.into_iter().filter(|s| !said.contains(&self.normalize(s)) || s.ends_with('?')).collect::<Vec<_>>().join(" ")
    }

    pub fn another<'a>(ways: &[&'a str], before: &str) -> Option<&'a str> {
        ways.iter().find(|w| **w != before).copied()
    }
}

impl Patterns {
    pub fn spoken(&self, text: &str) -> String {
        let mut text = remove_all(&self.spoken_head, text);
        for pattern in &self.unspeakable {
            text = remove_all(pattern, &text);
        }
        let text = remove_all(&self.spoken_parens, &text);
        let joined = text::split(&text).join(" ");
        let joined = self.spoken_step4(&joined);
        let joined =
            self.spoken_space_punct.sub_with(&joined, |m: &Match<'_>, _| Ok(m.group(1).unwrap_or("").to_owned())).unwrap_or(joined);
        text::split(&joined).join(" ")
    }

    fn spoken_step4(&self, text: &str) -> String {
        let cs = chars(text);
        let mut out: Vec<char> = Vec::new();
        let mut i = 0usize;
        while i < cs.len() {
            if "·,/".contains(at(&cs, i))
                && (i == 0 || ".!?".contains(at(&cs, i.saturating_sub(1))) || text::is_space(at(&cs, i.saturating_sub(1))))
                && i.saturating_add(1) < cs.len()
                && text::is_space(at(&cs, i.saturating_add(1)))
            {
                out.push(' ');
                let mut j = i.saturating_add(1);
                while j < cs.len() && text::is_space(at(&cs, j)) {
                    j = j.saturating_add(1);
                }
                i = j;
            } else {
                out.push(at(&cs, i));
                i = i.saturating_add(1);
            }
        }
        out.into_iter().collect()
    }
}

fn digit_of(c: char) -> Option<i128> {
    match c {
        '0'..='9' => Some((c as i128).saturating_sub('0' as i128)),
        '영' | '공' => Some(0),
        '일' => Some(1),
        '이' => Some(2),
        '삼' => Some(3),
        '사' => Some(4),
        '오' => Some(5),
        '육' | '륙' => Some(6),
        '칠' => Some(7),
        '팔' => Some(8),
        '구' => Some(9),
        _ => None,
    }
}
fn unit_of(c: char) -> i128 {
    match c {
        '십' => 10,
        '백' => 100,
        '천' => 1000,
        '만' => 10_000,
        '억' => 100_000_000,
        _ => 0,
    }
}
pub fn value(digits: &str) -> i128 {
    let mut total: i128 = 0;
    let mut part: i128 = 0;
    let mut last: i128 = 0;
    for ch in digits.chars() {
        if let Some(d) = digit_of(ch) {
            last = last.saturating_mul(10).saturating_add(d);
        } else {
            let unit = unit_of(ch);
            if unit >= 10_000 {
                total =
                    total.saturating_add((if part.saturating_add(last) == 0 { 1 } else { part.saturating_add(last) }).saturating_mul(unit));
                part = 0;
                last = 0;
            } else if unit != 0 {
                part = part.saturating_add((if last == 0 { 1 } else { last }).saturating_mul(unit));
                last = 0;
            }
        }
    }
    total.saturating_add(part).saturating_add(last)
}

impl Patterns {
    pub fn numbers_in(&self, text: &str) -> BTreeSet<i128> {
        let mut found: BTreeSet<i128> = BTreeSet::new();
        let ways: Vec<String> = vec![text.to_owned(), text::split(text).join("")];
        let counts: Vec<(&str, i128)> = vec![
            ("한", 1),
            ("하나", 1),
            ("두", 2),
            ("둘", 2),
            ("세", 3),
            ("셋", 3),
            ("네", 4),
            ("넷", 4),
            ("다섯", 5),
            ("여섯", 6),
            ("일곱", 7),
            ("여덟", 8),
            ("아홉", 9),
            ("열", 10),
            ("스물", 20),
            ("스무", 20),
            ("서른", 30),
            ("마흔", 40),
            ("쉰", 50),
        ];
        for way in &ways {
            if let Ok(matches) = self.number.finditer(way) {
                for m in matches {
                    let Some(run) = m.group(0) else { continue };
                    let run_cs = chars(run);
                    if run_cs.last() == Some(&'일') && run_cs.len() > 1 {
                        let before = way.get(..m.byte_span(0).map(|(s, _)| s).unwrap_or(0)).unwrap_or("");
                        if text::strip(before).ends_with('월') {
                            found.insert(num_value(run, run_cs.len().saturating_sub(1)));
                            continue;
                        }
                    }
                    let last_is_iman = run_cs.len() > 1 && matches!(run_cs.last(), Some('이') | Some('만'));
                    let start_end = run_cs.len().saturating_sub(if last_is_iman { 1 } else { 0 });
                    for end in start_end..=run_cs.len() {
                        found.insert(num_value(run, end));
                    }
                }
            }
            if let Ok(matches) = self.count.finditer(way) {
                for m in matches {
                    let first = m.group(1).unwrap_or("");
                    let second = m.group(2).unwrap_or("");
                    let v = counts
                        .iter()
                        .find(|(w, _)| *w == first)
                        .map(|(_, v)| *v)
                        .unwrap_or(0)
                        .saturating_add(counts.iter().find(|(w, _)| *w == second).map(|(_, v)| *v).unwrap_or(0));
                    found.insert(v);
                }
            }
        }
        found
    }

    pub fn misquotes(&self, said: &str, words: &str, pieces: bool) -> bool {
        let known = self.numbers_in(words);
        let cleaned = clean_unit_space(said);
        let Ok(matches) = self.number.finditer(&cleaned) else { return false };
        for m in matches {
            let Some(run) = m.group(0) else { continue };
            let run = run.to_owned();
            let mut read: BTreeSet<i128> = BTreeSet::new();
            read.insert(value(&run));
            let run_cs = chars(&run);
            if run_cs.len() > 2 && matches!(run_cs.last(), Some('이') | Some('만')) {
                read.insert(num_value(&run, run_cs.len().saturating_sub(1)));
            }
            let piece =
                pieces && run_cs.len() == 2 && known.iter().any(|n| *n > 99 && format!("{n}").contains(&format!("{}", value(&run))));
            let first_is_digit = run_cs.first().is_some_and(|c| text::is_digit(*c));
            if (first_is_digit || run_cs.len() > 2 || piece) && read.is_disjoint(&known) {
                return true;
            }
        }
        false
    }
}

fn num_value(run: &str, end: usize) -> i128 {
    let end_i64 = i64::try_from(end).unwrap_or(i64::MAX);
    value(&text::slice_chars(run, Some(0), Some(end_i64)))
}

fn clean_unit_space(said: &str) -> String {
    let cs = chars(said);
    let mut out: Vec<char> = Vec::new();
    let mut i = 0usize;
    while i < cs.len() {
        if text::is_space(at(&cs, i)) && i > 0 && "만억천".contains(at(&cs, i.saturating_sub(1))) {
            let mut j = i;
            while j < cs.len() && text::is_space(at(&cs, j)) {
                j = j.saturating_add(1);
            }
            if j < cs.len() && cs.get(j).is_some_and(|c| text::decimal_digit(*c).is_some()) {
                i = j;
                continue;
            }
        }
        out.push(at(&cs, i));
        i = i.saturating_add(1);
    }
    out.into_iter().collect()
}

pub const CANCELS: &[&str] = CANCELS_LIST;
pub const ALONE_LIST: &[&str] = &[
    "네",
    "넵",
    "예",
    "응",
    "그래",
    "그래요",
    "좋아",
    "좋아요",
    "맞아",
    "맞아요",
    "오케이",
    "콜",
    "아니",
    "아니요",
    "아니오",
    "아뇨",
    "아냐",
    "아니야",
    "싫어",
    "안돼",
    "됐어",
    "그만",
    "그만해",
    "멈춰",
    "정지",
    "꺼",
    "꺼줘",
    "취소",
    "종료",
    "잠깐",
    "잠깐만",
    "다음",
    "계속",
    "다시",
    "왜",
    "뭐",
    "뭐야",
    "승인",
    "승인해",
    "벨로디",
    "벨로디야",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn patterns() -> Patterns {
        match Patterns::load() {
            Ok(p) => p,
            Err(error) => panic!("patterns: {error}"),
        }
    }

    #[test]
    fn not_3d_malgo_negates() {
        let p = patterns();
        assert!(!p.in_3d("3D 모델 말고"));
    }

    #[test]
    fn takes_back_negative_since_clamps_to_zero() {
        let p = patterns();
        assert!(p.takes_back("창문 열어줘, 취소", -1));
    }

    #[test]
    fn moan_needs_nothing_before_it() {
        let p = patterns();
        assert!(!p.is_hallucination("벨로디 mmmmmm"));
    }

    #[test]
    fn hour_ko_wraps_negative() {
        assert_eq!(hour_ko(-13), "오전 11시");
        assert_eq!(hour_ko(0), "오전 12시");
    }

    #[test]
    fn so_far_rounds_half_to_even() {
        let p = patterns();
        assert_eq!(p.so_far("hello world", 0.5), "hello");
        assert_eq!(p.so_far("hello world foo", 0.5), "hello");
    }

    #[test]
    fn value_reads_man_and_cheon() {
        assert_eq!(value("이만 오천"), 25000);
    }
}
