//! Korean number words and dimensional analysis of currency expressions.
#![allow(clippy::arithmetic_side_effects, reason = "amounts use floating point; currency powers use checked arithmetic")]

use super::{
    Error, Result,
    expr::{self, Expr, Op},
    num_error, pattern,
};
use crate::py::{
    num,
    re::{Flags, Re, ReError},
    text,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

const COINS: &[(&str, &str)] = &[
    ("홍콩 달러", "HKD"),
    ("대만 달러", "TWD"),
    ("호주 달러", "AUD"),
    ("캐나다 달러", "CAD"),
    ("싱가포르 달러", "SGD"),
    ("미국 달러", "USD"),
    ("달러", "USD"),
    ("원", "KRW"),
    ("엔", "JPY"),
    ("유로", "EUR"),
    ("파운드", "GBP"),
    ("위안", "CNY"),
    ("바트", "THB"),
    ("동", "VND"),
    ("프랑", "CHF"),
    ("루피아", "IDR"),
    ("페소", "PHP"),
    ("₩", "KRW"),
    ("$", "USD"),
    ("€", "EUR"),
    ("£", "GBP"),
];
const NUMBER: &str = r"(?:\d[\d,]*(?:\.\d+)?|[일이삼사오육칠팔구십백천만억조])";
fn find_coin(s: &str) -> Option<&'static str> {
    COINS.iter().find_map(|(word, coin)| (*word == s).then_some(*coin))
}
pub fn coin(unit: &str) -> Result<&str> {
    let unit = text::strip(unit.split('/').next().unwrap_or(""));
    if pattern!(r"[천만억조] ?(?:원|달러|엔|유로|위안)$").search(unit)?.is_some() {
        return Err(Error::Value);
    }
    Ok(find_coin(unit).unwrap_or(if unit.len() == 3 && unit.bytes().all(|b| b.is_ascii_uppercase()) { unit } else { "" }))
}

#[derive(Default, Deserialize, Serialize)]
#[serde(transparent)]
pub struct Amounts(Vec<(f64, BTreeSet<String>)>);
impl Amounts {
    pub(super) fn get(&self, n: f64) -> Option<&BTreeSet<String>> {
        self.0.iter().find_map(|(v, k)| (*v == n).then_some(k))
    }
    fn record(&mut self, n: f64, coin: Option<&str>) {
        match self.0.iter_mut().find(|(v, _)| *v == n) {
            Some((_, k)) => {
                if let Some(c) = coin {
                    k.insert(c.to_owned());
                }
            }
            None => self.0.push((n, coin.into_iter().map(str::to_owned).collect())),
        }
    }
}
pub type Dimensions = BTreeSet<(String, i64)>;
pub type Rates = Vec<(f64, Dimensions)>;

pub fn count(words: &str, coin: &str, said: &mut Amounts) -> Result<()> {
    let end = words.chars().next_back().ok_or(Error::Index)?;
    let (mut total, mut section, mut last) = (0.0, 0.0, None);
    for m in pattern!(NUMBER).finditer(words)? {
        let s = m.group(0).unwrap_or("");
        let size = match s {
            "십" => 10.0,
            "백" => 100.0,
            "천" => 1000.0,
            "만" => 1e4,
            "억" => 1e8,
            "조" => 1e12,
            _ => 0.0,
        };
        if size > 0.0 {
            if size < 1e4 {
                section += last.unwrap_or(1.0) * size;
            } else {
                let amount = section + last.unwrap_or(0.0);
                total += if amount == 0.0 { size } else { amount * size };
                section = 0.0;
            }
            last = None;
            continue;
        }
        if let Some(n) = last {
            said.record(total + section + n, Some(""));
            total = 0.0;
            section = 0.0;
        }
        let n = if let Some(i) = "일이삼사오육칠팔구".chars().position(|c| s.starts_with(c) && s.len() == c.len_utf8()) {
            f64::from(u32::try_from(i.saturating_add(1)).map_err(|_| Error::Overflow)?)
        } else {
            num::float_of(&s.replace(',', "")).map_err(num_error)?
        };
        last = Some(n);
        said.record(n, None);
    }
    let mut rests = vec![last.unwrap_or(0.0)];
    if "일이사오".contains(end) && last.is_some_and(|n| n != 0.0) {
        rests.push(0.0);
    }
    for rest in rests {
        said.record(total + section + rest, Some(coin));
        if total >= 1e8 && 0.0 < section + rest && section + rest < 1e4 {
            said.record(total + (section + rest) * 1e4, Some(coin));
        }
    }
    Ok(())
}

pub fn amounts(s: &str) -> Result<Amounts> {
    static RUN: LazyLock<std::result::Result<Re, ReError>> =
        LazyLock::new(|| Re::new(&format!("{NUMBER}(?: ?{NUMBER})*"), Flags::default()));
    static PRICE: LazyLock<std::result::Result<Re, ReError>> = LazyLock::new(|| {
        let keys =
            COINS.iter().map(|(k, _)| regex::escape(k)).chain(COINS.iter().map(|(_, c)| regex::escape(c))).collect::<Vec<_>>().join("|");
        Re::new(&format!(r#"^"?,? ?(?:"unit": ")?({keys})"#), Flags::default())
    });
    let compiled = |e: &ReError| Error::Pattern(e.clone());
    let runs = RUN.as_ref().map_err(compiled)?;
    let priced = PRICE.as_ref().map_err(compiled)?;
    let mut out = Amounts::default();
    for m in runs.finditer(s)? {
        let Some((a, b)) = m.byte_span(0) else {
            continue;
        };
        let after = priced.match_(s.get(b..).unwrap_or(""))?;
        let currency = if let Some(name) = after.as_ref().and_then(|m| m.group(1)) {
            find_coin(name).unwrap_or(name)
        } else {
            let before = s.get(..a).unwrap_or("");
            let prev = before.char_indices().next_back().and_then(|(i, _)| before.get(i..)).unwrap_or("");
            find_coin(prev).unwrap_or("")
        };
        let run = m.group(0).unwrap_or("");
        count(run, currency, &mut out)?;
        if let Some((digit, rest)) = run.split_once(' ')
            && digit.chars().count() == 1
            && "일이삼사오육칠팔구".contains(digit)
        {
            count(rest, currency, &mut out)?;
        }
    }
    out.0.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok(out)
}

pub fn amounts_in(s: &str) -> Result<Vec<f64>> {
    Ok(amounts(s)?.0.into_iter().map(|(n, _)| n).collect())
}

fn dimension(c: &str) -> Dimensions {
    BTreeSet::from([(c.to_owned(), 1)])
}
pub fn rate(unit: &str, currency: Option<&str>) -> Result<Dimensions> {
    let c = coin(unit)?;
    Ok(if let Some(foreign) = currency {
        BTreeSet::from([("KRW".to_owned(), 1), (foreign.to_owned(), -1)])
    } else if c.is_empty() {
        Dimensions::new()
    } else {
        dimension(c)
    })
}

type Kinds = BTreeMap<Dimensions, bool>;
struct Evidence<'a> {
    coins: &'a BTreeMap<String, Dimensions>,
    said: &'a Amounts,
    rates: &'a Rates,
    free: Kinds,
}
impl Evidence<'_> {
    fn plausible(&self, n: &Expr<'_>, slack: bool) -> bool {
        if let Some(v) = n.number() {
            return v < 100.0 || self.fixed(v) || slack && (self.fixed(v - 1.0) || self.fixed(v + 1.0));
        }
        let range = matches!(n, Expr::Call(f,_,_) if f.name() == Some("range"));
        n.children().into_iter().all(|p| self.plausible(p, range))
    }
    fn fixed(&self, v: f64) -> bool {
        matches!(v, 360.0 | 365.0 | 3600.0)
            || (2..16).any(|n| 10_f64.powi(n) == v)
            || self.rates.iter().any(|(n, _)| *n == v)
            || self.said.get(v).is_some()
    }
    fn alike<'a>(&self, parts: impl IntoIterator<Item = &'a Expr<'a>>) -> Result<Kinds> {
        let mut parts = parts.into_iter();
        let mut first = self.kinds(parts.next().ok_or(Error::Index)?)?;
        for n in parts {
            let next = self.kinds(n)?;
            first.retain(|k, guessed| {
                next.get(k).is_some_and(|g| {
                    *guessed |= *g;
                    true
                })
            });
        }
        Ok(first)
    }
    fn kinds(&self, n: &Expr<'_>) -> Result<Kinds> {
        let pure = || Kinds::from([(Dimensions::new(), false)]);
        if let Some(number) = n.number() {
            if let Some((_, d)) = self.rates.iter().find(|(n, _)| *n == number) {
                return Ok(Kinds::from([(d.clone(), false)]));
            }
            if let Some(seen) = self.said.get(number).filter(|s| !s.is_empty() && !s.contains("")) {
                return Ok(seen.iter().map(|c| (dimension(c), false)).collect());
            }
            return Ok(self.free.clone());
        }
        Ok(match n {
            Expr::Name(name) => Kinds::from([(self.coins.get(*name).cloned().unwrap_or_default(), false)]),
            Expr::Unary(_, a) => self.kinds(a)?,
            Expr::Bin(op @ (Op::Mul | Op::Div | Op::Floor), a, b) => {
                let (a, b) = (self.kinds(a)?, self.kinds(b)?);
                let mut out = Kinds::new();
                for (left, lg) in a {
                    for (right, rg) in &b {
                        if lg && *rg {
                            continue;
                        }
                        let mut powers: BTreeMap<&str, i64> = left.iter().map(|(c, p)| (c.as_str(), *p)).collect();
                        for (c, p) in right {
                            let current = powers.entry(c).or_default();
                            *current =
                                if *op == Op::Mul { current.checked_add(*p) } else { current.checked_sub(*p) }.ok_or(Error::Overflow)?;
                        }
                        let kind = powers.into_iter().filter(|(_, p)| *p != 0).map(|(c, p)| (c.to_owned(), p)).collect();
                        let guess = lg || *rg;
                        out.entry(kind).and_modify(|g| *g &= guess).or_insert(guess);
                    }
                }
                out
            }
            Expr::Bin(Op::Pow, a, _) => {
                if self.kinds(a)?.contains_key(&Dimensions::new()) {
                    pure()
                } else {
                    Kinds::new()
                }
            }
            Expr::Bin(_, a, b) | Expr::If(a, _, b) => self.alike([a.as_ref(), b.as_ref()])?,
            Expr::Call(f, args, _) => match f.name() {
                Some("round" | "abs") => self.kinds(args.first().ok_or(Error::Index)?)?,
                Some("min" | "max") => self.alike(args)?,
                Some("sum") => self.free.clone(),
                _ => pure(),
            },
            _ => pure(),
        })
    }
}

pub fn adds_up(s: &str, unit: &str, coins: &BTreeMap<String, Dimensions>, said: &Amounts, rates: &Rates) -> Result<bool> {
    let mut aim = coin(unit)?;
    let currencies: BTreeSet<_> = coins.values().flatten().map(|(c, _)| c.as_str()).collect();
    if !currencies.is_empty() && !currencies.contains(aim) && !COINS.iter().any(|(_, c)| *c == aim) {
        aim = "";
    }
    let tree = expr::parse(s)?;
    if aim.is_empty() && !tree.any(&|n| n.name().and_then(|s| coins.get(s)).is_some_and(|c| !c.is_empty())) {
        return Ok(true);
    }
    let mut free = Kinds::from([(Dimensions::new(), false)]);
    free.extend(currencies.into_iter().chain(["KRW", aim]).filter(|s| !s.is_empty()).map(|s| (dimension(s), true)));
    let evidence = Evidence { coins, said, rates, free };
    if !evidence.plausible(&tree, false) {
        return Ok(false);
    }
    let found = evidence.kinds(&tree)?;
    let quoted = aim == "KRW"
        && found.iter().any(|(d, g)| !g && d.len() == 2 && d.iter().any(|(c, p)| c == "KRW" && *p == 1) && d.iter().any(|(_, p)| *p == -1));
    Ok(quoted || found.contains_key(&if aim.is_empty() { Dimensions::new() } else { dimension(aim) }))
}
