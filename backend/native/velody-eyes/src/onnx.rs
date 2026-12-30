//! The ONNX Runtime, loaded as it is: the library of the version that the Python's wheel carries, so that the same kernels
//! reckon. The stage installer already puts it in the palate's environment.

use ort::session::builder::SessionBuilder;
use ort::session::Session;
use ort::value::TensorRef;
use std::path::{Path, PathBuf};
use velody_logic::sys;

const LIBRARY: &str = "libonnxruntime.so.1.32.0";

pub(crate) struct Runtime(ort::environment::Environment);

/// An explicit path wins even when broken. Otherwise use a standalone copy or the pinned wheel from `tools/stage/install.sh`.
fn library() -> PathBuf {
    if let Some(path) = std::env::var_os("VELODY_ONNXRUNTIME") {
        return path.into();
    }
    let share = sys::home_dir().join(".local/share/velody");
    let standalone = share.join("onnxruntime").join(LIBRARY);
    if standalone.is_file() {
        return standalone;
    }
    share.join("palate/venv/lib/python3.12/site-packages/onnxruntime/capi").join(LIBRARY)
}

impl Runtime {
    pub(crate) fn load() -> Result<Self, String> {
        let at = library();
        let missing = |why: &dyn std::fmt::Display| {
            format!(
                "no ONNX Runtime at {} ({why}); tools/stage/install.sh installs the palate wheel, VELODY_ONNXRUNTIME names another library",
                at.display()
            )
        };
        if !at.is_file() {
            return Err(missing(&"no file"));
        }
        let environment = ort::init_from(&at).map_err(|why| missing(&why))?.build().map_err(|why| missing(&why))?;
        Ok(Self(environment))
    }

    /// One network on the processor, with so many threads for one step of it. `lean` keeps no arena: else it holds
    /// gigabytes for the longest song it has heard; its threads sleep when there is nothing to do.
    pub(crate) fn net(&self, file: &Path, threads: usize, lean: bool) -> Result<Net, String> {
        let wrong = |why: ort::Error<SessionBuilder>| format!("{}: {why}", file.display());
        if !file.is_file() {
            return Err(format!("no weights at {}", file.display()));
        }
        let mut builder = SessionBuilder::new(&self.0).map_err(|why| format!("{}: {why}", file.display()))?;
        builder = builder.with_intra_threads(threads).map_err(wrong)?;
        if lean {
            let cpu = ort::ep::CPU::default().with_arena_allocator(false).build();
            builder = builder.with_execution_providers([cpu]).map_err(wrong)?;
            builder = builder.with_config_entry("session.intra_op.allow_spinning", "0").map_err(wrong)?;
        }
        let session = builder.commit_from_file(file).map_err(|why| format!("{}: {why}", file.display()))?;
        let input = session.inputs().first().map(|one| one.name().to_owned()).ok_or_else(|| format!("{}: no input", file.display()))?;
        let outputs = session.outputs().iter().map(|one| one.name().to_owned()).collect();
        Ok(Net { session, input, outputs })
    }
}

pub(crate) struct Net {
    session: Session,
    input: String,
    outputs: Vec<String>,
}

impl Net {
    /// The wanted outputs of one run on one tensor, each as it lies, row after row.
    pub(crate) fn run<const N: usize>(&mut self, shape: &[usize], data: &[f32], wanted: [usize; N]) -> Result<[Vec<f32>; N], String> {
        let tensor = TensorRef::from_array_view((shape.to_vec(), data)).map_err(|why| why.to_string())?;
        let ran = self.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|why| why.to_string())?;
        let mut told = [const { Vec::new() }; N];
        for (into, at) in told.iter_mut().zip(wanted) {
            let value = self.outputs.get(at).and_then(|name| ran.get(name)).ok_or_else(|| format!("no output {at}"))?;
            let (_, numbers) = value.try_extract_tensor::<f32>().map_err(|why| why.to_string())?;
            numbers.clone_into(into);
        }
        Ok(told)
    }
}
