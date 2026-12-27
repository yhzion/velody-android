//! Cases that are kept with their answers (`cases/PART.jsonl`), so that a change of what a part answers is seen. The answers were
//! Python's when the part was ported. When one is to change, `--renew` writes the new ones and the difference shows which.

use crate::answer;
use serde_json::Value;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const SHOWN: usize = 20;

struct Kept {
    case: Value,
    was: Option<String>,
    is: Value,
}

fn read(file: &Path) -> io::Result<Vec<Kept>> {
    let told = |why: &dyn std::fmt::Display, line: usize| io::Error::other(format!("{}:{line}: {why}", file.display()));
    fs::read_to_string(file)
        .map_err(|why| told(&why, 0))?
        .lines()
        .enumerate()
        .map(|(at, line)| {
            let mut case: Value = serde_json::from_str(line).map_err(|why| told(&why, at + 1))?;
            let was = case.as_object_mut().and_then(|fields| fields.shift_remove("answer")).map(|was| was.to_string());
            let is = answer(&case).into_json();
            Ok(Kept { case, was, is })
        })
        .collect()
}

/// Whether every case is answered as it is kept; says where not.
pub(crate) fn check(files: impl Iterator<Item = PathBuf>) -> io::Result<bool> {
    let mut out = io::stdout().lock();
    let (mut all, mut wrong) = (0, 0);
    for file in files {
        for (at, one) in read(&file)?.iter().enumerate() {
            all += 1;
            let is = one.is.to_string();
            if one.was.as_ref() == Some(&is) && one.is.get("not_asked").is_none() {
                continue;
            }
            wrong += 1;
            if wrong <= SHOWN {
                let was = one.was.as_deref().unwrap_or("nothing");
                writeln!(out, "{}:{}: {}\n    kept: {was}\n    now:  {is}", file.display(), at + 1, one.case)?;
            }
        }
    }
    writeln!(out, "{all} cases, {wrong} answered in another way")?;
    Ok(all != 0 && wrong == 0)
}

/// Writes the answers of today beside the cases.
pub(crate) fn renew(files: impl Iterator<Item = PathBuf>) -> io::Result<()> {
    for file in files {
        let mut text = String::new();
        for Kept { mut case, is, .. } in read(&file)? {
            if let Some(fields) = case.as_object_mut() {
                fields.insert("answer".to_owned(), is);
            }
            text.push_str(&case.to_string());
            text.push('\n');
        }
        #[expect(clippy::disallowed_methods, reason = "a file of the working tree, which git keeps")]
        fs::write(&file, text)?;
    }
    Ok(())
}
