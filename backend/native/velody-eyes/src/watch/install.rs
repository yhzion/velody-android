//! The models: `YOLOX-m` (`HumanArt`), `RTMW3D-x` and `RTMPose-m` (`hand5`) of `OpenMMLab`'s `MMPose`, all Apache License 2.0. Another one of the
//! same kind of answer needs a line here and nothing else: the size of its picture is read from it.

use crate::ffmpeg;
use std::path::Path;
use velody_logic::sys;
use velody_out::net::{HttpReq, http_bytes};
use velody_store::npz;

const MODELS: [(&str, &str); 3] = [
    ("people.onnx", "https://download.openmmlab.com/mmpose/v1/projects/rtmposev1/onnx_sdk/yolox_m_8xb8-300e_humanart-c2c7a14a.zip"),
    ("body.onnx", "https://huggingface.co/Soykaf/RTMW3D-x/resolve/main/onnx/rtmw3d-x_8xb64_cocktail14-384x288-b0a0eab7_20240626.onnx"),
    (
        "hand.onnx",
        "https://download.openmmlab.com/mmpose/v1/projects/rtmposev1/onnx_sdk/rtmpose-m_simcc-hand5_pt-aic-coco_210e-256x256-74fb594_20230320.zip",
    ),
];

/// Fetches what is not there yet into the folder of the models.
pub(super) fn install(folder: &Path) -> Result<(), String> {
    fetched(folder, &MODELS)
}

fn fetched(folder: &Path, models: &[(&str, &str)]) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|why| format!("{}: {why}", folder.display()))?;
    for (name, url) in models {
        let target = folder.join(name);
        if target.is_file() {
            continue;
        }
        let wrong = |why: &dyn std::fmt::Display| format!("{url}: {why}");
        let ask = HttpReq { url: (*url).into(), timeout_s: 600.0, ..HttpReq::default() };
        let mut data = ffmpeg::runtime()?.block_on(http_bytes(ask)).map_err(|why| wrong(&why))?;
        if url.ends_with(".zip") {
            data = npz::first(&data, ".onnx").map_err(|_unread| wrong(&"no model in it"))?;
        }
        sys::replace_file(&target, 0o666, &data).map_err(|why| wrong(&why))?;
        sys::report(format_args!("{} {} MB", target.display(), data.len() >> 20));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;

    #[test]
    fn what_is_missing_is_fetched_and_what_is_there_is_kept() {
        let server = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = server.local_addr().expect("an address");
        let mut zip = Vec::new();
        let array = |name| npz::Named::new(name, &[1], [7_i64]).expect("an array");
        npz::save(&mut zip, &[array("readme"), array("deep/modelX")]).expect("a zip");
        let (made, wanted) = (b"deep/modelX.npy", b"deep/model.onnx");
        while let Some(at) = zip.windows(made.len()).position(|name| name == made) {
            zip.splice(at..at + wanted.len(), *wanted);
        }
        let served = std::thread::scope(|scope| {
            let served = scope.spawn(move || {
                let mut asked = Vec::new();
                for body in [b"plain".to_vec(), zip] {
                    let (mut line, _) = server.accept().expect("a caller");
                    let mut head = [0; 2048];
                    let long = line.read(&mut head).expect("a request");
                    asked.push(String::from_utf8_lossy(&head[..long]).lines().next().unwrap_or_default().to_owned());
                    let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    line.write_all(answer.as_bytes()).and_then(|()| line.write_all(&body)).expect("an answer");
                }
                asked
            });
            let folder = std::env::temp_dir().join(format!("velody-install-{}", std::process::id()));
            std::fs::create_dir_all(&folder).expect("a folder");
            std::fs::File::create(folder.join("kept.onnx")).and_then(|mut file| file.write_all(b"mine")).expect("a file");
            let (plain, packed) = (format!("http://{address}/plain.onnx"), format!("http://{address}/packed.zip"));
            let models = [("kept.onnx", "http://127.0.0.1:1/never"), ("plain.onnx", plain.as_str()), ("packed.onnx", packed.as_str())];
            let done = fetched(&folder, &models);
            let read = |name: &str| std::fs::read(folder.join(name)).unwrap_or_default();
            let files = [read("kept.onnx"), read("plain.onnx"), read("packed.onnx")];
            std::fs::remove_dir_all(&folder).expect("the folder goes");
            assert_eq!(done, Ok(()));
            assert_eq!((files[0].as_slice(), files[1].as_slice()), (b"mine".as_slice(), b"plain".as_slice()));
            assert!(files[2].starts_with(b"\x93NUMPY"), "the first of the names that end so");
            served.join().expect("the server")
        });
        assert_eq!(served, ["GET /plain.onnx HTTP/1.1", "GET /packed.zip HTTP/1.1"]);
    }
}
