use super::*;
use http_body_util::BodyExt;

static SLOTS: Semaphore = Semaphore::const_new(READS);

#[tokio::test]
async fn only_requested_keys_are_disclosed_without_opening_the_share() -> io::Result<()> {
    let member = Member { bytes: 11280, sha256: "1".repeat(64) };
    let model = Model { asset: "Mug_a01".into(), glb: member.clone(), png: member };
    let key = format!("{}.glb", model.stem());
    let catalog = simready::fixture("/absent/models".into(), "/absent".into(), "//fixture/share".into(), model);
    let mut library = Library { catalog: Some(&catalog), table: Path::new("/absent/table"), slots: &SLOTS };
    let path = b"/simready/props/Mug_a01,unknown,Mug_a01";
    let hit = library.answer(path, path).await.unwrap()?;
    assert_eq!(hit.status(), StatusCode::OK);
    assert_eq!(hit.headers()[CACHE_CONTROL], "no-store");
    assert_eq!(hit.headers()[CONTENT_TYPE], "application/json");
    assert_eq!(hit.into_body().collect().await.unwrap().to_bytes(), format!("{{\"Mug_a01\":\"{key}\"}}"));
    let miss = b"/simready/props/mug_a01,Mug";
    assert_eq!(library.answer(miss, miss).await.unwrap()?.into_body().collect().await.unwrap().to_bytes(), "{}");
    for suffix in ["", "Mug_a01/..", "Mug_a01%2F", "Mug_a01,", &"a".repeat(65), &["Mug_a01"; 25].join(",")] {
        let bad = format!("/simready/props/{suffix}");
        let result = library.answer(bad.as_bytes(), bad.as_bytes()).await.unwrap()?;
        assert_eq!(result.status(), StatusCode::NOT_FOUND);
        assert_eq!(result.headers()[CACHE_CONTROL], "no-store");
    }
    assert_eq!(
        library.answer(path, b"http://elsewhere/simready/props/Mug_a01,unknown,Mug_a01").await.unwrap()?.status(),
        StatusCode::NOT_FOUND
    );
    library.catalog = None;
    let off = library.answer(path, path).await.unwrap()?;
    assert_eq!(off.status(), StatusCode::NO_CONTENT);
    assert_eq!(off.headers()[CACHE_CONTROL], "no-store");
    assert!(off.into_body().collect().await.unwrap().to_bytes().is_empty());
    Ok(())
}
