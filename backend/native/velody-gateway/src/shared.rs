//! Module constants of the Python that more than one slice reads. What a rule of `velody-logic` holds is taken from there.

pub use velody_logic::actions::offers::{AGREED, ALLOW, APPLY, PICK, PRESS, TOUCH_ONLY, UPDATE, YES_NO};
pub use velody_logic::actions::turns::PRIVATE_S;
pub use velody_logic::answer::claims::DELEGATED;

// `actions.py`: the words on the buttons `ALLOW` and `UPDATE` (their answers are above).
pub const ALLOW_LABEL: &str = "허용하기";
pub const UPDATE_LABEL: &str = "지금 업데이트";
// `teaching.py`
pub const START: (&str, &str) = ("지금 시작", "지금 시작해 줘");
pub const LATER: (&str, &str) = ("나중에", "나중에 할게");
pub const LASTS: &str = "몇 분쯤 걸려요.";
pub const BUSY: &str = "그동안 계속 말씀하셔도 되고, 다른 일을 하셔도 돼요.";
// `actions.py`
pub const APP_NEWS: &str = "벨로디 앱을 고치는 일의 소식";
pub const HANDED_OVER: &str = "맡아서 준비하는 중. 아직 바꾸거나 보낸 것은 없다";
pub const PODCAST_FAILED: &str = "팟캐스트를 만들거나 저장하지 못했어요. 다시 요청해 주세요.";
pub const SHOWN_LESSONS: usize = 20;
pub const LATE_S: f64 = 1800.0;
/// A command for the phone, a song to start for instance, is stale after this.
pub const HANDED_S: f64 = 60.0;
pub const JOB_NEWS_S: f64 = 12.0 * 3600.0;
pub const DANCE_S: f64 = 3.0;
/// What the stage tells of a dance, and what the mind is told of that; the last is for every other word.
pub const DANCES: [(&str, &str); 4] = [
    ("known", "이 노래의 실제 안무를 알고 있어서, 노래가 나오면 화면에서 그 안무를 춘다"),
    ("new", "이 노래의 실제 안무는 아직 모른다. 노래가 나오는 동안 안무 영상을 보고 배우고, 배우는 대로 춘다. 아직 모른다고 말한다"),
    (
        "failed",
        "이 노래의 실제 안무는 전에 영상을 찾아봤지만 배우지 못했다. 노래가 나오는 동안 다시 배워 보고, 배우면 춘다. 아직 모른다고 말한다",
    ),
    ("", "지금은 춤을 보여 줄 수 있는지 알 수 없다. 노래만 튼다고 말하고 춤은 약속하지 않는다"),
];
// `agent_jobs.py`
pub const NO_PRESS: &str = "보스가 버튼을 누르지 않았다. 하지 않았다";
pub const DECLINED: &str = "보스가 거절했다. 하지 않았다";
// `answer.py`
pub const NO_MODEL: &str = "지금은 제가 생각을 잇지 못하고 있어요. 몇 분 뒤에 다시 말씀해 주세요.";
pub const PREPARES: &str = "설명을 준비할게요.";
pub const WAITS: &str = "네, 맡겼어요. 다른 일이 끝나면 시작할게요.";
pub const QUESTION_TTL_S: f64 = 180.0;
pub const READING_S: f64 = 60.0;
// `dev_loop.py`
pub const UNDECIDED: [&str; 2] = ["awaiting_approval", "failed"];
pub const REVIEW_FILES: [&str; 2] = [".velody-review.md", ".velody-faults.json"];
// `handover.py`
pub const CORRECTS_S: f64 = 120.0;
// `voice_gateway.py`
pub const ASSISTANT_TURN_GAP: f64 = 1.2;
pub const PATIENCE_S: f64 = 5.0;
pub const VOICE_RMS: f64 = 0.012;
