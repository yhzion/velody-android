//! The letters of a made-up typeface, against what `glyphs.py` gave for it: a WOFF2 file with a transformed `glyf`, a weight
//! axis with deltas that are left to the neighbours, a round thing without a corner, and a composite that is turned.

#![expect(clippy::disallowed_methods, reason = "a test writes its own files")]

use std::fs;
use std::path::PathBuf;
use velody_store::glyphs::Glyphs;

/// `fontTools.fontBuilder`: the letters `i`, `j` (a composite), `o` and `가`, `wght` 100 to 900.
const FONT: &str = "
    774f4632000100000000020c000c000000000440000001c0000100000000000000000000000000000000000000000000066000482f240a8150812830
    780136022403180b0e000420057e073a1b3503008e94aec6523c3cbfbfffff31d7da078f6a0292c448960086f66e7b8caf39591f6c4a4ed87feb8e6f
    f7cf2f773ce0052efaf9974b9a68e559de3c818030a81b760319e563983f27caa9719c5752288e0046a961fd0dfd5b83848ca6b2405385fea8aa4ad8
    60eb0dff8ff56a9fff991542159094041a4a425354f7ae5db7cb2aac221f8600caa02e2a688d5e688eba20244988ff2faa0513eb94ea154beb3d5b16
    0f17d6dd5da953ae93eba42551c79937af5f46d4d1b7e67c8da9372f4c9d3bb3d3aa3f3b0d3b3770e3e56dabb659f5337cf3dc7d90eedd9660cbbe2d
    74943a734c11dddd6fada1af5a2be020b12e3d100881b6caa03d68a20dedaea3ed0f550da9535b2e02ac3eaf76eedca58b0e07f6c79ff58e5d865a54
    2b124a45e9e3c766cdb43ab01f46aef7b7be07540e0b04b7aef73bb0b4c1f05fd59cdfc29b79e366983ff87fb9756e8d2c81201ffe5ff26134cdad05
    00a01c3ff5cd874d8bee16a4fd384daa7150a0acaea4ae2c01802450364580901120a9c80282b2dab2286a09650db524f535cf415ded27aedf67bd65
    d6582f60a2f5f69961b5b576db64b91de65a6dbdb5d6d9256977cb4432c98cc851a4b5cbf3aaadbb8a9f1b00
";
const CSS: &str =
    r#"@font-face { font-family: 'Fix'; font-weight: 100 900; src: url(fix.woff2) format('woff2'); unicode-range: U+41-7A, U+AC00; }"#;
/// `glyphs.letters("Fix", 650, "가ioj")` of Python.
const LETTERS: &str = r#"{"font":"Fix|650","glyphs":{"i":{"w":317,"p":[{"c":[[[86,0,86,-500,214,-500,214,0]]],"h":[[86,-500,214,-500,214,0,86,0]]},{"c":[[[90,-600,90,-720,210,-720,210,-600]]],"h":[[90,-720,210,-720,210,-600,90,-600]]}]},"j":{"w":734,"p":[{"c":[[[135,-5,135,-505,263,-505,263,-5]]],"h":[[135,-505,263,-505,263,-5,135,-5]]},{"c":[[[139,-605,139,-725,259,-725,259,-605]]],"h":[[139,-725,259,-725,259,-605,139,-605]]},{"c":[[[297,-200,269,-255,329,-285,357,-230]]],"h":[[269,-255,329,-285,357,-230,297,-200]]}]},"o":{"w":640,"p":[{"c":[[[200,-108,250,-83,300,-75,350,-83,400,-108,450,-150,492,-200,517,-250,525,-300,517,-350,492,-400,450,-450,400,-492,350,-517,300,-525,250,-517,200,-492,150,-450,108,-400,83,-350,75,-300,83,-250,108,-200,150,-150]]],"h":[[83,-350,200,-492,350,-517,492,-400,517,-250,400,-108,250,-83,108,-200]]}]},"가":{"w":925,"p":[{"c":[[[59,-700,479,-700,445,-514,397,-360,334,-237,257,-145,165,-84,59,-55,59,-158,137,-182,205,-226,262,-291,308,-376,344,-482,369,-609,59,-609]]],"h":[[59,-700,479,-700,445,-514,397,-360,334,-237,257,-145,165,-84,59,-55]]},{"c":[[[728,80,728,-800,828,-800,828,80]]],"h":[[728,-800,828,-800,828,80,728,80]]}]}}}"#;

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        drop(fs::remove_dir_all(&self.0));
    }
}

#[test]
fn a_letter_is_cut_as_python_cuts_it_and_kept() -> Result<(), Box<dyn std::error::Error>> {
    let folder = Folder(std::env::temp_dir().join(format!("velody-store-glyphs-{}", std::process::id())));
    fs::create_dir(&folder.0)?;
    let digits: Vec<u8> = FONT.chars().filter_map(|c| c.to_digit(16)).filter_map(|d| u8::try_from(d).ok()).collect();
    let font: Vec<u8> = digits.as_chunks::<2>().0.iter().map(|&[a, b]| (a << 4) | b).collect();
    fs::write(folder.0.join("fix.woff2"), font)?;
    fs::write(folder.0.join("fonts.css"), CSS)?;
    let glyphs = Glyphs::new(folder.0.clone(), folder.0.join("no-spare.ttc"), folder.0.join("glyphs.db"));
    let cut = glyphs.letters("Fix", 650, "가ioj")?.ok_or("no letters")?;
    assert_eq!(cut.to_string(), LETTERS);
    // the second time they come from the database, the typeface gone
    fs::remove_file(folder.0.join("fix.woff2"))?;
    let kept = Glyphs::new(folder.0.clone(), folder.0.join("no-spare.ttc"), folder.0.join("glyphs.db"));
    assert_eq!(kept.letters("Fix", 650, "j o")?.ok_or("not kept")?["glyphs"]["j"], cut["glyphs"]["j"]);
    Ok(())
}
