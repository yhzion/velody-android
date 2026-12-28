use crate::args::{Answer, Args, Asked, NotAsked, got};
use serde_json::Value;
use std::convert::Infallible;
use velody_logic::paper::{self, Block, Element, How, Parts};

/// What a stand-in of a case answers to `name`.
fn told<'a>(stub: &'a Value, name: &str) -> Result<&'a Value, NotAsked> {
    let told = stub.get("$stub").and_then(|answers| answers.get(name));
    told.ok_or_else(|| NotAsked(format!("needs the file itself: {name}")))
}

fn words<'a>(stub: &'a Value, name: &str) -> Result<&'a str, NotAsked> {
    told(stub, name)?.as_str().ok_or_else(|| NotAsked(format!("{name} is no text")))
}

fn many<'a>(stub: &'a Value, name: &str) -> Result<&'a Vec<Value>, NotAsked> {
    told(stub, name)?.as_array().ok_or_else(|| NotAsked(format!("{name} is no list")))
}

fn tagged(stub: &Value, children: Vec<Element>) -> Result<Element, NotAsked> {
    let text = stub.get("$stub").and_then(|answers| answers.get("text")).and_then(Value::as_str);
    Ok(Element { tag: words(stub, "tag")?.to_owned(), text: text.unwrap_or("").to_owned(), attributes: Vec::new(), children })
}

fn parts(stub: &Value) -> Result<Vec<Element>, NotAsked> {
    many(stub, "iter()")?.iter().map(|part| tagged(part, Vec::new())).collect()
}

/// A paragraph or a table of a body, from the stand-in that answers as such an element does.
fn element(stub: &Value) -> Result<Element, NotAsked> {
    const W: &str = "{http://schemas.openxmlformats.org/wordprocessingml/2006/main}";
    let tag = words(stub, "tag")?;
    let named = |name: &str, attributes, children| Element { tag: format!("{W}{name}"), text: String::new(), attributes, children };
    let children = match tag.strip_prefix(W) {
        Some("tbl") => {
            let cell = |cell| Ok(named("tc", Vec::new(), parts(cell)?));
            let row = |row| Ok(named("tr", Vec::new(), many(row, "findall()")?.iter().map(cell).collect::<Result<_, NotAsked>>()?));
            many(stub, "findall()")?.iter().map(row).collect::<Result<_, NotAsked>>()?
        }
        Some("p") => {
            let mut children = parts(stub)?;
            let style = told(stub, "find()")?;
            // the one answer to both searches: the style, and that it is a list entry
            if !style.is_null() {
                let value = words(style, "get()")?.to_owned();
                let style = named("pStyle", vec![(format!("{W}val"), value)], Vec::new());
                children.push(named("pPr", Vec::new(), vec![style, named("numPr", Vec::new(), Vec::new())]));
            }
            children
        }
        Some("sdt" | "sdtContent") => return Err(NotAsked("a stand-in cannot be gone through".to_owned())),
        _ => Vec::new(),
    };
    tagged(stub, children)
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    let first = || args.arg(0, "path", None).ok_or_else(|| NotAsked("missing argument".to_owned()));
    let text = || words(first()?, "read_text()");
    match name {
        "_cut" => {
            let blocks: Vec<Block> = args.read(0, "blocks", None)?;
            let Ok(cut) = paper::cut(blocks.into_iter().map(Ok::<_, Infallible>));
            cut.map_or(Ok(Answer::Raises("ValueError")), got)
        }
        "_plain" => got(paper::plain(text()?).collect::<Vec<_>>()),
        "_markdown" => got(paper::markdown(text()?)),
        "_separated" => {
            let delimiter = if paper::how(words(first()?, "suffix")?) == Some(How::Tabs) { '\t' } else { ',' };
            match paper::separated(text()?, delimiter) {
                Ok(table) => got(table.into_iter().collect::<Vec<_>>()),
                Err(wrong) => Ok(Answer::Says("Error", wrong.words().to_owned())),
            }
        }
        "_said" => got(paper::said(&parts(first()?)?)),
        "_paragraphs" => {
            let children = args.arg(0, "body", None).and_then(Value::as_array).ok_or_else(|| NotAsked("no body".to_owned()))?;
            let body = Element { children: children.iter().map(element).collect::<Result<_, _>>()?, ..Element::default() };
            let mut out = Vec::new();
            paper::paragraphs(&body, &mut out);
            got(out)
        }
        "_numbered" => {
            let kind = match args.read::<String>(1, "pattern", None)?.as_str() {
                r"xl/worksheets/sheet(\d+)\.xml" => Parts::Sheets,
                r"ppt/slides/slide(\d+)\.xml" => Parts::Slides,
                _ => return Err(NotAsked("only the two kinds of parts the code asks for".to_owned())),
            };
            let names = many(first()?, "namelist()")?.iter().map(|name| name.as_str().ok_or_else(|| NotAsked("no name".to_owned())));
            got(paper::numbered(names.collect::<Result<Vec<_>, _>>()?, kind))
        }
        "_part" => match told(told(first()?, "getinfo()")?, "file_size")?.as_u64() {
            Some(size) if paper::too_large(size) => Ok(Answer::Raises("ValueError")),
            _ => Err(NotAsked("reads and parses the part".to_owned())),
        },
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
