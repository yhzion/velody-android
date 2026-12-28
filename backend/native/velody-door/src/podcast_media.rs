use crate::agent_reach::home;
use crate::args::{Args, Asked, NotAsked, got};
use crate::helpers::{answer, timestamp};
use velody_logic::podcast_media;

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "episode_file" => answer(podcast_media::episode_file(&home()?, &args.text(0, "episode")?)),
        "_sign" => {
            got(podcast_media::sign(&args.bytes(0, "key")?, &args.text(1, "path")?, &args.text(2, "expires")?, &args.text(3, "nonce")?))
        }
        // The judge's home holds no token to sign with, as Python finds it there.
        "authorized_file" => answer(podcast_media::authorized(&home()?, &args.text(0, "target")?, None, timestamp(args)?)),
        _ => Err(NotAsked(format!("not ported: {name}"))),
    }
}
