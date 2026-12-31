use super::*;
use std::fs;
use std::io;
use velody_logic::sys;

fn engines(ear: &str, palate: &str) -> io::Result<(tempfile::TempDir, Listeners)> {
    let root = tempfile::tempdir()?;
    for (name, script, source) in [("ear", "align.py", ear), ("palate", "palate.py", palate)] {
        let bin = root.path().join(name).join("venv/bin");
        fs::create_dir_all(&bin)?;
        std::os::unix::fs::symlink("/usr/bin/python3", bin.join("python"))?;
        sys::replace_file(&root.path().join(script), 0o600, source.as_bytes())?;
    }
    let listeners = Listeners::new(root.path(), root.path(), None);
    Ok((root, listeners))
}

const EAR: &str = r#"import sys,os,json,pathlib,time
p = pathlib.Path(__file__).parent
(p / 'heard').write_text(json.dumps([os.getpid(), os.environ['CUDA_VISIBLE_DEVICES'], os.environ['TORCH_HOME']]))
q = json.loads(sys.stdin.readline())
(p / 'input').write_text(json.dumps(q))
print(json.dumps({'ready':True}), flush=True)
print(json.dumps({'id':q['id']+1,'error':'not theirs'}), flush=True)
print(json.dumps({'id':q['id'],'beats':{'beats':[0.1], 'sections':[], 'duration':1.0}}), flush=True)
if q['audio'] == 'hold': time.sleep(20)
print(json.dumps({'id':q['id'],'lines':[], 'took':0.1, 'match':0.8}), flush=True)
time.sleep(20)
"#;

const PALATE: &str = r#"import sys,os,json,pathlib,time
p = pathlib.Path(__file__).parent
for index in range(2):
    q = json.loads(sys.stdin.readline())
    with (p/'tasted').open('a') as out: print(json.dumps([os.getpid(),q]),file=out)
    if q['audio']=='fail' and index==1:
        print(json.dumps({'id':q['id'],'error':'gone'}),flush=True)
        break
    steps = {k:[0.6] for k in ['valence','arousal','dance','voice','female','acoustic','electronic']}
    print(json.dumps({'id':q['id'],'styles':{},'genre':{'kpop':1},'steps':steps,'words':[]}),flush=True)
time.sleep(20)
"#;

fn track(audio: &str) -> Object {
    Object::from_iter([("path".into(), json!(audio)), ("duration_ms".into(), json!(35000)), ("title".into(), json!("Test"))])
}

#[tokio::test]
async fn first_beats_then_lines_and_two_tastes_release_both_processes() -> Result<(), Box<dyn std::error::Error>> {
    let (room, engine) = engines(EAR, PALATE)?;
    let here = room.path();
    let input = track("in");
    let words = [Line { text: "synthetic".into(), t_ms: Some(250) }];
    let check = Check { by: vec![], confirmed: true, script: "test", agreement: 1.0 };
    let mut rows = Vec::new();
    engine
        .hear(&input, &words, Some(&check), &mut |part| {
            rows.push(part);
            Ok(())
        })
        .await?;
    let got: Value = serde_json::from_slice(&fs::read(here.join("input"))?)?;
    assert_eq!(
        got,
        json!({"id":0,"audio":"in","lines":[{"text":"synthetic","t":0.25}],"partial":false,"transcribe":true,"agreed":true,"settle":false})
    );
    assert_eq!(rows.len(), 2);
    assert!(rows.first().is_some_and(|m| m.contains_key("beats")) && rows.last().is_some_and(|m| m.contains_key("lines")));
    let beats = rows.first().and_then(|row| row.get("beats")).ok_or("no beats")?;
    let full = engine.taste(&input, beats).await.ok_or("no taste")?;
    assert_eq!(full.get("from"), Some(&json!("whole")));
    engine.stop().await?;
    let ear: Value = serde_json::from_slice(&fs::read(here.join("heard"))?)?;
    assert_eq!(ear.get(1), Some(&json!("0")));
    assert_eq!(ear.get(2), Some(&json!(here.join("ear/weights"))));
    let asked = fs::read_to_string(here.join("tasted"))?;
    let asks: Vec<Value> = asked.lines().map(serde_json::from_str).collect::<Result<_, _>>()?;
    let [first, second] = asks.as_slice() else { return Err("expected two requests".into()) };
    assert_eq!(first.get(0), second.get(0));
    assert_eq!(first.pointer("/1/part"), Some(&json!([6.0, 15.0])));
    assert_eq!(second.pointer("/1/part"), Some(&Value::Null));
    for helper in [&ear, first] {
        let pid = helper.get(0).and_then(Value::as_u64).ok_or("no pid")?;
        assert!(!Path::new(&format!("/proc/{pid}")).exists(), "a listening helper was not reaped");
    }
    Ok(())
}

#[tokio::test]
async fn native_measurements_share_one_worker_and_never_retry_through_python() -> Result<(), Box<dyn std::error::Error>> {
    let (room, _) = engines("", "from pathlib import Path; Path(__file__).with_name('retried').touch()")?;
    let here = room.path();
    let native = here.join("velody-eyes");
    let program =
        format!("#!/usr/bin/python3\nimport sys\nassert sys.argv[1:] == ['palate']\nprint('{{\"ready\":true}}',flush=True)\n{PALATE}");
    sys::replace_file(&native, 0o700, program.as_bytes())?;
    let engine = Listeners::new(here, here, Some(&native));
    let row = engine.taste(&track("fail"), &json!({})).await.ok_or("lost the preview")?;
    assert_eq!(row.get("from"), Some(&json!("part")));
    engine.stop().await?;
    let requests = fs::read_to_string(here.join("tasted"))?;
    let rows = requests.lines().map(serde_json::from_str::<Value>).collect::<Result<Vec<_>, _>>()?;
    let [preview, full] = rows.as_slice() else { return Err("expected one preview and one full request".into()) };
    assert_eq!(preview.get(0), full.get(0));
    assert_eq!(preview.pointer("/1/part"), Some(&json!([6.0, 15.0])));
    assert_eq!(full.pointer("/1/part"), Some(&Value::Null));
    let absent = Listeners::new(here, here, Some(&here.join("uninstalled")));
    assert!(absent.taste(&track("in"), &json!({})).await.is_none());
    absent.stop().await?;
    assert!(!here.join("retried").exists());
    Ok(())
}

#[tokio::test]
async fn failed_full_measurement_keeps_the_preview_and_a_failed_ear_returns_no_beats() -> Result<(), Box<dyn std::error::Error>> {
    let (_room, engine) = engines("import sys;sys.stdin.readline()", PALATE)?;
    let mut rows = Vec::new();
    engine
        .hear(&track("fail"), &[], None, &mut |part| {
            rows.push(part);
            Ok(())
        })
        .await?;
    assert_eq!(rows, [songs::unheard(&track("fail"), &[]).unwrap()]);
    let early = engine.taste(&track("fail"), &json!({})).await.ok_or("preview lost")?;
    assert_eq!(early.get("from"), Some(&json!("part")));
    engine.stop().await?;
    Ok(())
}

#[tokio::test]
async fn the_first_part_can_interrupt_a_stalled_listener() -> Result<(), Box<dyn std::error::Error>> {
    let (room, engine) = engines(EAR, PALATE)?;
    let input = track("hold");
    let mut stop = |part: Object| {
        assert!(part.contains_key("beats"));
        Err(Halt::unlearned("busy", 0.0))
    };
    let result = tokio::time::timeout(Duration::from_secs(4), engine.hear(&input, &[], None, &mut stop)).await?;
    assert!(matches!(result, Err(Halt::Unlearned { why, .. }) if why == "busy"));
    engine.stop().await?;
    let ear: Value = serde_json::from_slice(&fs::read(room.path().join("heard"))?)?;
    let pid = ear.get(0).and_then(Value::as_u64).ok_or("no pid")?;
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
    assert!(!room.path().join("tasted").exists());
    Ok(())
}
