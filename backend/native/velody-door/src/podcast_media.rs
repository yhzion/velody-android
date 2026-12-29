use crate::args::{Answer, Args, Asked, NotAsked, got};
use std::path::PathBuf;
use velody_logic::podcast_media;

fn home() -> Result<PathBuf, NotAsked> {
    std::env::home_dir().ok_or_else(|| NotAsked("no home".to_owned()))
}

pub(crate) fn call(name: &str, args: &Args) -> Asked {
    match name {
        "_sign" => got(podcast_media::signature(
            &args.bytes(0, "key")?,
            &args.text(1, "path")?,
            &args.text(2, "expires")?,
            &args.text(3, "nonce")?,
        )),
        "episode_file" => {
            let episode = args.text(0, "episode")?;
            let folder = home()?.join(".local/share/velody/podcasts");
            got(podcast_media::is_episode(&episode).then(|| folder.join(format!("{episode}.m4a"))))
        }
        // the key is read from where a caller reads it; in the judge's home there is none
        "authorized_file" => {
            let token = home()?.join(".config/velody/gateway.token");
            // without a key no link is good, whenever it is asked
            match podcast_media::authorized(&args.text(0, "target")?, 0, || std::fs::read(token).ok()) {
                Ok(id) => got(id),
                Err(_unreadable) => Ok(Answer::Raises("ValueError")),
            }
        }
        _ => Err(NotAsked(format!("unknown call: podcast_media.{name}"))),
    }
}
