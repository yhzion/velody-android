use super::{
    OutError, SecretString,
    connect::{self, Guard, Line},
    reader::{Budget, IdleIo, control_line, io_error},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use lettre::{
    Message,
    message::{
        Attachment as MimeAttachment, Mailbox, MultiPart, SinglePart,
        header::{ContentTransferEncoding, ContentType},
    },
};
use std::collections::BTreeMap;
use tokio::io::{AsyncWriteExt, BufReader};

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
    for addr in &req.to {
        builder = builder.to(mailbox(addr)?);
    }
    for addr in &req.cc {
        builder = builder.cc(mailbox(addr)?);
    }
    for addr in &req.bcc {
        builder = builder.bcc(mailbox(addr)?);
    }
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

struct Smtp {
    reader: BufReader<IdleIo<Line>>,
}

struct Reply {
    code: u16,
    lines: Vec<String>,
}
impl Reply {
    fn expect(&self, codes: &[u16]) -> Result<(), OutError> {
        if codes.contains(&self.code) { Ok(()) } else { Err(OutError::Network(format!("SMTP returned {}", self.code))) }
    }
    fn feature(&self, name: &str) -> Option<impl Iterator<Item = &str>> {
        self.lines.iter().find_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            fields.next().filter(|field| field.eq_ignore_ascii_case(name)).map(|_| fields)
        })
    }
}

impl Smtp {
    fn new(line: Line, budget: Budget) -> Self {
        Self { reader: BufReader::new(IdleIo::new(line, budget.idle)) }
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), OutError> {
        let line = self.reader.get_mut();
        line.write_all(bytes).await.map_err(io_error)?;
        line.flush().await.map_err(io_error)
    }

    async fn reply(&mut self) -> Result<Reply, OutError> {
        let bad = || OutError::Network("invalid SMTP reply".into());
        let mut lines = Vec::new();
        let mut prior = None;
        for _ in 0..100 {
            let response = control_line(&mut self.reader, 4096).await?;
            let line = std::str::from_utf8(&response).map_err(|_why| bad())?.trim_end_matches(['\r', '\n']);
            let code = line.get(..3).and_then(|s| s.parse::<u16>().ok()).ok_or_else(bad)?;
            if !(200..=599).contains(&code) || prior.is_some_and(|n| n != code) {
                return Err(bad());
            }
            prior = Some(code);
            if let Some(text) = line.get(4..) {
                lines.push(text.to_owned());
            }
            match line.as_bytes().get(3) {
                None | Some(b' ') => return Ok(Reply { code, lines }),
                Some(b'-') => (),
                _ => return Err(bad()),
            }
        }
        Err(bad())
    }

    async fn command(&mut self, command: &str) -> Result<Reply, OutError> {
        self.write(command.as_bytes()).await?;
        self.reply().await
    }

    async fn auth(&mut self, ehlo: &Reply, req: &SmtpReq) -> Result<(), OutError> {
        let error = || OutError::Network("SMTP authentication failed".into());
        let methods = ehlo.feature("AUTH").ok_or_else(error)?.collect::<Vec<_>>();
        let user = req.user.expose_secret();
        let password = req.password.expose_secret();
        if methods.iter().any(|method| method.eq_ignore_ascii_case("PLAIN")) {
            let credentials = STANDARD.encode(format!("\0{user}\0{password}"));
            let mut reply = self.command(&format!("AUTH PLAIN {credentials}\r\n")).await?;
            if reply.code == 334 {
                reply = self.command(&format!("{credentials}\r\n")).await?;
            }
            if matches!(reply.code, 235 | 503) {
                return Ok(());
            }
        }
        if methods.iter().any(|method| method.eq_ignore_ascii_case("LOGIN")) {
            let reply = self.command(&format!("AUTH LOGIN {}\r\n", STANDARD.encode(user))).await?;
            if matches!(reply.code, 235 | 503) {
                return Ok(());
            }
            if reply.code == 334 && matches!(self.command(&format!("{}\r\n", STANDARD.encode(password))).await?.code, 235 | 503) {
                return Ok(());
            }
        }
        Err(error())
    }

    async fn data(&mut self, body: &[u8]) -> Result<(), OutError> {
        self.command("DATA\r\n").await?.expect(&[354])?;
        let mut stuffed = Vec::with_capacity(body.len());
        for line in body.split_inclusive(|byte| *byte == b'\n') {
            if line.starts_with(b".") {
                stuffed.push(b'.');
            }
            stuffed.extend_from_slice(line);
        }
        if !stuffed.ends_with(b"\r\n") {
            stuffed.extend_from_slice(b"\r\n");
        }
        stuffed.extend_from_slice(b".\r\n");
        self.write(&stuffed).await?;
        self.reply().await?.expect(&[250])
    }
}

pub async fn smtp_send(mut req: SmtpReq) -> Result<BTreeMap<String, u16>, OutError> {
    if req.user.expose_secret().contains('\0') || req.password.expose_secret().contains('\0') {
        return Err(invalid());
    }
    let mail = message(&mut req)?;
    let budget = Budget::new(req.timeout_s, None)?;
    let line = connect::tcp(&req.host, req.port, Guard::Off, budget).await?;
    let mut smtp = Smtp::new(Box::new(line), budget);
    smtp.reply().await?.expect(&[220])?;
    let ehlo = smtp.command("EHLO [127.0.0.1]\r\n").await?;
    ehlo.expect(&[250])?;
    if ehlo.feature("STARTTLS").is_none() {
        return Err(OutError::Tls("SMTP server does not offer STARTTLS".into()));
    }
    smtp.command("STARTTLS\r\n").await?.expect(&[220])?;
    if !smtp.reader.buffer().is_empty() {
        return Err(OutError::Tls("unexpected bytes before STARTTLS".into()));
    }
    let line = connect::tls(smtp.reader.into_inner().into_inner(), &req.host, budget).await?;
    let mut smtp = Smtp::new(line, budget);
    let ehlo = smtp.command("EHLO [127.0.0.1]\r\n").await?;
    ehlo.expect(&[250])?;
    smtp.auth(&ehlo, &req).await?;
    let envelope = mail.envelope();
    let from = envelope.from().ok_or_else(invalid)?;
    let utf8 = !from.to_string().is_ascii() || envelope.to().iter().any(|addr| !addr.to_string().is_ascii());
    if utf8 && ehlo.feature("SMTPUTF8").is_none() {
        return Err(OutError::Network("SMTP server does not offer SMTPUTF8".into()));
    }
    let options = if utf8 { " SMTPUTF8 BODY=8BITMIME" } else { "" };
    smtp.command(&format!("MAIL FROM:<{from}>{options}\r\n")).await?.expect(&[250])?;
    let mut refused = BTreeMap::new();
    let mut accepted = false;
    for recipient in envelope.to() {
        let code = smtp.command(&format!("RCPT TO:<{recipient}>\r\n")).await?.code;
        if matches!(code, 250 | 251) {
            accepted = true;
        } else if code == 421 {
            return Err(OutError::Network("SMTP service unavailable".into()));
        } else {
            refused.insert(recipient.to_string(), code);
        }
    }
    if !accepted {
        return Err(OutError::Network("SMTP refused all recipients".into()));
    }
    smtp.data(&mail.formatted()).await?;
    smtp.command("QUIT\r\n").await?.expect(&[221])?;
    Ok(refused)
}
