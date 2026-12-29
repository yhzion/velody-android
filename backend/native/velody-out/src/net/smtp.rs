use super::{
    OutError, SecretString,
    connect::{self, Guard, Line},
    reader::{Budget, IdleIo, control_line, io_error},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    Message,
    address::Envelope,
    message::{
        Attachment as MimeAttachment, Mailbox, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType, HeaderName, HeaderValue},
    },
};
use tokio::io::{AsyncWriteExt, BufReader};

/// Why a mail did not go: what `smtplib` raises for it, and what happened on the line.
#[derive(Debug)]
pub struct SmtpError {
    pub raised: &'static str,
    /// The mail itself had been sent off and no answer to it came: nobody knows whether it has gone.
    pub unanswered: bool,
    pub why: OutError,
}

impl std::fmt::Display for SmtpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.raised, self.why)
    }
}

impl std::error::Error for SmtpError {}

fn raise(raised: &'static str, why: &str) -> SmtpError {
    SmtpError { raised, unanswered: false, why: OutError::Network(why.to_owned()) }
}

pub struct Attachment {
    pub name: String,
    pub data: Vec<u8>,
}

pub struct SmtpReq {
    pub host: String,
    pub port: u16,
    pub user: SecretString,
    pub password: SecretString,
    pub from: String,
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    pub body: String,
    pub message_id: String,
    pub attachments: Vec<Attachment>,
    pub timeout_s: f64,
}

fn invalid() -> OutError {
    OutError::Decode("invalid mail message".into())
}
fn safe_field(text: &str) -> Result<(), OutError> {
    if text.chars().any(char::is_control) {
        return Err(invalid());
    }
    Ok(())
}
fn mailbox(text: &str) -> Result<Mailbox, OutError> {
    safe_field(text)?;
    text.parse().map_err(|_why| invalid())
}

fn message(req: &mut SmtpReq) -> Result<Message, OutError> {
    safe_field(&req.subject)?;
    safe_field(&req.message_id)?;
    let mut builder = Message::builder().from(mailbox(&req.from)?).subject(&req.subject).message_id(Some(req.message_id.clone()));
    for (name, people) in [("To", &req.to), ("Cc", &req.cc)] {
        people.iter().try_for_each(|one| safe_field(one))?;
        if !people.is_empty() {
            let name = HeaderName::new_from_ascii(name.to_owned()).map_err(|_why| invalid())?;
            builder = builder.raw_header(HeaderValue::new(name, people.join(", ")));
        }
    }
    // the addresses of the line are given by `send`; `lettre` only wants that there are some
    let from = mailbox(&req.from)?.email;
    builder = builder.envelope(Envelope::new(Some(from.clone()), vec![from]).map_err(|_why| invalid())?);
    let body =
        SinglePart::builder().header(ContentType::TEXT_PLAIN).header(ContentTransferEncoding::Base64).body(std::mem::take(&mut req.body));
    if req.attachments.is_empty() {
        return builder.singlepart(body).map_err(|_why| invalid());
    }
    let content_type = ContentType::parse("application/octet-stream").map_err(|_why| invalid())?;
    let mut mime = MultiPart::mixed().singlepart(body);
    for attachment in std::mem::take(&mut req.attachments) {
        safe_field(&attachment.name)?;
        mime = mime.singlepart(MimeAttachment::new(attachment.name).body(attachment.data, content_type.clone()));
    }
    builder.multipart(mime).map_err(|_why| invalid())
}

/// What the server says it can do, of its answer to `EHLO`.
#[derive(Default)]
struct Features {
    starttls: bool,
    size: bool,
    smtputf8: bool,
    auth: Option<String>,
}

impl Features {
    fn read(lines: &[String]) -> Self {
        let mut found = Self::default();
        for line in lines.iter().skip(1) {
            let more = |auth: &mut Option<String>, said: &str| {
                let auth = auth.get_or_insert_default();
                auth.push(' ');
                auth.push_str(said);
            };
            // the old way of naming them
            if line.get(..5).is_some_and(|head| head.eq_ignore_ascii_case("auth=")) {
                more(&mut found.auth, line.get(5..).unwrap_or_default());
                continue;
            }
            let end = line.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-')).unwrap_or(line.len());
            let (word, rest) = line.split_at_checked(end).unwrap_or((line, ""));
            if !word.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                continue;
            }
            match word.to_ascii_lowercase().as_str() {
                "starttls" => found.starttls = true,
                "size" => found.size = true,
                "smtputf8" => found.smtputf8 = true,
                "auth" => more(&mut found.auth, rest.trim()),
                _ => {}
            }
        }
        found
    }
}

struct Reply {
    code: i32,
    lines: Vec<String>,
}

/// Whether `base64.decodebytes` takes this: it passes over what is no digit, and wants the padding of the last group.
fn decodes(challenge: &[u8]) -> bool {
    let digits = challenge.iter().filter(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'='));
    let data = digits.clone().take_while(|byte| **byte != b'=').count();
    let padding = digits.skip(data).count();
    match data & 3 {
        0 => true,
        1 => false,
        rest => padding >= 4_usize.saturating_sub(rest),
    }
}

/// The line to the server, none once it is closed.
struct Smtp {
    line: Option<BufReader<IdleIo<Line>>>,
}

fn closed() -> SmtpError {
    raise("SMTPServerDisconnected", "the server closed the line")
}

impl Smtp {
    fn new(line: Line, budget: Budget) -> Self {
        Self { line: Some(BufReader::new(IdleIo::new(line, budget.idle))) }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), SmtpError> {
        let line = self.line.as_mut().ok_or_else(closed)?.get_mut();
        let written = async {
            line.write_all(bytes).await?;
            line.flush().await
        };
        if let Err(why) = written.await {
            self.line = None;
            return Err(SmtpError { raised: "SMTPServerDisconnected", unanswered: false, why: io_error(why) });
        }
        Ok(())
    }

    /// A whole answer; its code is that of its last line, -1 when that is no number.
    async fn reply(&mut self) -> Result<Reply, SmtpError> {
        let mut lines = Vec::new();
        for _ in 0..100 {
            let reader = self.line.as_mut().ok_or_else(closed)?;
            let response = match control_line(reader, 8192).await {
                Ok(response) => response,
                Err(why) => {
                    self.line = None;
                    return Err(SmtpError { raised: "SMTPServerDisconnected", unanswered: false, why });
                }
            };
            let text = String::from_utf8_lossy(response.get(4..).unwrap_or_default());
            lines.push(text.trim_matches([' ', '\t', '\r', '\n']).to_owned());
            let code = response.get(..3).and_then(|code| std::str::from_utf8(code).ok()).and_then(|code| code.trim().parse::<i32>().ok());
            let Some(code) = code else { return Ok(Reply { code: -1, lines }) };
            if response.get(3) != Some(&b'-') {
                return Ok(Reply { code, lines });
            }
        }
        self.line = None;
        Err(closed())
    }

    async fn command(&mut self, command: &str) -> Result<Reply, SmtpError> {
        self.write(command.as_bytes()).await?;
        self.reply().await
    }

    /// `EHLO`, and `HELO` when that is not taken.
    async fn hello(&mut self) -> Result<Features, SmtpError> {
        let ehlo = self.command("EHLO [127.0.0.1]\r\n").await?;
        if (200..=299).contains(&ehlo.code) {
            return Ok(if ehlo.code == 250 { Features::read(&ehlo.lines) } else { Features::default() });
        }
        let helo = self.command("HELO [127.0.0.1]\r\n").await?;
        if !(200..=299).contains(&helo.code) {
            return Err(raise("SMTPHeloError", "the greeting was refused"));
        }
        Ok(Features::default())
    }

    async fn secure(&mut self, host: &str, budget: Budget) -> Result<(), SmtpError> {
        if !self.hello().await?.starttls {
            return Err(SmtpError {
                raised: "SMTPNotSupportedError",
                unanswered: false,
                why: OutError::Tls("SMTP server does not offer STARTTLS".into()),
            });
        }
        if self.command("STARTTLS\r\n").await?.code != 220 {
            return Err(raise("SMTPResponseException", "STARTTLS was refused"));
        }
        let reader = self.line.take().ok_or_else(closed)?;
        if !reader.buffer().is_empty() {
            return Err(SmtpError { raised: "SSLError", unanswered: false, why: OutError::Tls("unexpected bytes before STARTTLS".into()) });
        }
        let line = connect::tls(reader.into_inner().into_inner(), host, budget).await.map_err(|why| {
            let raised = if why.to_string().contains("certificate") { "SSLCertVerificationError" } else { "SSLError" };
            SmtpError { raised, unanswered: false, why }
        })?;
        *self = Self::new(line, budget);
        Ok(())
    }

    /// `AUTH`: the ways of it in the order `smtplib` tries them. `CRAM-MD5`, which it would try first, is not spoken here.
    async fn auth(&mut self, features: &Features, req: &SmtpReq) -> Result<(), SmtpError> {
        let Some(advertised) = &features.auth else { return Err(raise("SMTPNotSupportedError", "no SMTP AUTH")) };
        let user = req.user.expose_secret();
        let password = req.password.expose_secret();
        let mut refused = None;
        for method in ["PLAIN", "LOGIN"].into_iter().filter(|method| advertised.split_ascii_whitespace().any(|one| one == *method)) {
            if !user.is_ascii() || !password.is_ascii() {
                return Err(raise("UnicodeEncodeError", "a name or password that is not ASCII"));
            }
            let plain = method == "PLAIN";
            let first = if plain { STANDARD.encode(format!("\0{user}\0{password}")) } else { STANDARD.encode(user) };
            let mut reply = self.command(&format!("AUTH {method} {first}\r\n")).await?;
            let mut challenges = 1_u8;
            while reply.code == 334 {
                // `auth` reads the challenge before it answers, also where the answer does not hang on it
                if !decodes(reply.lines.join("\n").as_bytes()) {
                    return Err(raise("Error", "the server's challenge is no base64"));
                }
                challenges = challenges.saturating_add(1);
                let answer = if plain { first.clone() } else { STANDARD.encode(password) };
                reply = self.command(&format!("{answer}\r\n")).await?;
                if challenges > 5 {
                    return Err(raise("SMTPException", "the server keeps asking"));
                }
            }
            if matches!(reply.code, 235 | 503) {
                return Ok(());
            }
            refused = Some(raise("SMTPAuthenticationError", "SMTP authentication failed"));
        }
        Err(refused.unwrap_or_else(|| raise("SMTPException", "no way to authenticate")))
    }

    /// Forgets the mail that has been begun; a line that is gone by then shows at the next command.
    async fn reset(&mut self) {
        if let Err(why) = self.command("RSET\r\n").await {
            tracing::debug!("RSET: {}", why.raised);
        }
    }

    async fn refused(&mut self, code: i32, raised: &'static str) -> SmtpError {
        if code == 421 {
            self.line = None;
        } else {
            self.reset().await;
        }
        raise(raised, &format!("SMTP returned {code}"))
    }

    /// `send_message` to all of `to_addrs`: those it has not taken, with what it said of each.
    async fn send(&mut self, features: &Features, req: &mut SmtpReq) -> Result<Vec<(String, u16)>, SmtpError> {
        let recipients: Vec<String> = req.to.iter().chain(&req.cc).chain(&req.bcc).cloned().collect();
        let from = req.from.clone();
        let utf8 = !from.is_ascii() || recipients.iter().any(|one| !one.is_ascii());
        if utf8 && !features.smtputf8 {
            return Err(raise("SMTPNotSupportedError", "SMTP server does not offer SMTPUTF8"));
        }
        let data = message(req).map_err(|why| SmtpError { raised: "ValueError", unanswered: false, why })?.formatted();
        let mut options = if features.size { format!(" size={}", data.len()) } else { String::new() };
        if utf8 {
            options.push_str(" SMTPUTF8 BODY=8BITMIME");
        }
        let code = self.command(&format!("MAIL FROM:<{from}>{options}\r\n")).await?.code;
        if code != 250 {
            return Err(self.refused(code, "SMTPSenderRefused").await);
        }
        let mut refused: Vec<(String, u16)> = Vec::new();
        for recipient in &recipients {
            let code = self.command(&format!("RCPT TO:<{recipient}>\r\n")).await?.code;
            if !matches!(code, 250 | 251) {
                let said = u16::try_from(code).unwrap_or_default();
                match refused.iter_mut().find(|(one, _)| one == recipient) {
                    Some(one) => one.1 = said,
                    None => refused.push((recipient.clone(), said)),
                }
            }
            if code == 421 {
                self.line = None;
                return Err(raise("SMTPRecipientsRefused", "SMTP service unavailable"));
            }
        }
        if refused.len() == recipients.len() {
            self.reset().await;
            return Err(raise("SMTPRecipientsRefused", "SMTP refused all recipients"));
        }
        let code = self.command("DATA\r\n").await?.code;
        if code != 354 {
            return Err(raise("SMTPDataError", &format!("SMTP returned {code}")));
        }
        let mut stuffed = Vec::with_capacity(data.len());
        for line in data.split_inclusive(|byte| *byte == b'\n') {
            if line.starts_with(b".") {
                stuffed.push(b'.');
            }
            stuffed.extend_from_slice(line);
        }
        if !stuffed.ends_with(b"\r\n") {
            stuffed.extend_from_slice(b"\r\n");
        }
        stuffed.extend_from_slice(b".\r\n");
        let lost = |why: SmtpError| SmtpError { unanswered: true, ..why };
        self.write(&stuffed).await.map_err(lost)?;
        let code = self.reply().await.map_err(lost)?.code;
        // an answer that cannot be read is none
        if code < 0 {
            return Err(lost(raise("SMTPDataError", "the answer to the mail could not be read")));
        }
        if code != 250 {
            return Err(self.refused(code, "SMTPDataError").await);
        }
        Ok(refused)
    }

    async fn session(&mut self, req: &mut SmtpReq, budget: Budget) -> Result<Vec<(String, u16)>, SmtpError> {
        let host = req.host.clone();
        self.secure(&host, budget).await?;
        let features = self.hello().await?;
        self.auth(&features, req).await?;
        self.send(&features, req).await
    }
}

fn unreached(why: OutError) -> SmtpError {
    let said = why.to_string();
    let raised = match &why {
        OutError::Timeout(_) => "TimeoutError",
        OutError::Incomplete(_) => "ConnectionResetError",
        OutError::HttpStatus { .. }
        | OutError::Refused(_)
        | OutError::ModelRefused { .. }
        | OutError::Declined(_)
        | OutError::CutShort(_)
        | OutError::HaruError { .. }
        | OutError::Forbidden(_)
        | OutError::TooLarge(_)
        | OutError::Tls(_)
        | OutError::Decode(_)
        | OutError::Network(_) => {
            if said.contains("name lookup failed") {
                "gaierror"
            } else if said.contains("connection refused") {
                "ConnectionRefusedError"
            } else {
                "OSError"
            }
        }
    };
    SmtpError { raised, unanswered: false, why }
}

/// One mail over one line, as `smtplib` sends it with `starttls`, `login` and `send_message`: the addresses it has not taken,
/// in the order they were given.
pub async fn smtp_send(mut req: SmtpReq) -> Result<Vec<(String, u16)>, SmtpError> {
    let budget = Budget::new(req.timeout_s, None).map_err(unreached)?;
    let line = connect::tcp(&req.host, req.port, Guard::Off, budget).await.map_err(unreached)?;
    let mut smtp = Smtp::new(Box::new(line), budget);
    if smtp.reply().await?.code != 220 {
        return Err(raise("SMTPConnectError", "the server did not greet"));
    }
    let sent = smtp.session(&mut req, budget).await;
    // as leaving Python's `with` does, whatever happened; what becomes of the goodbye changes nothing of whether the mail has gone
    if smtp.line.is_some()
        && let Err(why) = smtp.command("QUIT\r\n").await
    {
        tracing::debug!("QUIT: {}", why.raised);
    }
    sent
}
