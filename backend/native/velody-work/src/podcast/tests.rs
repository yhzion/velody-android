use super::*;
use velody_logic::memory::Role;

fn request(database: &Path) -> Value {
    let memory = Memory::new(database).unwrap();
    let day = Date::fromisoformat("2026-12-25").unwrap();
    let start = midnight(day).ok().unwrap();
    memory.record(Role::User, "제주 여행 얘기", "s", "voice", start + 60.0).unwrap();
    memory.record(Role::User, "그 후의 이야기", "s", "voice", start + 61.0).unwrap();
    json!({"since":"2026-12-25", "until":"2026-12-25", "label":"오늘", "about":"", "asked":start + 60.0})
}

#[tokio::test]
async fn only_words_available_when_asked_reach_the_two_hosts() {
    let room = tempfile::tempdir().unwrap();
    let database = room.path().join("memory.db");
    let order = request(&database);
    let at = room.path().join("script-1.json");
    let writer = async |messages: Vec<Value>, _, _| {
        let given = messages.last().unwrap()["content"].as_str().unwrap();
        assert!(given.contains("기간: 오늘") && given.contains("제주 여행 얘기"));
        assert!(!given.contains("그 후의 이야기"));
        Ok::<_, ()>(
            json!({"title":"제주 이야기", "topics":["제주"], "lines":[
                {"who":"a", "text":"안녕하세요."}, {"who":"b", "text":"반가워요."},
                {"who":"b", "text":"  "}, {"who":"c", "text":"없는 사람"}
            ]})
            .to_string(),
        )
    };
    let script = write_script(&at, &order, &database, writer).await.ok().unwrap();
    assert_eq!(script, json!({"title":"제주 이야기", "topics":["제주"], "lines":[["sam","안녕하세요."],["sofia","반가워요."]]}));
    assert_eq!(read(&at), Some(script));
    assert_eq!(at.metadata().unwrap().permissions().mode() & 0o777, 0o600);
}

#[tokio::test]
async fn a_script_without_lines_yields_no_episode_or_checkpoint() {
    let room = tempfile::tempdir().unwrap();
    let database = room.path().join("memory.db");
    let order = request(&database);
    let job = room.path().join("job");
    fs::create_dir(&job).unwrap();
    let writer = async |_, _, _| Ok::<_, ()>(json!({"title":"빈", "lines":[]}).to_string());
    let outcome = write_script(&job.join("script-1.json"), &order, &database, writer).await;
    assert!(matches!(outcome, Err(End::Failed("no_lines"))));
    assert!(fs::read_dir(&job).unwrap().next().is_none());
}
