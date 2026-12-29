use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::{ffi::OsStrExt, fs::symlink};
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha256};

const BIN: &str = env!("CARGO_BIN_EXE_velody-source-id");

fn write(root: &Path, name: &[u8], data: &[u8]) -> io::Result<()> {
    let path = root.join(OsStr::from_bytes(name));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, data)
}

// Each caller supplies the exact ordered input list, independent of discovery and sorting.
fn check(folder: &Path, names: &[&[u8]]) -> io::Result<Vec<u8>> {
    let mut expected = Sha256::new();
    for &name in names {
        expected.update(name);
        expected.update([0]);
        expected.update(fs::read(folder.join(OsStr::from_bytes(name)))?);
        expected.update([0]);
    }
    let mut line = Vec::with_capacity(65);
    for byte in expected.finalize() {
        write!(line, "{byte:02x}")?;
    }
    line.push(b'\n');
    for arg in [folder, Path::new(".")] {
        let out = Command::new(BIN).current_dir(folder).arg(arg).output()?;
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, line);
        assert!(out.stderr.is_empty());
    }
    Ok(line)
}

#[test]
fn workspace_hashes_raw_names_in_byte_order_and_skips_links_and_output() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let checkout = tmp.path().join("target/checkout");
    let root = checkout.join("native");
    write(
        &root,
        b"Cargo.toml",
        b"[workspace]\nmembers=['logic','linked/logic','target/pkg','stub']",
    )?;
    write(&root, b"Cargo.lock", b"lock")?;
    write(&root, b"rust-toolchain.toml", b"toolchain")?;
    write(
        &root,
        b"logic/Cargo.toml",
        b"[package]\nname='logic'\n[dependencies]\nextra={path='../extra'}",
    )?;
    write(&root, b"logic/src/a/x.rs", b"nested")?;
    write(&root, b"logic/src/a.rs", b"first\0file")?;
    write(&root, b"logic/src/\xff.rs", b"raw name")?;
    for name in [
        "logic/src/a.rs~",
        "logic/src/target/deep/lib.rs",
        "extra/src/lib.rs",
        "target/pkg/src/lib.rs",
    ] {
        write(&root, name.as_bytes(), b"ignored")?;
    }
    fs::create_dir(root.join("stub"))?;
    symlink("../logic/src", root.join("stub/src"))?;
    symlink(".", root.join("linked"))?;
    symlink(".", root.join("logic/src/loop"))?;
    symlink("a.rs~", root.join("logic/src/alias.rs"))?;
    let alias = tmp.path().join("alias");
    symlink(&checkout, &alias)?;
    let names: &[&[u8]] = &[
        b"Cargo.lock",
        b"Cargo.toml",
        b"logic/Cargo.toml",
        b"logic/src/a.rs",
        b"logic/src/a/x.rs",
        b"logic/src/\xff.rs",
        b"rust-toolchain.toml",
    ];
    check(&root, names)?;
    check(&alias.join("native"), names)?;
    Ok(())
}

#[test]
fn package_follows_target_and_build_paths_once_even_in_cycles() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    write(
        root,
        b"queue/Cargo.toml",
        br#"[package]
name='queue'
[workspace]
[dependencies]
registry='1'
linked={path='../linked'}
output={path='target/output'}
[target.'cfg(unix)'.dependencies]
helper={path='../missing/../helper'}
[dev-dependencies]
test={path='../test'}"#,
    )?;
    write(root, b"queue/src/main.rs", b"main")?;
    write(
        root,
        b"helper/Cargo.toml",
        b"[build-dependencies]\nshared={path='../shared'}",
    )?;
    write(
        root,
        b"shared/Cargo.toml",
        b"[dependencies]\nqueue={path='../queue'}",
    )?;
    write(root, b"test/Cargo.toml", b"invalid, dev only")?;
    write(root, b"queue/target/output/src/lib.rs", b"ignored")?;
    symlink("test", root.join("linked"))?;
    let queue = root.join("queue");
    let before = check(
        &queue,
        &[
            b"../helper/Cargo.toml",
            b"../shared/Cargo.toml",
            b"Cargo.toml",
            b"src/main.rs",
        ],
    )?;
    write(root, b"shared/src/lib.rs", b"build dependency")?;
    let after = check(
        &queue,
        &[
            b"../helper/Cargo.toml",
            b"../shared/Cargo.toml",
            b"../shared/src/lib.rs",
            b"Cargo.toml",
            b"src/main.rs",
        ],
    )?;
    assert_ne!(before, after);
    Ok(())
}

#[test]
fn includes_are_direct_byte_matches_relative_to_each_source() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("queue");
    write(&root, b"Cargo.toml", b"[package]")?;
    write(
        &root,
        b"src/lib.rs",
        b"include_str!(\n \"words\"); include_bytes!(\"../../\xfe.rs\"); \
          include_str!(\"./words\"); notinclude_str!(\"skip\"); \
          include_str!(\"alias\"); include_str!(\"missing\");",
    )?;
    write(&root, b"src/words", b"one")?;
    write(&root, b"../\xfe.rs", b"\xffinclude_str!(\"other\")")?;
    write(&root, b"../other", b"not recursive")?;
    write(&root, b"src/skip", b"ignored")?;
    symlink("skip", root.join("src/alias"))?;
    let names: &[&[u8]] = &[b"../\xfe.rs", b"Cargo.toml", b"src/lib.rs", b"src/words"];
    let before = check(&root, names)?;
    write(&root, b"src/words", b"two")?;
    assert_ne!(before, check(&root, names)?);
    Ok(())
}

#[test]
fn invalid_invocations_and_manifests_never_print_an_id() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    write(tmp.path(), b"bad/Cargo.toml", b"[package")?;
    write(
        tmp.path(),
        b"wrong/Cargo.toml",
        b"[package]\n[dependencies]\na={path=42}",
    )?;
    write(
        tmp.path(),
        b"broken/Cargo.toml",
        b"[package]\n[dependencies]\na={path='../bad'}",
    )?;
    for args in [
        vec![],
        vec![""],
        vec!["a", "b"],
        vec!["missing"],
        vec!["bad/Cargo.toml"],
        vec!["bad"],
        vec!["wrong"],
        vec!["broken"],
    ] {
        let out = Command::new(BIN)
            .current_dir(tmp.path())
            .args(&args)
            .output()?;
        assert_eq!(out.status.code(), Some(1), "{args:?}: {out:?}");
        assert!(out.stdout.is_empty());
        assert!(!out.stderr.is_empty());
    }
    Ok(())
}
