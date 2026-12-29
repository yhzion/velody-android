//! His mail, both accounts, and the few things that change it, from `backend/mails.py`: a mail is sent, or moved to the trash, the
//! archive or the spam, only through a frozen proposal he has pressed for (`acts`). Which mail that is, is what the job has been
//! shown (`note`): kept in memory, nowhere else.

use crate::calendar::{Connector, Error};
use percent_encoding::percent_decode_str;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use velody_logic::agent_reach::refused;
use velody_logic::company_read::{OF_GMAIL, OF_SERVER};
use velody_logic::mails::{Account, Folder, account_of, missed};
use velody_logic::py::raised::Raised;
use velody_logic::py::{text, value};

/// A mail as it goes out without files.
pub struct Letter<'a> {
    pub to: &'a Value,
    pub cc: &'a Value,
    pub bcc: &'a Value,
    pub subject: &'a Value,
    pub body: &'a Value,
}

pub struct Mails<C> {
    connector: C,
    seen: Mutex<HashMap<String, Value>>,
}

impl<C: Connector> Mails<C> {
    pub fn new(connector: C) -> Self {
        Self { connector, seen: Mutex::default() }
    }

    /// Mails as the job has read them: by these alone can one be moved, under words the account has given and not the job's.
    pub fn note(&self, found: &[Map<String, Value>]) {
        let read: Vec<(String, Value)> = found
            .iter()
            .filter_map(|one| {
                // an id that is not words is never found again: the Python looks it up by words
                let id = one.get("id").and_then(Value::as_str).filter(|id| !id.is_empty())?;
                let said = |key| one.get(key).filter(|said| value::truthy(said)).cloned().unwrap_or_else(|| "".into());
                Some((id.to_owned(), json!({"id": id, "from": said("from"), "subject": said("subject"), "at": said("at")})))
            })
            .collect();
        self.seen.lock().unwrap_or_else(PoisonError::into_inner).extend(read);
    }

    /// The mail of this id, as it was read.
    pub fn seen(&self, id: &Value) -> Result<Value, Raised> {
        let id = if value::truthy(id) { value::str(id) } else { String::new() };
        let found = self.seen.lock().unwrap_or_else(PoisonError::into_inner).get(text::strip(&id)).cloned();
        found.ok_or_else(|| refused("그런 메일을 읽은 적이 없다. mail_search로 먼저 찾고 그 id를 그대로 적는다"))
    }

    /// A mail without files, from the account he sends it from.
    pub async fn send(&self, account: Account, letter: Letter<'_>) -> Result<(), Error> {
        let mut given = Map::from_iter([
            ("to".to_owned(), letter.to.clone()),
            ("subject".to_owned(), letter.subject.clone()),
            ("body".to_owned(), letter.body.clone()),
        ]);
        for (key, people) in [("cc", letter.cc), ("bcc", letter.bcc)] {
            if value::truthy(people) {
                given.insert(key.to_owned(), people.clone());
            }
        }
        let tool = match account {
            Account::Company => {
                given.insert("bodyType".to_owned(), "text".into());
                format!("{OF_SERVER}outlook_send_mail")
            }
            Account::Google => format!("{OF_GMAIL}send_message"),
        };
        self.connector.ask(&tool, vec![Value::Object(given)]).await.map(drop)
    }

    /// These to the trash, the archive or the spam of the account each is in; how many of them were not moved. Nothing is removed
    /// for good: the trash of both keeps it.
    pub async fn move_to(&self, ids: &[&str], to: Folder) -> Result<i64, Error> {
        let own: Vec<&str> = ids.iter().copied().filter(|id| account_of(id) == Account::Google).collect();
        // the id Graph knows the mail by
        let theirs: Vec<String> = ids
            .iter()
            .filter(|id| account_of(id) == Account::Company)
            .map(|id| percent_decode_str(id.split_once(':').map_or("", |(_, after)| after)).decode_utf8_lossy().into_owned())
            .collect();
        if !own.is_empty() {
            let (tool, labels) = match to {
                Folder::Trash => ("trash_thread", None),
                Folder::Spam => ("mark_thread_spam", None),
                Folder::Archive => ("unlabel_thread", Some(json!(["INBOX"]))),
            };
            let asked = own.iter().map(|id| {
                let mut one = json!({"threadId": id});
                if let (Some(labels), Some(one)) = (&labels, one.as_object_mut()) {
                    one.insert("labelIds".to_owned(), labels.clone());
                }
                one
            });
            self.connector.ask(&format!("{OF_GMAIL}{tool}"), asked.collect()).await?;
        }
        if theirs.is_empty() {
            return Ok(0);
        }
        let (tool, asked): (_, Vec<Value>) = match to {
            Folder::Trash => ("outlook_batch_delete_messages", theirs.chunks(50).map(|some| json!({"messageIds": some})).collect()),
            Folder::Archive | Folder::Spam => {
                let folder = if to == Folder::Archive { "archive" } else { "spam" };
                (
                    "outlook_batch_modify_labels",
                    theirs.chunks(5).map(|some| json!({"messageIds": some, "moveToFolderId": folder})).collect(),
                )
            }
        };
        let count = i64::try_from(theirs.len()).unwrap_or(i64::MAX);
        let parts = match self.connector.ask(&format!("{OF_SERVER}{tool}"), asked).await {
            // those of the other account have been moved: "nothing was done" would be wrong
            Err(Error::Undone(_)) if !own.is_empty() => return Ok(count),
            parts => parts?,
        };
        missed(parts.iter().flatten(), count).map_err(|why| match why {
            Raised::Python(kind) => Error::Failed(kind),
            Raised::Ours(_, words) => Error::Refused(words),
            Raised::Pattern(_) => Error::Failed("error"),
        })
    }
}
