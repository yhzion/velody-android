//! Two synthetic, calibrated archives through the installed command line, including the nightly handoff.
#![cfg(test)]

use serde_json::{Value, json};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use velody_logic::{dance_review, editions, formation::clip::Footage, premium_build, skeleton::POINTS, sys};
use velody_out::run::{self, CollectSpec, CommandSpec, EnvSpec, GroupSpec, OutputData, StderrSpec, StdinSpec};
use velody_store::editions::Ledger;
use velody_store::npz::{self, Named};

const N: usize = 90;
const CUT: usize = 45;
const AT: usize = 15;
const CAST: [&str; 4] = ["a", "b", "c", "d"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Take {
    Clear,
    Stack,
    Missing,
    MissingBody,
    Entrance,
    Blackout,
    Duplicate,
    Stitch,
    Short,
}

// Two columns, two rows. The rear heads line up behind the front ones on the low camera.
fn body(x: f64, z: f64, frame: usize) -> [[f64; 3]; POINTS] {
    let mut p = [[x, 0.93, z + 0.06]; POINTS];
    for (s, [ear, shoulder, elbow, wrist, hip, knee, ankle, big, small, heel], hand) in
        [(-1.0, [4, 6, 8, 10, 12, 14, 16, 20, 21, 22], 112_usize), (1.0, [3, 5, 7, 9, 11, 13, 15, 17, 18, 19], 91)]
    {
        let foot = x + s * 0.055;
        p[ear] = [x + s * 0.045, 0.94, z];
        p[shoulder] = [x + s * 0.1, 0.814, z];
        p[elbow] = [x + s * 0.23, 0.704, z];
        let angle = (frame as f64 * 0.07 + x + s).sin() * 0.4;
        let reach = |length: f64| [x + s * (0.23 + length * angle.cos()), 0.704 + length * angle.sin(), z];
        p[wrist] = reach(0.145);
        for (i, point) in p.iter_mut().skip(hand).take(21).enumerate() {
            *point = reach(0.145 + i as f64 * 0.003);
        }
        p[hip] = [foot, 0.523, z];
        p[knee] = [foot, 0.284, z + 0.02];
        p[ankle] = [foot, 0.045, z];
        p[big] = [foot, 0.0, z + 0.08];
        p[small] = [foot + s * 0.03, 0.0, z + 0.07];
        p[heel] = [foot, 0.0, z - 0.03];
    }
    p
}

fn archive(folder: &Path, id: &str, take: Take) -> io::Result<Value> {
    let name = format!("{id}.npz");
    let mut data = Footage { size: [1080.0, 1920.0], ..Footage::default() };
    let mut tracks = json!({});
    let mut calibration = Vec::new();
    let focal = 540.0 / 26.0_f64.to_radians().tan();
    for frame in 0..N {
        if take == Take::Short && frame == N - 1 {
            break;
        }
        let second = id == "tv" && frame >= CUT;
        let elevation: f64 = if id == "hall" {
            32.0
        } else if second {
            26.0
        } else {
            10.0
        };
        let (s, c) = elevation.to_radians().sin_cos();
        let project = |[x, y, z]: [f64; 3]| {
            let depth = 13.0 - (y - 0.55) * s - z * c;
            [960.0 + focal * x / depth, 540.0 + focal * (z * s - (y - 0.55) * c) / depth, depth]
        };
        let t = frame as f64 / 30.0;
        if frame == 0 || (second && frame == CUT) {
            let floor = [[-2.0, -1.5], [2.0, -1.5], [-2.0, 1.5], [2.0, 1.5], [0.0, 0.0], [0.0, 1.5]];
            let points = floor.map(|[x, z]| {
                let [u, v, _] = project([x, 0.0, z]);
                [u, v, x, z]
            });
            calibration.push(json!({"t":t,"points":points}));
        }
        data.t.push(t);
        data.shot.push(f64::from(u8::from(second)));
        data.flow.push([0.0; 4]);
        data.camera_score.push(0.9);
        for (member, number, side, z) in [("a", 1_u8, -1.0, 1.2), ("b", 2, 1.0, 1.2), ("c", 3, -1.0, -1.2), ("d", 4, 1.0, -1.2)] {
            if member == "a" && frame == AT && take == Take::Missing {
                continue;
            }
            if take == Take::Entrance && member == "d" && frame == 0 {
                continue;
            }
            let stitch = member == "a" && take == Take::Stitch && frame >= AT;
            let track = if second {
                number.saturating_add(10)
            } else if stitch {
                99
            } else {
                number
            };
            tracks[track.to_string()] = json!(member);
            let pixels = body(side * 0.65 * (1.0 - z / 13.0), z, frame).map(project);
            let xy = pixels.map(|[x, y, _]| [x, y]);
            let depth = pixels.map(|[_, _, d]| (d - pixels[11][2]) * 1.65);
            let mut bounds = xy.iter().fold([1920.0, 1080.0, 0.0, 0.0], |[l, t, r, b], &[x, y]| [x.min(l), y.min(t), x.max(r), y.max(b)]);
            if take == Take::Stack && frame == AT && side < 0.0 {
                // Identical boxes, but both sets of load-bearing joints are separately measured.
                bounds = [840.0, 425.0, 960.0, 655.0];
            }
            let dark = member == "a" && take == Take::Blackout && (AT..35).contains(&frame);
            let mut score = [if dark { 0.0 } else { 0.9 }; POINTS];
            if take == Take::MissingBody && member == "a" && frame == AT {
                // Keep both shoulders, hips, knees, ankles and all foot markers. Only eight of the 17 body points remain.
                score[..5].fill(0.0);
                score[7..11].fill(0.0);
            }
            let mut row = |track, xy, bounds| {
                data.frame.push(frame as f64);
                data.track.push(f64::from(track));
                data.xy.push(xy);
                data.z.push(depth);
                data.score.push(score);
                data.boxes.push(bounds);
            };
            row(track, xy, bounds);
            if take == Take::Duplicate && member == "a" && frame == AT {
                // The second detection is not assigned to anyone. Its box differs, but it is still the same body.
                row(88, xy.map(|[x, y]| [x + 0.1, y]), bounds.map(|v| v + 3.0));
            }
        }
    }
    let (n, m) = (data.t.len(), data.frame.len());
    let arrays = [
        Named::new("t", &[n], data.t)?,
        Named::new("shot", &[n], data.shot)?,
        Named::new("flow", &[n, 4], data.flow.into_iter().flatten())?,
        Named::new("camera_score", &[n], data.camera_score)?,
        Named::new("frame", &[m], data.frame)?,
        Named::new("track", &[m], data.track)?,
        Named::new("xy", &[m, POINTS, 2], data.xy.into_iter().flatten().flatten())?,
        Named::new("z", &[m, POINTS], data.z.into_iter().flatten())?,
        Named::new("score", &[m, POINTS], data.score.into_iter().flatten())?,
        Named::new("box", &[m, 4], data.boxes.into_iter().flatten())?,
        Named::new("size", &[2], data.size)?,
    ];
    let mut bytes = Vec::new();
    npz::save(&mut bytes, &arrays)?;
    sys::replace_file_unsynced(&folder.join(&name), 0o600, &bytes)?;
    Ok(json!({"id":id,"archive":name,"calibration":calibration,"tracks":tracks}))
}

fn supply(folder: &Path, take: Take) -> io::Result<Value> {
    let cameras = ["hall", "tv"];
    let seen = cameras.map(|source| json!({"source":source,"certainty":"confirmed","by":"shoes"}));
    let shoes = ["#ff0000", "#00ff00", "#0000ff", "#ffff00"];
    let members: Vec<_> = CAST
        .into_iter()
        .zip(shoes)
        .map(|(id, shoe)| json!({"id":id,"stage_name":id,"local_name":"","aliases":[],"shoe":shoe,"accent":"#ffffff","seen":seen}))
        .collect();
    let picture = |id, kind| {
        json!({"id":id,"type":kind,"status":"analysed","origin":id,"where":id,
        "offset":0.0,"performance":"first","from":0,"till":N})
    };
    let coverage = |sources: &[&str]| json!([{"from":0,"till":N,"sources":sources}]);
    let manifest = json!({
        "version":1,"edition":"first","recording":{"id":"silent","title":"Test","artist":"Drops","frames":N,"duration_ms":3000},
        "sources":[picture("hall","wide"),picture("tv","broadcast"),
            {"id":"notes","type":"credits","status":"analysed","where":"notes","origin":"notes"},
            {"id":"sound","type":"recording","status":"analysed","where":"sound","origin":"sound"}],
        "roster":{"version":1,"sources":["notes"],"members":members},"facts":[],"instrumental":coverage(&["sound"]),
        "roles":[{"role":"dance","members":CAST,"from":0,"till":N,"certainty":"confirmed","sources":cameras},
            {"role":"camera","members":CAST,"from":0,"till":N,"certainty":"confirmed","sources":["tv"]}],
        "coverage":{"voice":coverage(&["notes","sound"]),"centre":coverage(&cameras),"dance":coverage(&cameras),"camera":coverage(&["tv"])}
    });
    let views = serde_json::Map::from_iter(dance_review::VIEWS.map(|v| (v.to_owned(), json!({"a":{"framing":vec![[0.4,0.5,0.1];N]}}))));
    let sources = [archive(folder, "hall", take)?, archive(folder, "tv", take)?];
    Ok(json!({"manifest":manifest,"sources":sources,"views":views,
        "sections":[{"name":"still","from":0,"till":N,"key":true,"protect":{"a":["torso"]},
            "gestures":[{"kind":"hold","bone":"chest","member":"a","from":0,"till":N}]}]}))
}

fn room() -> io::Result<tempfile::TempDir> {
    // The executable discovers its backend by ancestry, including when Cargo uses an external target directory.
    let binary = Path::new(env!("CARGO_BIN_EXE_velody-work"));
    let root = tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o700)).tempdir_in(binary.parent().unwrap())?;
    fs::create_dir(root.path().join("backend"))?;
    fs::hard_link(binary, root.path().join("backend/velody-work"))?;
    Ok(root)
}

async fn command(folder: &Path, args: &[&str], stdin: StdinSpec, status: i32) -> io::Result<Value> {
    let mut argv = vec![folder.join("backend/velody-work").into_os_string()];
    argv.extend(args.iter().copied().map(std::ffi::OsString::from));
    let env = EnvSpec::ClearWith([("HOME".into(), folder.into()), ("CUE_DATA".into(), folder.join("stage").into())].into());
    let command = CommandSpec { argv, env, cwd: Some(folder.to_owned()), ..CommandSpec::default() };
    let collect = CollectSpec {
        command,
        stdin,
        stderr: StderrSpec::Inherit,
        timeout: Some(Duration::from_secs(30)),
        max_bytes: Some(1 << 20),
        ..CollectSpec::default()
    };
    let done = run::run_group(&GroupSpec { collect, ..GroupSpec::default() }).await.map_err(|e| io::Error::other(e.name()))?;
    let Some(OutputData::Bytes(bytes)) = done.stdout else { return Err(io::Error::other("no report")) };
    let report: Value = serde_json::from_slice(&bytes)?;
    assert!(!done.truncated && done.exit.code == Some(status), "{args:?}: {report}");
    Ok(report)
}

fn prepared(folder: &Path) -> PathBuf {
    premium_build::home(folder, "silent", "first")
}

async fn prepare(folder: &Path, request: &Value, status: i32) -> io::Result<Value> {
    sys::replace_file_unsynced(&folder.join("request.json"), 0o600, &serde_json::to_vec(request)?)?;
    let report = command(folder, &["premium-build", "prepare", "."], StdinSpec::Null, status).await?;
    assert_eq!(report, serde_json::from_slice::<Value>(&fs::read(prepared(folder).join("report.json"))?)?);
    Ok(report)
}

async fn nightly(folder: &Path, request: &Value, report: &Value) -> io::Result<()> {
    // Demand a fresh report from the worker, not the result of the direct invocation.
    fs::remove_file(prepared(folder).join("report.json"))?;
    let archives = json!({"hall":folder.join("hall.npz"),"tv":folder.join("tv.npz")});
    let input = json!({"folder":folder,"request":request,"archives":archives});
    let stdin = StdinSpec::Bytes(serde_json::to_vec(&input)?);
    let answer = command(folder, &["premium-night", "prepare"], stdin, 0).await?;
    assert_eq!(
        answer,
        json!({"result":{"state":report["state"],"count":report["blockers"].as_array().unwrap().len(),
        "blockers":report["blockers"],"conflicts":report["conflicts"]}})
    );
    let saved: Value = serde_json::from_slice(&fs::read(prepared(folder).join("report.json"))?)?;
    assert_eq!(&saved, report);
    Ok(())
}

#[tokio::test]
async fn measured_stack_and_cut_keep_their_evidence_while_the_low_wide_shot_gets_clearer() -> io::Result<()> {
    let root = room()?;
    let folder = root.path();
    let request = supply(folder, Take::Stack)?;
    let report = prepare(folder, &request, 0).await?;
    assert_eq!(report["state"], "candidate");
    assert_eq!(report["blockers"], json!([{"stage":"review","rule":"not_reviewed","what":"revision 1"}]));
    assert_eq!(report["gaps"], json!([]));
    nightly(folder, &request, &report).await?;
    assert_eq!(report["sources"].as_array().unwrap().len(), 2);
    for source in report["sources"].as_array().unwrap() {
        let name = source["id"].as_str().unwrap();
        assert_eq!(source["archive"], editions::sha(&fs::read(folder.join(format!("{name}.npz")))?));
        assert_eq!(source["used"], true);
    }
    let kept = |kind: &str| -> io::Result<Value> {
        let mark = report[kind].as_str().unwrap();
        let raw = fs::read(prepared(folder).join(format!("{kind}-{mark}.json")))?;
        assert_eq!(editions::sha(&raw), mark);
        Ok(serde_json::from_slice(&raw)?)
    };
    let (package, reference) = (kept("package")?, kept("reference")?);
    assert_eq!(reference["camera"]["views"], request["views"]);
    assert_eq!(reference["sections"], request["sections"]);
    for (i, member) in CAST.iter().enumerate() {
        let actor = &reference["actors"][*member];
        assert_eq!(actor["observed"], json!(vec![true; N]));
        assert_eq!(package["members"][i]["id"], *member);
        assert_eq!(package["members"][i]["on"], json!([[0, N]]));
        let x = if matches!(*member, "a" | "c") { -0.65 } else { 0.65 };
        let z = if matches!(*member, "a" | "b") { 1.2 } else { -1.2 };
        for (axis, expected) in [x * (1.0 - z / 13.0), z].into_iter().enumerate() {
            let measured = actor["root"][AT][axis].as_f64().unwrap();
            let shown = package["members"][i]["root"][AT][axis].as_f64().unwrap();
            assert!((measured - expected).abs() < 0.1, "{member} axis {axis}: {measured}");
            assert!((measured - shown).abs() < 0.0001);
        }
    }
    for i in 0..N {
        let measured = reference["camera"]["rail"][i][1].as_f64().unwrap();
        let shown = package["camera"]["rail"][i][1].as_f64().unwrap();
        assert_eq!(package["camera"]["shot"][i], usize::from(i >= CUT));
        assert_eq!(reference["camera"]["shot"][i], package["camera"]["shot"][i]);
        if i < CUT {
            assert!((measured - 10.0).abs() < 0.001 && shown > 10.01, "{i}: {measured} -> {shown}");
        } else {
            assert!((measured - 26.0).abs() < 0.001 && (measured - shown).abs() < 0.001);
        }
    }
    let ledger = Ledger::new(&folder.join("stage-library.sqlite3"), &folder.join("backend/stage/web"), dance_review::RULESET);
    assert_eq!(ledger.load("silent", "first").unwrap().as_ref(), Some(&request["manifest"]));
    let refused = ledger.approve("silent", "first", report["package"].as_str().unwrap(), 1.0).unwrap_err();
    assert_eq!(refused.as_python(), ("ValueError", editions::StaleReview::Missing.to_string()));
    assert!(ledger.playable(request["manifest"]["recording"].as_object().unwrap()).is_none());
    Ok(())
}

#[tokio::test]
async fn a_measured_position_cannot_replace_one_missing_body() -> io::Result<()> {
    let root = room()?;
    let folder = root.path();
    let request = supply(folder, Take::MissingBody)?;
    let report = prepare(folder, &request, 1).await?;
    assert_eq!(report["conflicts"], json!([]));
    assert_eq!(report["gaps"], json!([{"member":"a","from":AT,"till":AT+1,"why":"no_contact","filled":false}]));
    let blockers = report["blockers"].as_array().unwrap();
    assert!(
        blockers.contains(&json!({"stage":"package","rule":"not_composed","what":"footage: member a from 15 to 16: no_contact"})),
        "{report}"
    );
    assert_eq!(report["package"], Value::Null);
    Ok(())
}

#[tokio::test]
async fn a_wide_shot_can_show_a_late_entrance_but_cannot_shorten_a_declared_dance() -> io::Result<()> {
    let root = room()?;
    let folder = root.path();
    let mut request = supply(folder, Take::Entrance)?;
    let roles = request["manifest"]["roles"].as_array_mut().unwrap();
    // Only d's own dance requires d at frame zero; the camera and protected gesture do not.
    roles[0]["members"] = json!(["a", "b", "c"]);
    roles[1]["members"] = json!(["a", "b", "c"]);
    roles.push(json!({"role":"dance","members":["d"],"from":0,"till":N,"certainty":"confirmed","sources":["hall","tv"]}));
    let early = prepare(folder, &request, 1).await?;
    assert_eq!(early["gaps"], json!([]));
    assert_eq!(early["package"], Value::Null);
    assert_eq!(
        early["blockers"],
        json!([
            {"stage":"package","rule":"not_composed","what":"d: no appearance from 0 to 1"},
            {"stage":"review","rule":"not_reviewed","what":"revision 1"}
        ])
    );

    // Same archives, same cut, only the declared entrance changes.
    request["manifest"]["roles"][2]["from"] = json!(1);
    let admitted = prepare(folder, &request, 0).await?;
    assert_eq!(admitted["state"], "candidate");
    let mark = admitted["package"].as_str().unwrap();
    let package: Value = serde_json::from_slice(&fs::read(prepared(folder).join(format!("package-{mark}.json")))?)?;
    assert_eq!(package["members"][3]["id"], "d");
    assert_eq!(package["members"][3]["on"], json!([[1, N]]));
    assert_eq!(package["camera"]["shot"], json!((0..N).map(|i| usize::from(i >= CUT)).collect::<Vec<_>>()));
    Ok(())
}

#[tokio::test]
async fn no_hold_or_assignment_can_stand_in_for_a_missing_observation() -> io::Result<()> {
    let root = room()?;
    let folder = root.path();
    for take in [Take::Missing, Take::Blackout, Take::Short, Take::Stitch, Take::Duplicate] {
        let request = supply(folder, take)?;
        let report = prepare(folder, &request, 1).await?;
        assert_eq!(report["state"], "incomplete", "{take:?}: {report}");
        let at = if take == Take::Short { N - 1 } else { AT };
        let covers = |b: &Value| b["from"].as_u64().is_some_and(|f| f <= at as u64) && b["till"].as_u64().is_some_and(|t| t > at as u64);
        let blockers = report["blockers"].as_array().unwrap();
        let who = if take == Take::Short { "camera tv" } else { "member a" };
        assert!(blockers.iter().any(|b| b["stage"] == "recovery" && b["what"] == who && covers(b)), "{take:?}: {report}");
        assert_eq!((&report["package"], &report["reference"]), (&Value::Null, &Value::Null));
        if matches!(take, Take::Stitch | Take::Duplicate) {
            let gaps = report["gaps"].as_array().unwrap();
            // A unique detection in the next picture does not restore the name on the reused ID.
            let unresolved = |g: &Value| {
                g["member"] == "a"
                    && g["why"] == "crossing"
                    && g["filled"] == false
                    && covers(g)
                    && g["till"].as_u64().is_some_and(|end| end > (AT + 1) as u64)
            };
            assert!(gaps.iter().any(unresolved), "{report}");
            for id in ["hall", "tv"] {
                let implicated = |c: &Value| c["source"] == id && c["members"] == json!(["a"]) && c["track"].is_number() && covers(c);
                assert!(report["conflicts"].as_array().unwrap().iter().any(implicated), "{report}");
            }
            nightly(folder, &request, &report).await?;
        }
        if take == Take::Duplicate {
            // The same loss in just one view still leaves real, continuous coverage in the other.
            let mut covered = request;
            covered["sources"][0] = archive(folder, "hall", Take::Clear)?;
            let fresh = prepare(folder, &covered, 0).await?;
            assert_eq!(fresh["state"], "candidate");
            assert_eq!(fresh["gaps"], json!([]));
        }
    }
    Ok(())
}

#[tokio::test]
async fn assignment_is_not_a_sighting_and_a_relabelled_source_is_not_a_second_witness() -> io::Result<()> {
    let root = room()?;
    let folder = root.path();
    let mut request = supply(folder, Take::Clear)?;
    let good = prepare(folder, &request, 0).await?;
    assert_eq!(good["state"], "candidate");
    let same = command(folder, &["premium-build", "prepare", ".", "--archive", "tv=hall.npz"], StdinSpec::Null, 1).await?;
    let blocked = |r: &Value, stage: &str, rule: &str| {
        assert_eq!(r["state"], "incomplete");
        assert!(r["blockers"].as_array().unwrap().iter().any(|b| b["stage"] == stage && b["rule"] == rule), "{r}");
    };
    blocked(&same, "source", "same_archive");
    request["manifest"]["sources"][1]["origin"] = json!("hall");
    blocked(&prepare(folder, &request, 1).await?, "evidence", "weak_identity");
    request["manifest"]["sources"][1]["origin"] = json!("tv");
    request["manifest"]["roster"]["members"][0]["seen"][0]["certainty"] = json!("uncertain");
    let report = prepare(folder, &request, 1).await?;
    blocked(&report, "source", "unconfirmed_identity");
    blocked(&report, "evidence", "uncertain_identity");
    let stale = json!({"recording":"silent","edition":"first","package":good["package"]});
    sys::replace_file_unsynced(&folder.join("rendered.json"), 0o600, &serde_json::to_vec(&stale)?)?;
    let review = command(folder, &["premium-build", "review", ".", "rendered.json"], StdinSpec::Null, 2).await?;
    assert_eq!(review["state"], "refused");
    assert!(review["blockers"][0]["what"].as_str().unwrap().starts_with("no candidate yet"));
    Ok(())
}
