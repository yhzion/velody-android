//! His mail, both accounts, from `backend/mails.py`: which account a mail leads back to, what may be moved and what was not.

use crate::agent_reach::refused;
use crate::py::{
    num,
    raised::{Raised, Result},
    value,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Mails in one proposal: he reads every one before he presses.
pub const MOST: usize = 20;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Account {
    Company,
    Google,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Folder {
    Trash,
    Archive,
    Spam,
}

pub fn account_of(id: &str) -> Account {
    if id.starts_with(crate::microsoft::ID) || id.starts_with(crate::company_read::ID) { Account::Company } else { Account::Google }
}

/// Refused for what no account can do. The connector to the company takes mail to the trash and to folders, and never to the junk.
pub fn movable<'a>(ids: impl IntoIterator<Item = &'a str>, to: Folder) -> Result<()> {
    if to == Folder::Spam && ids.into_iter().any(|id| account_of(id) == Account::Company) {
        return Err(refused(
            "회사 메일은 스팸함으로 옮길 수 없다. 연결된 Microsoft 365가 허락하지 않는다. 휴지통(trash)이나 보관함(archive)으로 옮길 수 있고, 스팸 신고는 Outlook에서 직접 해야 한다고 말한다",
        ));
    }
    Ok(())
}

/// `int(value or 0)`
fn count_of(said: Option<&Value>) -> Result<i128> {
    let Some(said) = said.filter(|said| value::truthy(said)) else { return Ok(0) };
    let found = match said {
        Value::String(written) => num::int_of(written),
        Value::Bool(_) | Value::Number(_) => value::int(said).map_or_else(|| num::trunc(value::number(said).unwrap_or_default()), Ok),
        _ => return Err(Raised::Python("TypeError")),
    };
    found.map_err(|_unfit| Raised::Python("ValueError"))
}

/// How many of `count` the connector says it has not moved; none when it says nothing of it.
pub fn missed<'a>(parts: impl IntoIterator<Item = &'a Map<String, Value>>, count: i64) -> Result<i64> {
    let (mut told, mut moved) = (false, 0_i128);
    for part in parts {
        let Some(n) = part.get("movedCount").and_then(value::int) else { continue };
        told = true;
        moved = moved.saturating_add(n).saturating_add(count_of(part.get("alreadyTrashedCount"))?);
    }
    if !told {
        return Ok(0);
    }
    i64::try_from(i128::from(count).saturating_sub(moved).max(0)).map_err(|_huge| Raised::Python("OverflowError"))
}
