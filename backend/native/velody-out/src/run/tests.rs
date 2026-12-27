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
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o700).open(&path)?;
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_file(&self.0) {
                tracing::warn!("run.collect (test program): cleanup {:?}", error.kind());
            }
        }
    }
    let _remove = Remove(path.clone());
    file.write_all(b"printf 'wrong interpreter'\n")?;
    drop(file);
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
