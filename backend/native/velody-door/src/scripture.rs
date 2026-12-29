use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::answer;
use velody_logic::scripture::{self, Bible, Passage};

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    // The judge's home holds no Bible, as Python finds it there.
    let bible = Bible::new();
    match name {
        "number" => match args.text(0, "spoken")? {
            spoken if spoken.chars().count() > 18 => Err(NotAsked("no number that a book or a hymn has".to_owned())),
            spoken => answer(scripture::number(&spoken)),
        },
        "Passage.name" => answer(args.read::<Passage>(0, "self", None)?.name()),
        "passages" => answer(scripture::passages(&args.text(0, "text")?, || &bible)),
        "verses" => {
            let passage: Passage = args.read(0, "passage", None)?;
            if passage.first < 1 {
                return Err(NotAsked("verses are counted from 1".to_owned()));
            }
            got(scripture::verses(&passage, &bible))
        }
        "hymn" => answer(scripture::hymn(&args.text(0, "text")?, args.flag(1, "worship", false)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
