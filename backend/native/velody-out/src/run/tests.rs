use std::ffi::OsString;

use super::spec::Actor;
use super::stream::{Line, Lines};
use super::{CollectSpec, CommandSpec, OutError, OutputData, collect};
use tokio::io::AsyncWriteExt;

#[test]
fn diagnostics_hide_in_band_details() {
    let actor = Actor { shape: "run.helper", program: "test program" };
    let error = actor.error(OutError::HelperError("made-up private output".into()));
    assert_eq!(error.to_string(), "run.helper (test program): HelperError");
    assert_eq!(format!("{error:?}"), error.to_string());
}

#[tokio::test]
async fn line_limit_rejects_one_frame_without_losing_the_next() -> std::io::Result<()> {
    let (mut writer, reader) = tokio::io::duplex(32);
    let mut lines = Lines::new(reader, 4);
    writer.write_all(b"abc").await?;
    // Poll once with an incomplete line, then cancel that read.
    assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(std::pin::pin!(lines.next()).as_mut().poll(cx).is_pending())).await);
    writer.write_all(b"de\nok\n").await?;
    assert!(matches!(lines.next().await, Ok(Line::TooLong)));
    assert!(matches!(lines.next().await, Ok(Line::Data(bytes)) if bytes == b"ok\n"));
    Ok(())
}

#[tokio::test]
async fn invalid_executable_format_is_never_interpreted_as_shell() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::temp_dir().join(format!("velody-out-test-exec-{}", std::process::id()));
    // A shell writes the file: a write descriptor of ours would also be held by any program that another test starts at that
    // moment, and until that one runs the file is busy (ETXTBSY) and not malformed.
    let script = r#"set -C && echo "printf 'wrong interpreter'" >"$0" && chmod 700 "$0""#;
    let mut argv: Vec<OsString> = ["/bin/sh", "-c", script].map(OsString::from).into();
    argv.push(path.clone().into_os_string());
    let written = collect(&CollectSpec { command: CommandSpec { argv, ..CommandSpec::default() }, ..CollectSpec::default() }).await?;
    assert!(written.exit.ok());
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_file(&self.0) {
                tracing::warn!("run.collect (test program): cleanup {:?}", error.kind());
            }
        }
    }
    let _remove = Remove(path.clone());
    let result = collect(&CollectSpec {
        command: CommandSpec { argv: vec![path.into_os_string()], ..CommandSpec::default() },
        ..CollectSpec::default()
    })
    .await;
    assert!(matches!(result, Err(error) if matches!(error.kind(), OutError::NotExecutable)));
    Ok(())
}

#[tokio::test]
async fn exact_cap_does_not_mark_stream_truncated() -> Result<(), OutError> {
    let out = collect(&CollectSpec {
        command: CommandSpec { argv: ["/usr/bin/printf", "AB"].map(OsString::from).into(), ..CommandSpec::default() },
        max_bytes: Some(2),
        ..CollectSpec::default()
    })
    .await?;
    assert_eq!(out.stdout, Some(OutputData::Bytes(b"AB".to_vec())));
    assert!(!out.truncated);
    Ok(())
}

#[tokio::test]
async fn a_ready_notice_is_not_part_of_a_numbered_reply() -> Result<(), OutError> {
    use super::{HelperAsk, HelperSpec, JsonHelper, OnTimeout, ReplyFraming};
    use serde_json::json;

    let script = r#"echo '{"ready":true}'
read -r request
echo '{"id":0,"beats":[]}'
echo '{"id":1,"lines":["not ours"]}'
echo '{"id":0,"lines":[]}'"#;
    let mut helper = JsonHelper::new(HelperSpec {
        command: CommandSpec { argv: ["/bin/sh", "-c", script].map(OsString::from).into(), ..CommandSpec::default() },
        inherit_stderr: false,
        framing: ReplyFraming::ObjectUntil,
        on_timeout: OnTimeout::Kill,
        max_line_bytes: HelperSpec::DEFAULT_MAX_LINE_BYTES,
    });
    let request = HelperAsk {
        payload: json!({}),
        timeout: std::time::Duration::from_secs(5),
        until_key: None,
        answer_key: None,
        item_key: None,
        done_key: None,
    };
    let answer = helper.ask(&request).await?;
    helper.close().await?;
    assert_eq!(answer, json!([{"id":0,"beats":[]},{"id":0,"lines":[]}]));
    Ok(())
}
