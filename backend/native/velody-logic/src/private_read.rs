//! His mail and calendars read for a job, from `backend/private_read.py`.

/// The tools, and the consent each account needs for them: his own, then the company's.
pub const TOOLS: [(&str, [&str; 2]); 3] =
    [("mail_search", ["mail", "company_mail"]), ("mail_read", ["mail", "company_mail"]), ("calendar_events", ["calendar", "company"])];
