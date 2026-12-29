//! Python's `re` for `str`, translated to `fancy-regex` by a small parser.
//! The parser emits a Rust pattern with the same meaning: Python's Unicode
//! classes, `$` before a final newline, word boundaries, and the four
//! IGNORECASE folds Rust misses (only `i` needs them; `k` and `s` Rust folds).

use std::fmt;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Flags {
    pub ignorecase: bool,
    pub multiline: bool,
    pub dotall: bool,
    pub verbose: bool,
    pub ascii: bool,
}

impl Flags {
    pub const EMPTY: Flags = Flags { ignorecase: false, multiline: false, dotall: false, verbose: false, ascii: false };
    pub const IGNORECASE: Flags = Flags { ignorecase: true, ..Flags::EMPTY };
    pub const MULTILINE: Flags = Flags { multiline: true, ..Flags::EMPTY };
    pub const DOTALL: Flags = Flags { dotall: true, ..Flags::EMPTY };
    pub const VERBOSE: Flags = Flags { verbose: true, ..Flags::EMPTY };
    pub const ASCII: Flags = Flags { ascii: true, ..Flags::EMPTY };

    pub fn from_letters(letters: &str) -> Result<Flags, ReError> {
        let mut f = Flags::EMPTY;
        for c in letters.chars() {
            match c {
                'I' => f.ignorecase = true,
                'M' => f.multiline = true,
                'S' => f.dotall = true,
                'X' => f.verbose = true,
                'A' => f.ascii = true,
                'U' => f.ascii = false,
                _ => return Err(ReError::new(0, format!("unknown flag {c:?}"))),
            }
        }
        Ok(f)
    }
}

#[derive(Clone, Debug)]
pub struct ReError {
    pub pos: usize,
    pub msg: String,
}

impl ReError {
    fn new(pos: usize, msg: impl Into<String>) -> Self {
        Self { pos, msg: msg.into() }
    }
}

impl fmt::Display for ReError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pattern error at {}: {}", self.pos, self.msg)
    }
}
impl std::error::Error for ReError {}

/// One match. `span`, `start` and `end` count characters as Python does, `byte_span` bytes.
#[derive(Debug, Clone)]
pub struct Match<'t> {
    text: &'t str,
    byte_spans: Vec<Option<(usize, usize)>>,
}

impl<'t> Match<'t> {
    pub fn span(&self, group: usize) -> Option<(usize, usize)> {
        let count = |to: usize| self.text[..to].chars().count();
        self.byte_span(group).map(|(s, e)| (count(s), count(e)))
    }
    pub fn byte_span(&self, group: usize) -> Option<(usize, usize)> {
        self.byte_spans.get(group).copied().flatten()
    }
    pub fn group(&self, group: usize) -> Option<&'t str> {
        self.byte_spans.get(group).copied().flatten().map(|(s, e)| self.text.get(s..e).unwrap_or(""))
    }
    pub fn start(&self, group: usize) -> i64 {
        self.span(group).map(|(s, _)| s as i64).unwrap_or(-1)
    }
    pub fn end(&self, group: usize) -> i64 {
        self.span(group).map(|(_, e)| e as i64).unwrap_or(-1)
    }
    pub fn groups(&self) -> usize {
        self.byte_spans.len().saturating_sub(1)
    }
}

#[derive(Debug)]
pub struct Re {
    inner: fancy_regex::Regex,
    full: std::sync::OnceLock<Result<fancy_regex::Regex, ReError>>,
    pub groups: usize,
    pub group_names: Vec<Option<String>>,
}

/// Python never gives up on a text, so there is no limit here either.
fn built(pattern: &str) -> Result<fancy_regex::Regex, fancy_regex::Error> {
    fancy_regex::RegexBuilder::new(pattern).backtrack_limit(usize::MAX).build()
}

impl Re {
    pub fn new(pattern: &str, flags: Flags) -> Result<Self, ReError> {
        let parser = Parser::new(pattern, flags);
        let (translated, groups, names) = parser.parse()?;
        let inner =
            built(&translated).map_err(|e| ReError::new(0, format!("translated pattern rejected: {e} (translated: {translated:?})")))?;
        Ok(Self { inner, full: std::sync::OnceLock::new(), groups, group_names: names })
    }

    fn make_match<'t>(&self, text: &'t str, caps: fancy_regex::Captures<'t, str>) -> Match<'t> {
        let mut byte_spans = Vec::with_capacity(self.groups + 1);
        for i in 0..=self.groups {
            byte_spans.push(caps.get(i).map(|m| (m.start(), m.end())));
        }
        Match { text, byte_spans }
    }

    fn captures_at<'t>(&self, text: &'t str, at: usize) -> Result<Option<Match<'t>>, ReError> {
        let caps = self.inner.captures_from_pos(text, at).map_err(|e| ReError::new(at, e.to_string()))?;
        Ok(caps.map(|c| self.make_match(text, c)))
    }

    pub fn search<'a>(&self, text: &'a str) -> Result<Option<Match<'a>>, ReError> {
        self.captures_at(text, 0)
    }
    pub fn match_<'a>(&self, text: &'a str) -> Result<Option<Match<'a>>, ReError> {
        let Some(m) = self.captures_at(text, 0)? else { return Ok(None) };
        Ok(if m.byte_span(0).is_some_and(|(s, _)| s == 0) { Some(m) } else { None })
    }
    pub fn search_at<'a>(&self, text: &'a str, at: usize) -> Result<Option<Match<'a>>, ReError> {
        self.captures_at(text, at)
    }
    pub fn fullmatch<'a>(&self, text: &'a str) -> Result<Option<Match<'a>>, ReError> {
        // The engine must be free to extend lazy parts to reach the end, so
        // anchor the whole translated pattern instead of checking the first
        // match's span.
        let wrapped =
            self.full.get_or_init(|| built(&format!(r"\A(?:{})\z", self.inner.as_str())).map_err(|e| ReError::new(0, e.to_string())));
        let re = wrapped.as_ref().map_err(|e| ReError::new(e.pos, e.msg.clone()))?;
        Ok(re.captures(text).map_err(|e| ReError::new(0, e.to_string()))?.map(|c| self.make_match(text, c)))
    }

    /// After an empty match it goes on one character later. Python first looks for a match that is not
    /// empty at the same place; no pattern of the backend can tell the two apart.
    pub fn finditer<'a>(&self, text: &'a str) -> Result<Vec<Match<'a>>, ReError> {
        let mut out = Vec::new();
        let mut pos = 0usize;
        while pos <= text.len() {
            let Some(m) = self.captures_at(text, pos)? else { break };
            let (s, e) = m.byte_span(0).unwrap_or((pos, pos));
            out.push(m);
            if s == e {
                if e >= text.len() {
                    break;
                }
                pos = next_boundary(text, e);
            } else {
                pos = e;
            }
        }
        Ok(out)
    }

    pub fn split(&self, text: &str) -> Result<Vec<Option<String>>, ReError> {
        let mut out = Vec::new();
        let mut last = 0usize;
        for m in self.finditer(text)? {
            let (s, e) = m.byte_span(0).unwrap_or((last, last));
            out.push(Some(text.get(last..s).unwrap_or("").to_owned()));
            for g in 1..=self.groups {
                out.push(m.group(g).map(str::to_owned));
            }
            last = e;
        }
        out.push(Some(text.get(last..).unwrap_or("").to_owned()));
        Ok(out)
    }

    pub fn sub(&self, repl: &str, text: &str) -> Result<String, ReError> {
        self.sub_with(text, |m: &Match<'_>, _| self.expand_repl(repl, m))
    }

    pub fn sub_with<F: Fn(&Match<'_>, &str) -> Result<String, ReError>>(&self, text: &str, f: F) -> Result<String, ReError> {
        let mut out = String::new();
        let mut last = 0usize;
        let mut pos = 0usize;
        while pos <= text.len() {
            let Some(m) = self.captures_at(text, pos)? else { break };
            let (s, e) = m.byte_span(0).unwrap_or((pos, pos));
            out.push_str(text.get(last..s).unwrap_or(""));
            out.push_str(&f(&m, text)?);
            if s == e {
                if e >= text.len() {
                    last = e;
                    break;
                }
                let next = next_boundary(text, e);
                out.push_str(text.get(e..next).unwrap_or(""));
                last = next;
                pos = next;
            } else {
                last = e;
                pos = e;
            }
        }
        out.push_str(text.get(last..).unwrap_or(""));
        Ok(out)
    }

    fn expand_repl(&self, repl: &str, m: &Match<'_>) -> Result<String, ReError> {
        let cs: Vec<char> = repl.chars().collect();
        let mut out = String::new();
        let mut i = 0usize;
        while i < cs.len() {
            let c = cs[i];
            if c != '\\' || i + 1 >= cs.len() {
                out.push(c);
                i += 1;
                continue;
            }
            let n = cs[i + 1];
            if n == '\\' {
                out.push('\\');
                i += 2;
            } else if n == 'g' && i + 2 < cs.len() && cs[i + 2] == '<' {
                let Some(end) = cs[i + 3..].iter().position(|&x| x == '>') else {
                    return Err(ReError::new(i, "unterminated \\g<"));
                };
                let name: String = cs[i + 3..i + 3 + end].iter().collect();
                let idx = if let Ok(k) = name.parse::<usize>() {
                    if k > self.groups {
                        return Err(ReError::new(i, "unknown group"));
                    }
                    k
                } else {
                    match self.group_names.iter().position(|g| g.as_deref() == Some(name.as_str())) {
                        Some(p) => p,
                        None => return Err(ReError::new(i, "unknown group name")),
                    }
                };
                if let Some(g) = m.group(idx) {
                    out.push_str(g);
                }
                i += 3 + end + 1;
            } else if n.is_ascii_digit() {
                // Python: \10 is group 10 if it exists, else group 1 then '0'.
                let mut j = i + 1;
                let mut num = 0usize;
                while j < cs.len() && cs[j].is_ascii_digit() {
                    num = num.saturating_mul(10).saturating_add(cs[j] as usize - '0' as usize);
                    j += 1;
                }
                if num > 0 && num <= self.groups {
                    if let Some(g) = m.group(num) {
                        out.push_str(g);
                    }
                    i = j;
                } else if cs[i + 1] != '0' && (cs[i + 1] as usize - '0' as usize) <= self.groups {
                    let first = cs[i + 1] as usize - '0' as usize;
                    if let Some(g) = m.group(first) {
                        out.push_str(g);
                    }
                    i += 2;
                } else {
                    return Err(ReError::new(i, "unknown group in replacement"));
                }
            } else {
                out.push(n);
                i += 2;
            }
        }
        Ok(out)
    }
}

fn next_boundary(text: &str, byte: usize) -> usize {
    text.get(byte..).and_then(|rest| rest.chars().next()).map_or(byte, |c| byte + c.len_utf8())
}

struct Frame {
    bare: usize,
}

struct Parser<'a> {
    #[allow(dead_code, reason = "parser field kept for diagnostics and future pattern kinds")]
    pattern: &'a str,
    cs: Vec<char>,
    pos: usize,
    flags: Flags,
    out: String,
    groups: usize,
    names: Vec<Option<String>>,
    frames: Vec<Frame>,
    look_depth: usize,
}

fn flag_spec(flags: Flags) -> String {
    let mut en = String::new();
    let mut dis = String::new();
    for (on, ch) in [(flags.ignorecase, 'i'), (flags.multiline, 'm'), (flags.dotall, 's'), (flags.verbose, 'x')] {
        if on {
            en.push(ch);
        } else {
            dis.push(ch);
        }
    }
    if dis.is_empty() { format!("(?{en}:") } else { format!("(?{en}-{dis}:") }
}

impl<'a> Parser<'a> {
    fn new(pattern: &'a str, flags: Flags) -> Self {
        Self {
            pattern,
            cs: pattern.chars().collect(),
            pos: 0,
            flags,
            out: String::with_capacity(pattern.len() + 16),
            groups: 0,
            names: Vec::new(),
            frames: vec![Frame { bare: 0 }],
            look_depth: 0,
        }
    }
    fn err<T>(&self, msg: impl Into<String>) -> Result<T, ReError> {
        Err(ReError::new(self.pos, msg.into()))
    }
    fn peek(&self) -> Option<char> {
        self.cs.get(self.pos).copied()
    }
    fn peek_at(&self, off: usize) -> Option<char> {
        self.cs.get(self.pos + off).copied()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }
    fn eat(&mut self, c: char) -> bool {
        if self.peek() == Some(c) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn parse(mut self) -> Result<(String, usize, Vec<Option<String>>), ReError> {
        self.frames.push(Frame { bare: 0 });
        if self.flags != Flags::EMPTY {
            self.out.push_str(&flag_spec(self.flags));
            if let Some(fr) = self.frames.last_mut() {
                fr.bare += 1;
            }
        }
        self.parse_alt(false)?;
        if self.pos < self.cs.len() {
            return self.err("unmatched )");
        }
        self.close_frame();
        Ok((self.out, self.groups, self.names))
    }

    fn parse_alt(&mut self, _in_group: bool) -> Result<(), ReError> {
        loop {
            self.parse_branch()?;
            if self.eat('|') {
                self.out.push('|');
                continue;
            }
            break;
        }
        Ok(())
    }

    fn skip_verbose(&mut self) {
        if !self.flags.verbose {
            return;
        }
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.pos += 1;
                }
                Some('#') => {
                    while let Some(c) = self.peek() {
                        if c == '\n' {
                            break;
                        }
                        self.pos += 1;
                    }
                }
                _ => break,
            }
        }
    }

    fn parse_branch(&mut self) -> Result<(), ReError> {
        loop {
            self.skip_verbose();
            match self.peek() {
                None | Some('|') | Some(')') => break,
                _ => self.parse_atom()?,
            }
        }
        Ok(())
    }

    fn parse_atom(&mut self) -> Result<(), ReError> {
        let start = self.pos;
        let c = match self.bump() {
            Some(c) => c,
            None => return self.err("unexpected end"),
        };
        match c {
            '(' => self.parse_group(start)?,
            '[' => self.parse_class(start)?,
            '.' => self.out.push('.'),
            '^' => self.out.push('^'),
            '$' => {
                if self.flags.multiline {
                    self.out.push('$');
                } else {
                    self.out.push_str(r"(?=\n?\z)");
                }
            }
            '\\' => self.parse_escape(false, start)?,
            '*' | '+' | '?' => return self.err("nothing to repeat"),
            _ => self.emit_literal(c),
        }
        self.parse_quantifier()?;
        Ok(())
    }

    fn emit_literal(&mut self, c: char) {
        if self.flags.ignorecase && !self.flags.ascii {
            match c {
                'i' | 'I' => {
                    self.out.push_str(r"[iI\u{0130}\u{0131}]");
                    return;
                }
                'k' | 'K' => {
                    self.out.push_str(r"[kK\u{212A}]");
                    return;
                }
                's' | 'S' => {
                    self.out.push_str(r"[sS\u{017F}]");
                    return;
                }
                _ => {}
            }
        }
        if "\\. +*?()|[]{}^$".contains(c) {
            self.out.push('\\');
        }
        self.out.push(c);
    }

    fn parse_quantifier(&mut self) -> Result<(), ReError> {
        let (min, max, text) = match self.peek() {
            Some('*') => {
                self.pos += 1;
                (0usize, None, "*".to_owned())
            }
            Some('+') => {
                self.pos += 1;
                (1usize, None, "+".to_owned())
            }
            Some('?') => {
                self.pos += 1;
                (0usize, Some(1usize), "?".to_owned())
            }
            Some('{') => {
                let Some((min, max)) = self.try_braces()? else { return Ok(()) };
                if max.is_some_and(|mx| mx < min) {
                    return self.err("min repeat greater than max repeat");
                }
                (min, max, format!("{{{min},{}}}", max.map_or(String::new(), |v| v.to_string())))
            }
            _ => return Ok(()),
        };
        let _ = (min, max);
        match self.peek() {
            Some('?') => {
                self.pos += 1;
                self.out.push_str(&format!("{text}?"));
            }
            Some('+') => {
                self.pos += 1;
                self.out.push_str(&format!("{text}+"));
            }
            _ => self.out.push_str(&text),
        }
        Ok(())
    }

    fn try_braces(&mut self) -> Result<Option<(usize, Option<usize>)>, ReError> {
        // Peek ahead: {m} {m,} {,n} {m,n}; anything else is a literal '{'.
        let mut j = self.pos + 1;
        let mut lo = String::new();
        while self.cs.get(j).is_some_and(|c| c.is_ascii_digit()) {
            lo.push(self.cs[j]);
            j += 1;
        }
        if self.cs.get(j) == Some(&'}') && !lo.is_empty() {
            let v: usize = lo.parse().map_err(|_error| ReError::new(self.pos, "repeat too large"))?;
            self.pos = j + 1;
            return Ok(Some((v, Some(v))));
        }
        if self.cs.get(j) == Some(&',') {
            j += 1;
            let mut hi = String::new();
            while self.cs.get(j).is_some_and(|c| c.is_ascii_digit()) {
                hi.push(self.cs[j]);
                j += 1;
            }
            if self.cs.get(j) == Some(&'}') {
                let mn: usize = if lo.is_empty() { 0 } else { lo.parse().map_err(|_error| ReError::new(self.pos, "repeat too large"))? };
                let mx = if hi.is_empty() { None } else { Some(hi.parse().map_err(|_error| ReError::new(self.pos, "repeat too large"))?) };
                self.pos = j + 1;
                return Ok(Some((mn, mx)));
            }
        }
        Ok(None)
    }

    fn word_class(&self) -> &'static str {
        if self.flags.ascii { r"[A-Za-z0-9_]" } else { r"[\p{L}\p{N}_]" }
    }

    fn parse_group(&mut self, start: usize) -> Result<(), ReError> {
        // Plain capture.
        if self.peek() != Some('?') {
            self.groups += 1;
            self.names.push(None);
            self.out.push('(');
            self.frames.push(Frame { bare: 0 });
            self.parse_alt(true)?;
            if !self.eat(')') {
                return self.err("unterminated group");
            }
            self.close_frame();
            self.out.push(')');
            return Ok(());
        }
        self.pos += 1; // '?'
        match self.peek() {
            Some(':') => {
                self.pos += 1;
                self.out.push_str("(?:");
                self.body(start)?;
            }
            Some('>') => {
                self.pos += 1;
                self.out.push_str("(?>");
                self.body(start)?;
            }
            Some('=') => {
                self.pos += 1;
                self.lookaround(start, "(?=")?;
            }
            Some('!') => {
                self.pos += 1;
                self.lookaround(start, "(?!")?;
            }
            Some('<') => {
                self.pos += 1;
                match self.peek() {
                    Some('=') => {
                        self.pos += 1;
                        self.lookaround(start, "(?<=")?;
                    }
                    Some('!') => {
                        self.pos += 1;
                        self.lookaround(start, "(?<!")?;
                    }
                    _ => return self.err("bad group extension"),
                }
            }
            Some('P') => {
                self.pos += 1;
                match self.peek() {
                    Some('<') => {
                        self.pos += 1;
                        let mut name = String::new();
                        while let Some(c) = self.peek() {
                            if c == '>' {
                                self.pos += 1;
                                break;
                            }
                            name.push(c);
                            self.pos += 1;
                        }
                        if name.is_empty()
                            || !name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
                            || !name.chars().all(|c| c.is_alphanumeric() || c == '_')
                        {
                            return self.err("bad group name");
                        }
                        if self.names.iter().any(|g| g.as_deref() == Some(name.as_str())) {
                            return self.err("redefinition of group name");
                        }
                        self.groups += 1;
                        self.names.push(Some(name));
                        self.out.push('(');
                        self.body(start)?;
                    }
                    Some('=') => {
                        self.pos += 1;
                        let mut name = String::new();
                        while let Some(c) = self.peek() {
                            if c == ')' {
                                self.pos += 1;
                                break;
                            }
                            name.push(c);
                            self.pos += 1;
                        }
                        let idx = self
                            .names
                            .iter()
                            .position(|g| g.as_deref() == Some(name.as_str()))
                            .ok_or_else(|| ReError::new(start, "unknown group name in back reference"))?;
                        self.out.push_str(&format!(r"\{}", idx + 1));
                    }
                    _ => return self.err("bad (?P"),
                }
            }
            Some('#') => {
                self.pos += 1;
                while let Some(c) = self.peek() {
                    self.pos += 1;
                    if c == ')' {
                        break;
                    }
                }
            }
            Some(c) if c.is_alphabetic() || c == '-' => {
                let (new_flags, scoped) = self.parse_flag_spec(start)?;
                if !scoped {
                    self.flags = new_flags;
                    self.out.push_str(&flag_spec(new_flags));
                    if let Some(fr) = self.frames.last_mut() {
                        fr.bare += 1;
                    }
                } else {
                    let saved = self.flags;
                    self.flags = new_flags;
                    self.out.push_str(&flag_spec(new_flags));
                    self.body(start)?;
                    self.flags = saved;
                }
            }
            _ => return self.err("bad group extension"),
        }
        Ok(())
    }

    fn body(&mut self, _start: usize) -> Result<(), ReError> {
        self.frames.push(Frame { bare: 0 });
        self.parse_alt(true)?;
        if !self.eat(')') {
            return self.err("unterminated group");
        }
        self.close_frame();
        self.out.push(')');
        Ok(())
    }

    fn lookaround(&mut self, _start: usize, prefix: &str) -> Result<(), ReError> {
        self.out.push_str(prefix);
        self.look_depth += 1;
        self.frames.push(Frame { bare: 0 });
        let result = self.parse_alt(true);
        self.look_depth -= 1;
        if !self.eat(')') {
            return self.err("unterminated group");
        }
        self.close_frame();
        self.out.push(')');
        result
    }

    fn close_frame(&mut self) {
        if let Some(fr) = self.frames.pop() {
            for _ in 0..fr.bare {
                self.out.push(')');
            }
        }
    }

    /// Returns (new flags, scoped) after consuming up to `:` or `)`.
    fn parse_flag_spec(&mut self, start: usize) -> Result<(Flags, bool), ReError> {
        let mut set = Flags::EMPTY;
        let mut mentioned: u8 = 0;
        let mut negate = false;
        loop {
            match self.peek() {
                Some(':') => {
                    self.pos += 1;
                    let mut f = self.flags;
                    if mentioned & 1 != 0 {
                        f.ignorecase = set.ignorecase;
                    }
                    if mentioned & 2 != 0 {
                        f.multiline = set.multiline;
                    }
                    if mentioned & 4 != 0 {
                        f.dotall = set.dotall;
                    }
                    if mentioned & 8 != 0 {
                        f.verbose = set.verbose;
                    }
                    if mentioned & 16 != 0 {
                        f.ascii = set.ascii;
                    }
                    return Ok((f, true));
                }
                Some('-') => {
                    if negate {
                        return self.err("bad flag spec");
                    }
                    negate = true;
                    self.pos += 1;
                }
                Some(')') => {
                    self.pos += 1;
                    let mut f = self.flags;
                    if mentioned & 1 != 0 {
                        f.ignorecase = set.ignorecase;
                    }
                    if mentioned & 2 != 0 {
                        f.multiline = set.multiline;
                    }
                    if mentioned & 4 != 0 {
                        f.dotall = set.dotall;
                    }
                    if mentioned & 8 != 0 {
                        f.verbose = set.verbose;
                    }
                    if mentioned & 16 != 0 {
                        f.ascii = set.ascii;
                    }
                    return Ok((f, false));
                }
                Some(c) => {
                    self.pos += 1;
                    let on = !negate;
                    match c {
                        'i' => {
                            mentioned |= 1;
                            set.ignorecase = on;
                        }
                        'm' => {
                            mentioned |= 2;
                            set.multiline = on;
                        }
                        's' => {
                            mentioned |= 4;
                            set.dotall = on;
                        }
                        'x' => {
                            mentioned |= 8;
                            set.verbose = on;
                        }
                        'a' | 'u' => {
                            mentioned |= 16;
                            set.ascii = if c == 'a' { on } else { !on };
                        }
                        _ => return Err(ReError::new(start, format!("unknown flag {c:?}"))),
                    }
                }
                None => return self.err("unterminated flag spec"),
            }
        }
    }

    fn hex_char(&mut self, digits: usize, start: usize) -> Result<char, ReError> {
        let mut v: u32 = 0;
        for _ in 0..digits {
            let Some(c) = self.bump() else {
                return self.err("bad hex escape");
            };
            v = v.saturating_mul(16).saturating_add(c.to_digit(16).ok_or_else(|| ReError::new(start, "bad hex digit"))?);
        }
        char::from_u32(v).ok_or_else(|| ReError::new(start, "bad unicode escape"))
    }

    fn category(&self, kind: char, negated: bool) -> String {
        // Positive fragments are emitted bare (outside or inside a class);
        // negated ones become a nested negated class, valid in both places.
        let (pos, neg): (&str, &str) = if self.flags.ascii {
            match kind {
                'd' => ("0-9", "[^0-9]"),
                's' => (r"\t\n\f\r \x0b", r"[^\t\n\f\r \x0b]"),
                'w' => ("A-Za-z0-9_", "[^A-Za-z0-9_]"),
                _ => ("", ""),
            }
        } else {
            match kind {
                'd' => (r"\p{Nd}", r"[^\p{Nd}]"),
                's' => (r"\s\x1c-\x1f", r"[^\s\x1c-\x1f]"),
                'w' => (r"\p{L}\p{N}_", r"[^\p{L}\p{N}_]"),
                _ => ("", ""),
            }
        };
        if negated { neg.to_owned() } else { pos.to_owned() }
    }

    fn parse_escape(&mut self, in_class: bool, start: usize) -> Result<(), ReError> {
        let Some(c) = self.bump() else {
            return self.err("trailing backslash");
        };
        match c {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => {
                let lower = c.to_ascii_lowercase();
                let frag = self.category(lower, c.is_ascii_uppercase());
                // Inside a class a positive fragment is bare; outside, a
                // bare fragment that is not a class needs brackets.
                let text = if in_class || c.is_ascii_uppercase() { frag } else { format!("[{frag}]") };
                if !in_class && self.look_depth > 0 && self.flags.ignorecase && !self.flags.ascii {
                    self.out.push_str(&format!("(?-i:{text})"));
                } else {
                    self.out.push_str(&text);
                }
            }
            'b' if !in_class => {
                let wc = self.word_class();
                let alt = format!(r"(?:(?<!{wc})(?={wc})|(?<={wc})(?!{wc}))");
                // fancy-regex misjudges `\p{...}` lookarounds under `(?i)`.
                if self.flags.ignorecase {
                    self.out.push_str(&format!("(?-i:{alt})"));
                } else {
                    self.out.push_str(&alt);
                }
            }
            'B' if !in_class => {
                let wc = self.word_class();
                let alt = format!(r"(?:(?<={wc})(?={wc})|(?<!{wc})(?!{wc}))");
                if self.flags.ignorecase {
                    self.out.push_str(&format!("(?-i:{alt})"));
                } else {
                    self.out.push_str(&alt);
                }
            }
            'b' => {
                self.out.push_str(r"\x08");
            }
            'A' => self.out.push_str(r"\A"),
            'z' | 'Z' => self.out.push_str(r"\z"),
            'n' => self.out.push_str(r"\n"),
            't' => self.out.push_str(r"\t"),
            'r' => self.out.push_str(r"\r"),
            'f' => self.out.push_str(r"\f"),
            'v' => self.out.push_str(r"\v"),
            'a' => self.out.push_str(r"\a"),
            'x' => {
                let ch = self.hex_char(2, start)?;
                self.out.push_str(&format!("\\u{{{:x}}}", ch as u32));
            }
            'u' => {
                let ch = self.hex_char(4, start)?;
                self.out.push_str(&format!("\\u{{{:x}}}", ch as u32));
            }
            'U' => {
                let ch = self.hex_char(8, start)?;
                self.out.push_str(&format!("\\u{{{:x}}}", ch as u32));
            }
            'N' => return self.err(r"\N{...} not supported"),
            '0' => {
                // Python: three-digit octal, or NUL for a bare `\0`.
                if self.peek().is_some_and(|x| ('0'..='7').contains(&x)) && self.peek_at(1).is_some_and(|x| ('0'..='7').contains(&x)) {
                    let mut v: u32 = 0;
                    for _ in 0..3 {
                        v = v * 8 + (self.bump().unwrap_or('0') as u32 - '0' as u32);
                    }
                    let ch = char::from_u32(v).ok_or_else(|| ReError::new(start, "bad octal escape"))?;
                    self.out.push_str(&format!("\\u{{{:x}}}", ch as u32));
                } else {
                    self.out.push_str(r"\u{0}");
                }
            }
            '1'..='9' => {
                // Python: three-digit sequences are octal first.
                let mut digits = String::new();
                digits.push(c);
                while let Some(d) = self.peek().filter(|x| x.is_ascii_digit()) {
                    digits.push(d);
                    self.pos += 1;
                }
                if digits.len() == 3 && (b'1'..=b'7').contains(&digits.as_bytes()[0]) {
                    let mut v: u32 = 0;
                    for b in digits.bytes() {
                        v = v * 8 + (b as u32 - '0' as u32);
                    }
                    let ch = char::from_u32(v).ok_or_else(|| ReError::new(start, "bad octal escape"))?;
                    self.out.push_str(&format!("\\u{{{:x}}}", ch as u32));
                    return Ok(());
                }
                let mut chosen = 0usize;
                let mut rest = digits.as_str();
                while !rest.is_empty() {
                    if let Ok(n) = rest.parse::<usize>()
                        && n >= 1
                        && n <= self.groups
                    {
                        chosen = n;
                        break;
                    }
                    rest = &rest[..rest.len() - 1];
                }
                if chosen == 0 {
                    return self.err("invalid group reference");
                }
                self.out.push_str(&format!(r"\{chosen}"));
                let suffix = &digits[rest.len()..];
                for ch in suffix.chars() {
                    self.emit_literal(ch);
                }
            }
            _ if c.is_ascii_punctuation() => {
                self.out.push('\\');
                self.out.push(c);
            }
            _ if !c.is_ascii() => self.out.push(c),
            _ => return self.err(format!("bad escape \\{c}")),
        }
        Ok(())
    }

    fn parse_class(&mut self, _start: usize) -> Result<(), ReError> {
        let negated = self.eat('^');
        let mut first = true;
        let mut items: Vec<String> = Vec::new();
        let mut has_cat = false;
        loop {
            match self.peek() {
                None => return self.err("unterminated character set"),
                Some(']') if !first => {
                    self.pos += 1;
                    break;
                }
                _ => {}
            }
            first = false;
            // Parse one item.
            let item = self.parse_class_item()?;
            match item {
                ClassItem::Cat(frag) => {
                    has_cat = true;
                    items.push(frag);
                }
                ClassItem::Char(c) => {
                    // Range? '-' not followed by ']'
                    if self.peek() == Some('-') && self.peek_at(1).is_some_and(|x| x != ']') {
                        self.pos += 1; // '-'
                        match self.parse_class_item()? {
                            ClassItem::Char(hi) => {
                                if (c as u32) > (hi as u32) {
                                    return self.err("bad character range");
                                }
                                items.push(format!("{}-{}", class_escape(c), class_escape(hi)));
                                if !negated && self.flags.ignorecase && !self.flags.ascii {
                                    // Python's IGNORECASE extends ASCII letter
                                    // ranges to their Unicode fold partners.
                                    let in_range = |ch: char| (c as u32) <= (ch as u32) && (ch as u32) <= (hi as u32);
                                    if in_range('i') || in_range('I') {
                                        items.push(r"\u{0130}\u{0131}".to_owned());
                                    }
                                    if in_range('k') || in_range('K') {
                                        items.push(r"\u{212A}".to_owned());
                                    }
                                    if in_range('s') || in_range('S') {
                                        items.push(r"\u{017F}".to_owned());
                                    }
                                }
                            }
                            ClassItem::Cat(_) => return self.err("bad character range"),
                        }
                    } else {
                        items.push(class_char_fragment(c, self.flags, !negated));
                    }
                }
            }
        }
        let wrap = has_cat && self.look_depth > 0 && self.flags.ignorecase && !self.flags.ascii;
        if wrap {
            self.out.push_str("(?-i:");
        }
        self.out.push('[');
        if negated {
            self.out.push('^');
        }
        for it in items {
            self.out.push_str(&it);
        }
        self.out.push(']');
        if wrap {
            self.out.push(')');
        }
        Ok(())
    }

    fn parse_class_item(&mut self) -> Result<ClassItem, ReError> {
        let start = self.pos;
        let Some(c) = self.bump() else {
            return self.err("unterminated character set");
        };
        if c != '\\' {
            return Ok(ClassItem::Char(c));
        }
        let Some(e) = self.bump() else {
            return self.err("trailing backslash in class");
        };
        match e {
            'd' | 'D' | 's' | 'S' | 'w' | 'W' => Ok(ClassItem::Cat(self.category(e.to_ascii_lowercase(), e.is_ascii_uppercase()))),
            'n' => Ok(ClassItem::Char('\n')),
            't' => Ok(ClassItem::Char('\t')),
            'r' => Ok(ClassItem::Char('\r')),
            'f' => Ok(ClassItem::Char('\x0c')),
            'v' => Ok(ClassItem::Char('\x0b')),
            'a' => Ok(ClassItem::Char('\x07')),
            'b' => Ok(ClassItem::Char('\x08')),
            'x' => Ok(ClassItem::Char(self.hex_char(2, start)?)),
            'u' => Ok(ClassItem::Char(self.hex_char(4, start)?)),
            'U' => Ok(ClassItem::Char(self.hex_char(8, start)?)),
            '0'..='7' => {
                let mut v: u32 = e as u32 - '0' as u32;
                for _ in 0..2 {
                    if self.peek().is_some_and(|x| ('0'..='7').contains(&x)) {
                        let d = self.bump().unwrap_or('0');
                        v = v * 8 + (d as u32 - '0' as u32);
                    } else {
                        break;
                    }
                }
                Ok(ClassItem::Char(char::from_u32(v).ok_or_else(|| ReError::new(start, "bad octal escape"))?))
            }
            'A' | 'z' | 'Z' | 'B' => self.err("bad escape in character set"),
            _ if e.is_ascii_punctuation() || !e.is_ascii() => Ok(ClassItem::Char(e)),
            _ => self.err(format!("bad escape \\{e} in character set")),
        }
    }
}

enum ClassItem {
    Char(char),
    Cat(String),
}

fn class_escape(c: char) -> String {
    if matches!(c, ']' | '[' | '\\' | '^' | '-') { format!("\\{c}") } else { c.to_string() }
}

fn class_char_fragment(c: char, flags: Flags, positive: bool) -> String {
    let mut s = class_escape(c);
    if positive && flags.ignorecase && !flags.ascii {
        match c {
            'i' | 'I' => s.push_str(r"\u{0130}\u{0131}"),
            'k' | 'K' => s.push_str(r"\u{212A}"),
            's' | 'S' => s.push_str(r"\u{017F}"),
            _ => {}
        }
    }
    s
}
