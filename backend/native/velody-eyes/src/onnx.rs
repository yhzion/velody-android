//! The ONNX Runtime, loaded as it is: the library of the version that the Python's wheel carries, so that the same kernels
//! reckon. The stage installer already puts it in the palate's environment.

use ort::session::builder::SessionBuilder;
use ort::session::{Session, SessionOutputs};
use ort::value::{PrimitiveTensorElementType, TensorRef};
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
        Self::at(&library())
    }

    /// The library for the graphics card, from a folder of Python packages; what NVIDIA adds lies there too, and is loaded first
    /// as `onnxruntime.preload_dlls` does.
    pub(crate) fn with_card(packages: &Path) -> Result<Self, String> {
        const CARD: [&str; 6] =
            ["libcublasLt.so.13", "libcublas.so.13", "libnvrtc.so.13", "libcurand.so.10", "libcufft.so.12", "libcudart.so.13"];
        let nvidia = packages.join("nvidia");
        for file in CARD.map(|name| nvidia.join("cu13/lib").join(name)).iter().chain([&nvidia.join("cudnn/lib/libcudnn.so.9")]) {
            if let Err(why) = ort::util::preload_dylib(file) {
                sys::report(format_args!("{}: {why}", file.display()));
            }
        }
        Self::at(&packages.join("onnxruntime/capi").join(LIBRARY))
    }

    fn at(at: &Path) -> Result<Self, String> {
        let missing = |why: &dyn std::fmt::Display| {
            format!(
                "no ONNX Runtime at {} ({why}); tools/stage/install.sh installs its wheels, VELODY_ONNXRUNTIME names another library for the processor",
                at.display()
            )
        };
        if !at.is_file() {
            return Err(missing(&"no file"));
        }
        let environment = ort::init_from(at).map_err(|why| missing(&why))?.build().map_err(|why| missing(&why))?;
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
        Net::new(builder, file)
    }

    /// One network on the graphics card, which may take `most` bytes of it; on the processor where there is no card.
    pub(crate) fn on_card(&self, file: &Path, threads: usize, most: usize) -> Result<Net, String> {
        use ort::ep::{ArenaExtendStrategy, CPU, CUDA, cuda::ConvAlgorithmSearch};
        let wrong = |why: ort::Error<SessionBuilder>| format!("{}: {why}", file.display());
        if !file.is_file() {
            return Err(format!("no weights at {}", file.display()));
        }
        let card = CUDA::default()
            .with_memory_limit(most)
            .with_arena_extend_strategy(ArenaExtendStrategy::SameAsRequested)
            .with_conv_algorithm_search(ConvAlgorithmSearch::Heuristic)
            .with_conv_max_workspace(false);
        let builder = SessionBuilder::new(&self.0).map_err(|why| format!("{}: {why}", file.display()))?;
        let builder = builder.with_intra_threads(threads).map_err(wrong)?;
        Net::new(builder.with_execution_providers([card.build(), CPU::default().build()]).map_err(wrong)?, file)
    }
}

pub(crate) struct Net {
    session: Session,
    input: String,
    outputs: Vec<String>,
}

/// What one run has told.
pub(crate) struct Outputs<'r> {
    names: &'r [String],
    ran: SessionOutputs<'r>,
}

impl Outputs<'_> {
    /// The numbers of the output at that place, as they lie, row after row.
    pub(crate) fn numbers<T: PrimitiveTensorElementType>(&self, at: usize) -> Result<&[T], String> {
        let value = self.names.get(at).and_then(|name| self.ran.get(name)).ok_or_else(|| format!("no output {at}"))?;
        value.try_extract_tensor::<T>().map(|(_, numbers)| numbers).map_err(|why| why.to_string())
    }
}

impl Net {
    fn new(mut builder: SessionBuilder, file: &Path) -> Result<Self, String> {
        let session = builder.commit_from_file(file).map_err(|why| format!("{}: {why}", file.display()))?;
        let input = session.inputs().first().map(|one| one.name().to_owned()).ok_or_else(|| format!("{}: no input", file.display()))?;
        let outputs = session.outputs().iter().map(|one| one.name().to_owned()).collect();
        Ok(Self { session, input, outputs })
    }

    /// The place of the output of that name.
    pub(crate) fn named(&self, name: &str) -> Option<usize> {
        self.outputs.iter().position(|output| output == name)
    }

    /// The lines and columns of the pictures it takes.
    pub(crate) fn picture(&self) -> Option<(usize, usize)> {
        let sides = self.session.inputs().first()?.dtype().tensor_shape()?;
        let side = |back: usize| usize::try_from(*sides.get(sides.len().checked_sub(back)?)?).ok();
        Some((side(2)?, side(1)?))
    }

    /// One run on one tensor; `told` reads what it says.
    pub(crate) fn told<T>(
        &mut self,
        shape: &[usize],
        data: &[f32],
        told: impl FnOnce(&Outputs<'_>) -> Result<T, String>,
    ) -> Result<T, String> {
        let tensor = TensorRef::from_array_view((shape.to_vec(), data)).map_err(|why| why.to_string())?;
        let ran = self.session.run(ort::inputs![self.input.as_str() => tensor]).map_err(|why| why.to_string())?;
        told(&Outputs { names: &self.outputs, ran })
    }

    /// The wanted outputs of one run on one tensor, each as it lies, row after row.
    pub(crate) fn run<const N: usize>(&mut self, shape: &[usize], data: &[f32], wanted: [usize; N]) -> Result<[Vec<f32>; N], String> {
        self.told(shape, data, |output| {
            let mut told = [const { Vec::new() }; N];
            for (into, at) in told.iter_mut().zip(wanted) {
                output.numbers::<f32>(at)?.clone_into(into);
            }
            Ok(told)
        })
    }
}
