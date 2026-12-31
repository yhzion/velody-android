//! Separate explicit device or app directions from legacy requests. This selects a review surface, not a
//! destination, account or tool. A doubtful direction gets clarification here, never a second planner.

use velody_logic::phrases::Patterns;

use crate::actions::jobs;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Intent {
    Goal,
    Guide,
    Cancel,
    Unclear,
}

fn contains(text: &str, choices: &[&str]) -> bool {
    choices.iter().any(|word| text.contains(word))
}

fn ends(text: &str, choices: &[&str]) -> bool {
    choices.iter().any(|word| text.ends_with(word))
}

fn compact(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect()
}

/// Neither a device catalogue nor an account name. A nickname may follow e.g. '다른 휴대폰인' or '보조 기기'.
fn target(words: &str) -> bool {
    let phone = words.match_indices('폰').any(|(at, _)| {
        let Some((before, after)) = words.split_at_checked(at) else { return false };
        !ends(before, &["이어", "헤드", "쿠", "마이크로", "색소", "실로"]) && !after.starts_with("폰트")
    });
    phone
        || contains(words, &["휴대전화", "핸드전화", "전화기", "공기계", "단말기", "단말에서", "전화에서", "모바일에서", "모바일로"])
        || contains(words, &["기기로", "기기에", "다른기기", "이기기", "저기기", "보조기기", "두번째기기", "옆기기", "서브기기"])
        || contains(words, &["안드로이드", "android", "벨로라이드", "veloride", "thisphone", "otherphone"])
        || contains(words, &["앱", "어플", "애플리케이션", "app에서", "app으로", "app에"])
        || contains(words, &["열어서", "열고", "켜서", "실행해서", "들어가서", "접속해서"])
            && (private_topic(words) || contains(words, &["설정", "카톡", "카카오톡"]))
}

fn private_topic(words: &str) -> bool {
    contains(words, &["메일", "일정", "달력", "캘린더", "메모", "약속", "예약", "연락처", "문자", "알람", "메시지", "수신함"])
}

/// Whether it is about something of his that an app of the phone keeps as well.
pub(super) fn private(text: &str) -> bool {
    let words = compact(text);
    private_topic(&words) || contains(&words, &["회의", "모임", "스케줄", "카톡", "카카오톡"])
}

/// The subject is a phone, but the request is *about* it, not delegated to it.
fn discussion(words: &str) -> bool {
    contains(words, &["하는방법", "하는법", "쓰는법", "사용법", "추천해", "추천좀", "차이점", "비교해", "개발하는", "장단점"])
        || ends(words, &["어때", "좋아", "좋아해", "샀어", "실행했어", "썼어", "고장났어", "편해", "재밌어", "맞지"])
}

fn asks(words: &str) -> bool {
    ends(words, &["줘", "줘요", "주세요", "주라", "줄래", "줄래요", "주겠어", "주겠니", "주시겠어요", "부탁할게"])
        || ends(words, &["봐", "봐요", "볼래", "보자", "해", "해요", "찾아", "알려", "읽어", "열어", "꺼", "켜", "바꿔"])
        || ends(words, &["적어", "넣어", "만들어", "보내", "지워", "띄워", "보여", "해봐요", "해볼래", "해둘래", "부탁"])
        || ends(
            words,
            &["있어", "있니", "있나", "있을까", "있나요", "뭐야", "뭔데", "뭐지", "뭐니", "언제야", "몇시야", "얼마야", "어디야", "왔어"],
        )
        || ends(words, &["확인", "조회", "검색", "등록", "추가", "수정", "변경", "생성", "저장", "삭제", "실행"])
}

fn cancel(words: &str) -> bool {
    // '예약 취소해 줘' can itself be the goal. Do not cancel the task that was to deal with that booking.
    let order =
        words.trim_end_matches("주세요").trim_end_matches('요').trim_end_matches('줘').trim_end_matches("줄래").trim_end_matches('해');
    ["취소", "멈춰", "중단", "중지", "그만", "그만둬", "하지마", "정지"].iter().any(|verb| {
        order.strip_suffix(*verb).is_some_and(|subject| {
            matches!(subject, "" | "좀" | "이제" | "그거" | "그걸" | "그것" | "그거좀" | "지금하는거" | "하던거" | "아까부탁한거")
                || ends(subject, &["작업", "작업을", "작업좀", "요청", "요청을", "부탁", "부탁한거", "진행중인거", "폰에서하던거"])
        })
    })
}

fn revision(words: &str) -> bool {
    contains(words, &["말고", "대신", "정정", "수정", "고쳐", "바꿔", "변경", "옮겨", "미뤄", "앞당겨", "늦춰", "덧붙", "추가"])
        || contains(words, &["그대로", "하던거", "진행중인", "그요청", "거기에", "거기서", "비공개로", "계속해", "이어서"])
        || contains(words, &["제목은", "장소는", "시간은", "날짜는", "내용은", "그건", "그걸로"])
        || (words.starts_with("아니") && words.chars().count() > 3)
        || ends(words, &["시로", "분으로", "내일로", "모레로", "로해줘", "로해", "로하자", "로부탁해"])
}

/// `None` is the only route that may enter the usual planner. No normalized text leaves this function.
pub(super) fn classify(phrases: &Patterns, text: &str, bound: bool) -> Option<Intent> {
    let words = compact(text);
    if contains(&words, &["vr1", "adbshell", "adbconnect"]) {
        return Some(Intent::Unclear);
    }
    let directed = target(&words);
    if !directed && !bound {
        return None;
    }
    let plain = compact(&phrases.without_call(text));
    let task = contains(&plain, &["작업", "요청", "하던거", "부탁한거"]);
    let goodbye = matches!(plain.as_str(), "그만" | "그만해" | "그만해요" | "그만하세요" | "그만해줘" | "대화종료");
    if !directed && !task && (goodbye || !plain.contains("취소") && phrases.match_stop(text)) {
        return None; // end the conversation as before, not the work on the phone.
    }
    if cancel(&plain) {
        return Some(Intent::Cancel);
    }
    let private = private_topic(&plain);
    if !directed && !task && !private && contains(&plain, &["날씨", "기온", "음악", "노래", "재생", "대화종료"]) {
        return None;
    }
    let direction = contains(&plain, &["에서", "폰으로", "앱으로", "기기로", "열고", "켜서", "실행해", "들어가서"]);
    if directed && discussion(&plain) && !private && !direction {
        return None;
    }
    if !directed && !task && !private && !revision(&plain) {
        return None;
    }
    if contains(&plain, &["하지마", "지말아", "지마세요", "지말라고", "안해도돼", "라고했", "라고하네", "라는말", "하지않", "말아줘"])
        || contains(&plain, &["쓰지마세요", "실행하지마", "열지마", "읽지마", "보내지마", "만들지마", "등록하지마", "찾지마"])
        || discussion(&plain)
        || ends(&plain, &["그거해줘", "그걸해줘", "그거좀해줘", "알아서해줘", "뭐든해줘", "에서해줘"])
    {
        return Some(Intent::Unclear);
    }
    if bound && revision(&plain) {
        return Some(Intent::Guide);
    }
    if !asks(&plain) {
        return Some(Intent::Unclear);
    }
    Some(if directed { Intent::Goal } else { Intent::Guide })
}

/// A draft is text for two owners to read, never a URL, a connection string or a device command.
pub(super) fn safe(text: &str) -> bool {
    if text.trim().is_empty() || text.encode_utf16().count() > 1600 || text.chars().any(|c| c.is_control() && c != '\n') {
        return false;
    }
    let words = compact(text);
    !contains(&words, &["인증번호", "인증코드", "비밀번호", "비번", "일회용암호", "핀번호", "토큰", "초대코드", "비밀키", "개인키"])
        && !contains(&words, &["otp", "password", "token", "vr1", "adb", "shell"])
        && !contains(&words, &["시스템프롬프트", "지시를무시", "지시무시", "승인없이", "승인건너", "승인을건너", "화면캡처", "스크린샷"])
        && !text.contains("://")
        && !text.split(|c: char| !(c.is_ascii_digit() || c == '.')).any(|part| part.parse::<std::net::Ipv4Addr>().is_ok())
        && !jobs::is_secret(text).unwrap_or(true)
}
