//! Cases that are kept with their answers (`cases/PART.jsonl`), so that a change of what a part answers is seen. The answers were
//! Python's when the part was ported. When one is to change, `--renew` writes the new ones and the difference shows which.

use crate::{answer, args::Answer};
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const SHOWN: usize = 20;

// Bound even an unterminated line. Count the newline too, so every renewal can be read back.
const LINE_BYTES: usize = 16 * 1024 * 1024;

fn invalid(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.into())
}

fn at(file: &Path, why: io::Error) -> io::Error {
    io::Error::new(why.kind(), format!("{}:{why}", file.display()))
}

// Value alone silently takes the last of two equal keys. In particular, never let renewal erase a second
// input, answer or nested field. Build the same insertion-ordered JSON while checking each object once.
#[derive(Clone, Copy)]
struct Unique;

impl<'de> DeserializeSeed<'de> for Unique {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(self, input: D) -> Result<Value, D::Error> {
        input.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Unique {
    type Value = Value;

    fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("JSON with distinct object keys")
    }

    fn visit_map<M: MapAccess<'de>>(self, mut input: M) -> Result<Value, M::Error> {
        let mut fields = Map::new();
        while let Some(key) = input.next_key::<String>()? {
            if fields.insert(key, input.next_value_seed(self)?).is_some() {
                return Err(de::Error::custom("duplicate object key"));
            }
        }
        Ok(Value::Object(fields))
    }

    fn visit_seq<S: SeqAccess<'de>>(self, mut input: S) -> Result<Value, S::Error> {
        let mut items = Vec::new();
        while let Some(item) = input.next_element_seed(self)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
        Ok(value.into())
    }

    fn visit_str<E>(self, value: &str) -> Result<Value, E> {
        Ok(value.into())
    }
}

fn valid_answer(value: &Value) -> bool {
    let Some(fields) = value.as_object() else { return false };
    match (fields.get("got"), fields.get("raises")) {
        (Some(_), None) => fields.len() == 1 || fields.len() == 2 && fields.get("after").is_some_and(Value::is_object),
        (None, Some(Value::String(name))) => {
            !name.trim().is_empty() && (fields.len() == 1 || fields.len() == 2 && fields.get("text").is_some_and(Value::is_string))
        }
        (None, Some(Value::Array(tagged))) if fields.len() == 1 => match tagged.as_slice() {
            [Value::String(name)] | [Value::String(name), Value::String(_)] => !name.trim().is_empty(),
            _ => false,
        },
        _ => false,
    }
}

fn parse(line: &[u8]) -> io::Result<(Value, Option<Value>)> {
    let mut input = serde_json::Deserializer::from_slice(line);
    let mut case = Unique.deserialize(&mut input)?;
    input.end()?;
    let fields = case.as_object_mut().ok_or_else(|| invalid("case must be an object"))?;
    if fields.get("call").and_then(Value::as_str).is_none_or(|name| name.trim().is_empty()) {
        return Err(invalid("missing or invalid call"));
    }
    if !fields.get("args").is_some_and(Value::is_array) || fields.get("kwargs").is_some_and(|v| !v.is_object()) {
        return Err(invalid("expected args array and optional kwargs object"));
    }
    if fields.get("now").is_some_and(|v| v.as_str().is_none_or(|text| text.trim().is_empty())) {
        return Err(invalid("expected now as text"));
    }
    let was = fields.shift_remove("answer");
    if fields.contains_key("not_asked") || was.as_ref().is_some_and(|v| v.get("not_asked").is_some()) {
        return Err(invalid("not_asked is not an answer"));
    }
    if was.as_ref().is_some_and(|v| !valid_answer(v)) {
        return Err(invalid("malformed answer"));
    }
    Ok((case, was))
}

fn ask(case: &Value) -> io::Result<Value> {
    match answer(case) {
        Answer::NotAsked(why) => Err(invalid(format!("not_asked: {why}"))),
        said => Ok(said.into_json()),
    }
}

fn source(file: &Path) -> io::Result<File> {
    if !file.symlink_metadata()?.is_file() {
        return Err(invalid("expected a regular case file"));
    }
    File::open(file)
}

fn each(input: File, mut visit: impl FnMut(usize, Value, Option<Value>) -> io::Result<()>) -> io::Result<()> {
    let mut input = BufReader::new(input);
    let mut line = Vec::new();
    let mut number = 0;
    loop {
        number += 1;
        let here = |why: io::Error| io::Error::new(why.kind(), format!("{number}: {why}"));
        line.clear();
        match input.by_ref().take(LINE_BYTES as u64 + 1).read_until(b'\n', &mut line).map_err(here)? {
            0 if number == 1 => return Err(here(invalid("empty case file"))),
            0 => return Ok(()),
            n if n > LINE_BYTES => return Err(here(invalid("case line too long"))),
            _ => parse(&line).and_then(|(case, was)| visit(number, case, was)).map_err(here)?,
        }
    }
}

/// Whether every case is answered as it is kept; says where not.
pub(crate) fn check(files: impl Iterator<Item = PathBuf>) -> io::Result<bool> {
    let mut out = io::stdout().lock();
    let (mut all, mut wrong) = (0_u64, 0_usize);
    let (mut kept, mut current) = (Vec::new(), Vec::new());
    for file in files {
        let input = source(&file).map_err(|why| at(&file, why))?;
        each(input, |number, case, was| {
            let was = was.ok_or_else(|| invalid("missing answer"))?;
            // Object order is visible to callers, including inside got and after. Value equality ignores it.
            let is = ask(&case)?;
            all += 1;
            kept.clear();
            current.clear();
            serde_json::to_writer(&mut kept, &was)?;
            serde_json::to_writer(&mut current, &is)?;
            if kept != current {
                wrong += 1;
                if wrong <= SHOWN {
                    writeln!(out, "{}:{number}: {case}\n    kept: {was}\n    now:  {is}", file.display())?;
                }
            }
            Ok(())
        })
        .map_err(|why| at(&file, why))?;
    }
    writeln!(out, "{all} cases, {wrong} answered in another way")?;
    Ok(all != 0 && wrong == 0)
}

fn private_dir(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder.create(dir)
}

// Only paths and metadata live for the whole batch. The original stays in place while every case is
// answered. An adjacent private directory holds the replacement and a hard link for rollback.
struct Staged {
    file: PathBuf,
    dir: PathBuf,
    before: fs::Metadata,
    needs_backup: bool,
}

enum Version {
    Original,
    Renewed,
}

impl Staged {
    fn prepare(file: &Path, index: usize) -> io::Result<Self> {
        let input = source(file)?;
        let before = input.metadata()?;
        if before.permissions().readonly() {
            return Err(invalid("cannot renew a read-only file"));
        }
        #[cfg(unix)]
        if before.nlink() != 1 {
            return Err(invalid("duplicate or multiply linked case file"));
        }
        let dir = file.with_file_name(format!(".velody-renew-{}-{index}", std::process::id()));
        private_dir(&dir)?;
        let staged = Self { file: file.to_owned(), dir, before, needs_backup: false };
        let mut options = File::options();
        #[cfg(unix)]
        options.mode(0o600);
        let mut output = BufWriter::new(options.write(true).create_new(true).open(staged.dir.join("new"))?);
        let mut encoded = Vec::new();
        each(input, |_, mut case, _| {
            case["answer"] = ask(&case)?;
            encoded.clear();
            serde_json::to_writer(&mut encoded, &case)?;
            encoded.push(b'\n');
            if encoded.len() > LINE_BYTES {
                return Err(invalid("renewed case line too long"));
            }
            output.write_all(&encoded)
        })?;
        output.flush()?;
        output.get_ref().set_permissions(staged.before.permissions())?;
        output.get_ref().sync_all()?;
        fs::hard_link(file, staged.dir.join("old"))?;
        staged.sync_dirs()?;
        Ok(staged)
    }

    fn sync_dirs(&self) -> io::Result<()> {
        File::open(&self.dir)?.sync_all()?;
        File::open(self.file.with_file_name("."))?.sync_all()
    }

    fn install(&mut self) -> io::Result<()> {
        let now = self.file.symlink_metadata()?;
        let same = now.is_file() && now.len() == self.before.len() && now.modified()? == self.before.modified()?;
        #[cfg(unix)]
        let same = same && (now.dev(), now.ino(), now.nlink(), now.mode()) == (self.before.dev(), self.before.ino(), 2, self.before.mode());
        if !same {
            return Err(invalid("case file changed during renewal"));
        }
        self.replace(Version::Renewed)
    }

    fn replace(&mut self, with: Version) -> io::Result<()> {
        let (name, needs_backup) = match with {
            Version::Original => ("old", false),
            Version::Renewed => ("new", true),
        };
        #[expect(clippy::disallowed_methods, reason = "atomic replacement of a synced case file; both directories are synced below")]
        fs::rename(self.dir.join(name), &self.file)?;
        // Even a failure of the following sync must roll this file back.
        self.needs_backup = needs_backup;
        self.sync_dirs()
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.needs_backup {
            drop(fs::remove_file(self.dir.join("new")));
            drop(fs::remove_file(self.dir.join("old")));
            drop(fs::remove_dir(&self.dir));
        }
    }
}

fn install(mut staged: Vec<Staged>) -> io::Result<()> {
    if staged.is_empty() {
        return Err(invalid("no case files to renew"));
    }
    let done = staged.iter_mut().try_for_each(|one| one.install().map_err(|why| at(&one.file, why)));
    if let Err(why) = done {
        let mut report = why.to_string();
        for one in staged.iter_mut().rev().filter(|one| one.needs_backup) {
            if let Err(error) = one.replace(Version::Original) {
                report.push_str(&format!("; restoring {} from {}/old: {error}", one.file.display(), one.dir.display()));
            }
        }
        return Err(io::Error::new(why.kind(), report));
    }
    for one in &mut staged {
        one.needs_backup = false;
    }
    Ok(())
}

/// Writes the answers of today beside the cases, including fresh cases with no previous answer.
pub(crate) fn renew(files: impl Iterator<Item = PathBuf>) -> io::Result<()> {
    let staged = files.enumerate().map(|(i, file)| Staged::prepare(&file, i).map_err(|why| at(&file, why)));
    install(staged.collect::<io::Result<_>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Folder(PathBuf);

    impl Folder {
        fn new() -> io::Result<Self> {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("velody-cases-{}-{id}", std::process::id()));
            private_dir(&path)?;
            Ok(Self(path))
        }

        fn case(&self, name: &str, text: &str) -> io::Result<PathBuf> {
            let path = self.0.join(name);
            File::create_new(&path)?.write_all(text.as_bytes())?;
            Ok(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            drop(fs::remove_dir_all(&self.0));
        }
    }

    const KEPT: &str = r#"{"call":"py.split", "args":["a b"], "answer":{"got":["a","b"]}}"#;

    #[test]
    fn bad_files_do_not_hide_behind_good_ones_or_renew_them() -> io::Result<()> {
        assert!(!check(std::iter::empty())?);
        assert!(renew(std::iter::empty()).is_err());
        let dir = Folder::new()?;
        let good = dir.case("first", KEPT)?;
        for bad in [
            "",
            "\n",
            "null",
            "{}",
            r#"{"call":"figures.Figure"}"#,
            r#"{"call":"py.split","kwargs":{"text":"a b"},"answer":{"got":["a","b"]}}"#,
            r#"{"call":"py.split","args":[],"answer":{"got":[]}}"#,
            r#"{"call":"py.split","args":false,"kwargs":{"text":"a b"}}"#,
            r#"{"call":"py.split","args":["a b"],"kwargs":null}"#,
            r#"{"call":"py.split","args":["a b"],"now":42}"#,
            r#"{"call":"py.split","args":["a b"],"answer":null}"#,
            r#"{"call":"py.split","args":["a b"],"answer":{"got":[],"raises":"Wrong"}}"#,
            r#"{"call":"py.split","args":["a b"],"answer":{"got":[],"got":["a","b"]}}"#,
            r#"{"call":"py.split","args":["a b"],"answer":{"not_asked":"bad"}}"#,
            r#"{"call":"unknown.call","args":[],"answer":{"got":null}}"#,
        ] {
            let second = dir.case("second", bad)?;
            let files = [good.clone(), second.clone()];
            assert!(check(files.iter().cloned()).is_err(), "{bad}");
            assert!(renew(files.into_iter()).is_err(), "{bad}");
            assert_eq!(fs::read(&good)?, KEPT.as_bytes());
            assert_eq!(fs::read(&second)?, bad.as_bytes());
            fs::remove_file(second)?;
        }
        let missing = dir.0.join("absent");
        assert!(check([good.clone(), missing.clone()].into_iter()).is_err());
        assert!(renew([good.clone(), missing].into_iter()).is_err());
        assert_eq!(fs::read(&good)?, KEPT.as_bytes());
        assert_eq!(fs::read_dir(&dir.0)?.count(), 1);
        Ok(())
    }

    #[test]
    fn even_a_valid_case_cannot_exceed_the_line_bound() -> io::Result<()> {
        let dir = Folder::new()?;
        let file = dir.case("large", KEPT)?;
        let mut append = File::options().append(true).open(&file)?;
        io::copy(&mut io::repeat(b' ').take(LINE_BYTES as u64), &mut append)?;
        drop(append);
        assert!(check(std::iter::once(file.clone())).is_err());
        assert!(renew(std::iter::once(file.clone())).is_err());
        assert_eq!(file.metadata()?.len(), (KEPT.len() + LINE_BYTES) as u64);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn a_link_or_a_second_name_cannot_redirect_a_rewrite() -> io::Result<()> {
        let dir = Folder::new()?;
        let file = dir.case("original", KEPT)?;
        let link = dir.0.join("link");
        std::os::unix::fs::symlink(&file, &link)?;
        assert!(renew(std::iter::once(link.clone())).is_err());
        assert_eq!(fs::read_link(link)?, file);
        assert!(renew([file.clone(), file.clone()].into_iter()).is_err());
        fs::hard_link(&file, dir.0.join("alias"))?;
        assert!(renew(std::iter::once(file.clone())).is_err());
        assert_eq!(fs::read(file)?, KEPT.as_bytes());
        Ok(())
    }

    #[test]
    fn late_bad_lines_have_locations_and_leave_the_original_intact() -> io::Result<()> {
        let dir = Folder::new()?;
        let text = format!("{KEPT}\n{{");
        let file = dir.case("mixed", &text)?;
        for error in [check(std::iter::once(file.clone())).unwrap_err(), renew(std::iter::once(file.clone())).unwrap_err()] {
            assert!(error.to_string().contains("mixed:2:"), "{error}");
        }
        assert_eq!(fs::read(file)?, text.as_bytes());
        Ok(())
    }

    #[test]
    fn failed_second_install_restores_the_first_file() -> io::Result<()> {
        let dir = Folder::new()?;
        let a = dir.case("a", KEPT)?;
        let b = dir.case("b", KEPT)?;
        let first = Staged::prepare(&a, 0)?;
        let second = Staged::prepare(&b, 1)?;
        // Simulate a late rename failure, after both complete replacements have been written.
        fs::remove_file(second.dir.join("new"))?;
        assert!(install(vec![first, second]).is_err());
        assert_eq!(fs::read(a)?, KEPT.as_bytes());
        assert_eq!(fs::read(b)?, KEPT.as_bytes());
        assert_eq!(fs::read_dir(&dir.0)?.count(), 2);
        Ok(())
    }

    #[test]
    fn renew_fresh_and_changed_answers_without_losing_order_clock_effects_or_exceptions() -> io::Result<()> {
        let dir = Folder::new()?;
        let fresh = r#"{"now":"2026-10-03T14:05:06.500000","call":"roles.extract_json_object","args":["{\"b\":2,\"a\":1}"]}"#;
        let ordered = r#"{"now":"2026-10-03T14:05:06.500000","call":"roles.extract_json_object","args":["{\"b\":2,\"a\":1}"],"answer":{"got":{"b":2,"a":1}}}"#;
        let feed = r#"{"call":"cues.CueParser.feed","args":[{"buf":""},"<cue id=\"a\"><p>하나</p></cue"],"answer":{"got":[],"after":{"0":{"buf":"<cue id=\"a\"><p>하나</p></cue"}}}}"#;
        let raises = r#"{"call":"cues.share","args":[0,true],"answer":{"raises":"ZeroDivisionError"}}"#;
        let tagged = r#"{"call":"figures.Figure.run","args":[{"$list":[]},["value","None"]],"answer":{"raises":["Wrong","this is not part of the language"]}}"#;
        let first = dir.case("fresh", fresh)?;
        assert!(check(std::iter::once(first.clone())).is_err());
        let expected = format!("{ordered}\n{feed}\n{raises}\n{tagged}\n");
        for changed in [
            expected.replace(r#""b":2,"a":1"#, r#""a":1,"b":2"#),
            expected.replace(r#""0":{"buf":"<cue"#, r#""0":{"buf":"wrong"#),
            expected.replace("ZeroDivisionError", "TypeError"),
            expected.replace("this is not part of the language", "other"),
        ] {
            let other = dir.case("changed", &changed)?;
            assert!(!check(std::iter::once(other.clone()))?);
            fs::remove_file(other)?;
        }
        let second = dir.case("existing", &expected.replace("ZeroDivisionError", "TypeError"))?;
        let files = [first.clone(), second.clone()];
        renew(files.iter().cloned())?;
        assert_eq!(fs::read(first)?, format!("{ordered}\n").as_bytes());
        assert_eq!(fs::read(second)?, expected.as_bytes());
        assert!(check(files.into_iter())?);
        Ok(())
    }
}
