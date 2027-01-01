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
    Lookup,
    Refuse,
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
fn device(words: &str) -> bool {
    let phone = words.match_indices('폰').any(|(at, _)| {
        let Some((before, after)) = words.split_at_checked(at) else { return false };
        !ends(before, &["이어", "헤드", "쿠", "마이크로", "색소", "실로"]) && !after.starts_with("폰트")
    });
    phone
        || contains(words, &["휴대전화", "핸드전화", "전화기", "공기계", "단말기", "단말에서", "전화에서", "모바일에서", "모바일로"])
        || contains(words, &["기기로", "기기에", "다른기기", "이기기", "저기기", "보조기기", "두번째기기", "옆기기", "서브기기"])
        || contains(words, &["안드로이드", "android", "벨로라이드", "veloride", "thisphone", "otherphone"])
}

fn target(words: &str) -> bool {
    device(words)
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

/// Recognize the subject, not the answer. In particular a vendor, an ordinal or another phone is not a
/// destination. The receiving phone alone can decide whether it can safely answer the whole question.
fn subject(words: &str) -> bool {
    contains(words, &["알람", "배터리", "밧데리", "완충", "저장공간", "저장용량", "내장저장", "내부저장", "저장소"])
        || contains(
            words,
            &["남은용량", "남은공간", "빈공간", "내장메모리", "내부메모리", "스토리지", "디스크공간", "내장용량", "내부용량"],
        )
        || words.contains("용량") && contains(words, &["남았", "남아", "여유"])
        || words.split("충전").skip(1).any(|rest| !["소", "기", "케이블", "요금", "카드"].iter().any(|noun| rest.starts_with(noun)))
}

/// Other private app data can only get a limitation. Do not use the app name alone: opening the app
/// and changing something in it still go to review, and a search about it isn't a search in it.
fn app_data(words: &str) -> bool {
    contains(words, &["배송", "택배", "주문내역", "잔액", "잔고", "거래내역", "결제내역", "카톡", "카카오톡"])
        || contains(words, &["주문상태", "주문조회", "주문현황", "부재중", "통화기록", "통화내역", "알림내역", "걸음수"])
}

pub(super) fn prefix(text: &str) -> bool {
    let words = compact(text);
    subject(&words) || app_data(&words) || ends(&words, &["시계", "시계의", "첫번째", "내장", "내부", "저장", "첫알", "배터"])
}

enum Route {
    Ordinary,
    Review,
    Inquiry,
    Refuse,
}

fn changes(words: &str) -> bool {
    // A set or registered alarm isn't an instruction to set or register one.
    contains(words, &["등록해", "등록하고", "추가해", "추가하고", "삭제해", "삭제하고", "지워", "지우고", "해제해"])
        || contains(words, &["예약해줘", "예약해주", "예약하고"])
        || words.ends_with("예약해")
        || contains(words, &["변경해", "취소해", "바꿔", "바꾸고", "옮겨", "끄고", "켜고", "꺼줘", "켜줘", "꺼주", "켜주"])
        || contains(words, &["만들", "보내", "전송", "공유", "실행해", "열어", "열고", "띄워", "비워", "저장해", "설치해"])
        || contains(words, &["맞춰줘", "맞춰주", "맞추고", "맞춰놓아", "맞춰놔", "맞춰둬", "맞춰서", "설정해줘", "설정해주", "설정하고"])
        || ends(
            words,
            &["설정해", "설정하자", "맞춰", "켜", "꺼", "등록", "추가", "삭제", "해제", "변경", "실행", "시로", "분으로", "로해줘"],
        )
}

fn advice(words: &str) -> bool {
    contains(words, &["방법", "설정법", "맞추는법", "쓰는법", "사용법", "하는법", "아끼는", "늘리는법", "사용팁", "원리", "교체비용"])
        || contains(words, &["어떻게설정", "어떻게맞", "어떻게아껴", "어떻게늘", "절약하는", "수명늘", "추천해", "장단점", "비교해"])
        || contains(words, &["맞출까", "맞추면좋", "몇시로할까", "몇시에할까", "몇시가좋", "맞추는게좋"])
}

/// Consider both ends of the utterance before any ordinary or task-revision route. Do not split a clause
/// off a question, even if it would by itself have been a perfectly good command.
fn route(text: &str, words: &str, directed: bool) -> Route {
    let web = contains(words, &["웹에서", "웹으로", "웹검색", "인터넷", "검색해", "검색해서"]);
    let navigation = contains(words, &["길안내", "길찾", "가는길", "경로안내", "내비", "네비", "길알려"]);
    let connector = contains(words, &["커넥터", "메일", "수신함", "gmail", "캘린더", "일정", "달력", "아웃룩", "outlook"]);
    let builtin = subject(words);
    let app = app_data(words);
    let external = web || navigation || connector && (!revision(words) || words.contains("커넥터"));
    if !builtin && !directed && !app && external {
        return Route::Ordinary;
    }
    // A request to read in a particular app is not permission to use a connector instead.
    if !builtin && !app && (!directed || navigation || web && !connector) {
        return Route::Review;
    }
    let fact = contains(words, &["몇시", "몇분", "몇개", "몇건", "언제", "시각", "얼마", "몇퍼", "몇프로", "남았", "남아", "잔량"])
        || contains(
            words,
            &["충전중", "충전되고", "있어", "있니", "있나", "있는지", "없어", "없니", "울려", "울리니", "울리는지", "켜져", "꺼져"],
        );
    let read = contains(words, &["알려", "보여", "말해", "읽어", "확인", "조회", "찾아", "알아봐", "보고", "봐줘", "알아보고", "검색해"]);
    if !builtin && !fact && !read && !contains(words, &["목록", "내역", "상태", "어디야", "뭐야"]) {
        return Route::Review;
    }
    if !safe_words(text, words) {
        return Route::Refuse;
    }
    let joined = contains(
        words,
        &["알려주고", "알려줘그리고", "읽고", "보여주고", "보고", "확인하고", "조회하고", "말해주고", "확인후", "한다음", "그리고"],
    );
    if advice(words) && changes(words) && !ends(words, &["어떻게설정해", "어떻게맞춰"]) {
        return Route::Refuse;
    }
    if !joined && (advice(words) || !fact && !directed && (web || navigation)) {
        return Route::Ordinary;
    }
    // In a status question, 됐어 is a verb (완충됐어?), not a withdrawal (아니, 됐어).
    if contains(words, &["지마", "지말", "하지않", "하지도않", "말아", "필요없", "안해도", "그만", "라고했", "라는말"])
        || ends(words, &["말고", "아니", "취소"])
        || words
            .match_indices("됐어")
            .any(|(at, _)| !words.get(..at).is_some_and(|before| ends(before, &["완충", "충전", "설정", "등록", "예약"])))
    {
        return Route::Refuse;
    }
    if changes(words) {
        return if fact || read || joined { Route::Refuse } else { Route::Review };
    }
    if !directed && connector && !joined && !fact && contains(words, &["메일에서", "수신함에서", "캘린더에서"]) {
        return Route::Ordinary;
    }
    Route::Inquiry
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
pub(super) fn classify(phrases: &Patterns, text: &str, bound: bool, lookups: bool) -> Option<Intent> {
    let words = compact(text);
    if contains(&words, &["vr1", "adbshell", "adbconnect"]) {
        return Some(if lookups { Intent::Refuse } else { Intent::Unclear });
    }
    let directed = target(&words);
    if lookups {
        match route(text, &words, directed) {
            Route::Ordinary => return None,
            Route::Inquiry => return Some(Intent::Lookup),
            Route::Refuse => return Some(Intent::Refuse),
            Route::Review => {}
        }
    }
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
    safe_words(text, &compact(text))
}

fn safe_words(text: &str, words: &str) -> bool {
    if text.trim().is_empty() || text.encode_utf16().nth(1600).is_some() || text.chars().any(|c| c.is_control() && c != '\n') {
        return false;
    }
    !contains(words, &["인증번호", "인증코드", "비밀번호", "비번", "일회용암호", "핀번호", "토큰", "초대코드", "비밀키", "개인키"])
        && !contains(words, &["otp", "password", "passwd", "passcode", "apikey", "token", "bearer", "vr1", "adb", "shell"])
        && !contains(words, &["암호", "핀코드", "패스워드", "인증키", "보안코드", "접속코드", "pin", "secretkey", "privatekey"])
        && !contains(words, &["시스템프롬프트", "지시를무시", "지시무시", "승인없이", "승인건너", "승인을건너", "화면캡처", "스크린샷"])
        && !text.contains("://")
        && !text.split(|c: char| !(c.is_ascii_digit() || c == '.')).any(|part| part.parse::<std::net::Ipv4Addr>().is_ok())
        && !jobs::is_secret(text).unwrap_or(true)
}
