// The model operations of stage/align.py, on the processor or on the first card. Rust owns the input and output buffers.
#include <c10/core/CachingDeviceAllocator.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace {
using at::Tensor;
using torch::jit::Module;
constexpr int64_t rate = 44100;

at::Device place(bool cuda) {
    return cuda ? at::Device(at::kCUDA, 0) : at::Device(at::kCPU);
}

// Loaded as it was saved. Asked for a device, load() takes the constants of a graph along, and the card reckons with a constant of its
// own other than with one that is a plain number: the voice would come out another.
Module load(const std::string& dir, const char* file, at::Device device) {
    auto model = torch::jit::load(dir + file);
    for (const auto& weight : model.parameters()) TORCH_CHECK(weight.device() == device, file, " was traced for ", weight.device());
    model.eval();
    return model;
}

struct Ear {
    at::Device device;
    Module unmix, phones, resample;

    Ear(const std::string& dir, at::Device on)
        : device(on), unmix(load(dir, "/demucs.pt", on)), phones(load(dir, "/mms.pt", on)), resample(load(dir, "/resample.pt", on)) {}
};

// The extra window at an exact multiple matters: MMS normalizes the whole batch together.
Tensor pieces(const Tensor& x, int64_t size, int64_t edge) {
    return at::constant_pad_nd(x, {edge, edge + size - x.size(-1) % size})
        .unfold(-1, size + 2 * edge, size).movedim(-2, 0);
}

Tensor isolate(Ear& ear, const Tensor& mix) {
    constexpr int64_t edge = rate, size = 10 * rate;
    auto scale = mix.std() + 1e-9;
    std::vector<Tensor> voice;
    for (const auto& batch : pieces(mix / scale, size, edge).split(3)) {
        auto stems = ear.unmix.forward({batch}).toTensor();
        TORCH_CHECK(stems.sizes() == at::IntArrayRef({batch.size(0), 4, 2, size + 2 * edge}), "unexpected Demucs output");
        voice.push_back(stems.select(1, 3).narrow(2, edge, size).clone());
    }
    auto joined = at::cat(voice).movedim(0, 1).reshape({2, -1}).narrow(1, 0, mix.size(1));
    return (joined * scale).mean(0);
}

// MMS_FA emits 1199 steps per 24 seconds. Ear.letters discards round(1199 / 12)
// steps on the left and keeps round(1199 / 1.2) steps for each 20 second window.
constexpr int64_t keep = 999;
constexpr double step = 20.0 / keep;

Tensor letters(Ear& ear, const Tensor& sound) {
    auto x = ear.resample.forward({sound}).toTensor();
    TORCH_CHECK(x.dim() == 1, "expected mono 16 kHz sound");
    auto w = pieces(x, 16000 * 20, 16000 * 2);
    w = w / (w.std({1}, true, true) + 1e-4);
    std::vector<Tensor> parts;
    for (const auto& batch : w.split(3)) {
        auto p = ear.phones.forward({batch}).toTensor();
        TORCH_CHECK(p.sizes() == at::IntArrayRef({batch.size(0), 1199, 28}), "unexpected MMS_FA output");
        parts.push_back(p);
    }
    auto frames = static_cast<int64_t>(x.size(0) / 16000.0 / step);
    return at::cat(parts).to(at::kFloat).narrow(1, 100, keep).reshape({-1, 28}).slice(0, 0, frames);
}

struct Error {
    char message[1024];
};

// Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
struct Unfused : torch::jit::GraphOptimizerEnabledGuard {
    explicit Unfused(at::Device device) : GraphOptimizerEnabledGuard(!device.is_cuda()) {}
};

template<class F>
bool attempt(Error* error, F call) noexcept {
    try {
        c10::InferenceMode guard;
        call();
        return true;
    } catch (const std::exception& e) {
        std::snprintf(error->message, sizeof(error->message), "%s", e.what());
    } catch (...) {
        std::snprintf(error->message, sizeof(error->message), "unknown libtorch exception");
    }
    return false;
}

// from_blob only takes mutable pointers. The views never escape and no operation mutates them.
Tensor samples(const float* data, int64_t count) {
    return at::from_blob(const_cast<float*>(data), {count}, at::kFloat);
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Ear* velody_align_load(const char* dir, bool cuda, Error* error) noexcept {
    Ear* model = nullptr;
    attempt(error, [&] {
        model = new Ear(dir, place(cuda));
    });
    return model;
}

// torch.cuda.empty_cache(): between two songs the card is for whoever else needs it. It also gives back what the beats took.
API void velody_align_rest(Ear* model) noexcept {
    Error lost;
    if (model->device.is_cuda()) attempt(&lost, [] { at::getDeviceAllocator(at::kCUDA)->emptyCache(); });
}

API void velody_align_free(Ear* model) noexcept {
    delete model;
}

API bool velody_align_isolate(Ear* model, const float* stereo, size_t frames, float* out, Error* error) noexcept {
    return attempt(error, [&] {
        Unfused guard(model->device);
        auto mix = samples(stereo, frames * 2).reshape({-1, 2}).t().to(model->device);
        auto voice = isolate(*model, mix).cpu().contiguous();
        std::memcpy(out, voice.const_data_ptr<float>(), frames * sizeof(float));
    });
}

API bool velody_align_sounds(Ear* model, const float* voice, const float* mix, size_t count,
                            float* out, size_t capacity, size_t* frames, double* seconds, Error* error) noexcept {
    return attempt(error, [&] {
        Unfused guard(model->device);
        auto a = letters(*model, samples(voice, count).to(model->device));
        auto b = letters(*model, samples(mix, count).to(model->device));
        auto p = at::constant_pad_nd(at::maximum(a, b), {0, 1}); // The last column is '*'.
        TORCH_CHECK(static_cast<size_t>(p.numel()) <= capacity, "too many letter scores");
        *frames = p.size(0);
        *seconds = step;
        if (*frames) std::memcpy(out, p.cpu().contiguous().const_data_ptr<float>(), p.numel() * sizeof(float));
    });
}

// Keep the STFT's extra frame for the envelope percentiles, but not for the section projection.
API bool velody_align_spectrum(const float* audio, size_t count, const float* fold, float* bands, float* colour, bool cuda,
                              Error* error) noexcept {
    return attempt(error, [&] {
        const auto device = place(cuda);
        constexpr int64_t hop = 1470, bins = 1025;
        const auto frames = static_cast<int64_t>(count / hop);
        const auto window = at::hann_window(2048, at::TensorOptions(at::kFloat).device(device));
        auto spec = at::stft(samples(audio, count).to(device), 2048, hop, 2048, window, true, "reflect", false, true, true).abs();
        TORCH_CHECK(spec.sizes() == at::IntArrayRef({bins, frames + 1}), "unexpected spectrum shape");
        auto hz = at::linspace(0, rate / 2, bins, at::TensorOptions(at::kFloat).device(device));
        auto band = [&](int lo, int hi) { return spec.index({(hz >= lo) & (hz < hi)}).mean(0); };
        auto logs = at::log1p(spec * 4);
        auto onset = (logs.narrow(1, 1, frames) - logs.narrow(1, 0, frames)).clamp_min_(0).mean(0);
        at::from_blob(bands, {5, frames + 1}, at::kFloat)
            .copy_(at::stack({band(20, 150), band(150, 2000), band(2000, 9000), spec.pow(2).sum(0).sqrt(),
                              at::constant_pad_nd(onset, {1, 0})}));
        at::from_blob(colour, {28, frames}, at::kFloat)
            .copy_(at::mm(samples(fold, 28 * bins).view({28, bins}).to(device), spec.narrow(1, 0, frames)));
    });
}

API bool velody_align_voice16(Ear* model, const float* voice, size_t count, float* out, size_t expected, Error* error) noexcept {
    return attempt(error, [&] {
        Unfused guard(model->device);
        auto audio = model->resample.forward({samples(voice, count).to(model->device)}).toTensor().cpu();
        TORCH_CHECK(audio.dim() == 1 && static_cast<size_t>(audio.numel()) == expected,
                    "unexpected resampled voice size");
        std::memcpy(out, audio.contiguous().const_data_ptr<float>(), expected * sizeof(float));
    });
}

// Use the same vector kernel as Tensor.sqrt(), including the wheel's MKL rounding.
API bool velody_align_sqrt(float* values, size_t count, Error* error) noexcept {
    return attempt(error, [&] {
        at::from_blob(values, {static_cast<int64_t>(count)}, at::kFloat).sqrt_();
    });
}

// The root of the mean square of every hop, on the card: its sums are in another order than the processor's.
API bool velody_align_loudness(const float* wave, size_t rows, size_t hop, float* out, Error* error) noexcept {
    return attempt(error, [&] {
        const auto n = static_cast<int64_t>(rows), step = static_cast<int64_t>(hop);
        auto x = samples(wave, n * step).to(place(true)).reshape({n, step});
        at::from_blob(out, {n}, at::kFloat).copy_(x.pow(2).mean(1).sqrt());
    });
}

// Called after the timing code has hushed the log scores.
API bool velody_align_exp(Ear* model, const float* log, size_t count, float* prob, float* unlikely, Error* error) noexcept {
    return attempt(error, [&] {
        at::from_blob(prob, {static_cast<int64_t>(count)}, at::kFloat).copy_(samples(log, count).to(model->device).exp());
        *unlikely = at::full({1}, -7.0, at::TensorOptions(at::kFloat).device(model->device)).exp().item<float>();
    });
}
