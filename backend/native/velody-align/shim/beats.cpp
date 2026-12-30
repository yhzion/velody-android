// Tensor and sample-rate operations for the Beat This! frame model, on the processor or on the first card.
#include <soxr.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <cstdio>
#include <cstring>
#include <string>

namespace {
struct Models {
    at::Device device;
    torch::jit::Module mel, beats;

    Models(const std::string& dir, at::Device on)
        : device(on), mel(torch::jit::load(dir + "/mel.pt")), beats(torch::jit::load(dir + "/beats.pt")) {  // as saved: see align.cpp
        for (const auto& weight : beats.parameters()) TORCH_CHECK(weight.device() == on, "beats.pt was traced for ", weight.device());
        mel.eval();
        beats.eval();
    }
};

struct Error {
    char message[1024];
};

// Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
struct Unfused : torch::jit::GraphOptimizerEnabledGuard {
    explicit Unfused(at::Device device) : GraphOptimizerEnabledGuard(!device.is_cuda()) {}
};

template<class F>
bool attempt(Error* error, F action) noexcept {
    try {
        c10::InferenceMode guard;
        action();
        return true;
    } catch (const std::exception& e) {
        std::snprintf(error->message, sizeof(error->message), "%s", e.what());
    } catch (...) {
        std::snprintf(error->message, sizeof(error->message), "unknown beat model exception");
    }
    return false;
}

void require_shape(const at::Tensor& t, at::IntArrayRef dims) {
    TORCH_CHECK(t.sizes() == dims, "unexpected beat model tensor");
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_beats_load(const char* directory, bool cuda, Error* error) noexcept {
    Models* models = nullptr;
    attempt(error, [&] {
        models = new Models(directory, cuda ? at::Device(at::kCUDA, 0) : at::Device(at::kCPU));
    });
    return models;
}

API void velody_beats_free(Models* models) noexcept {
    delete models;
}

API bool velody_beats_resample(const float* in, size_t count, float* out, size_t capacity, size_t* used, Error* error) noexcept {
    // python-soxr defaults to HQ, but soxr_oneshot defaults to LQ.
    auto io = soxr_io_spec(SOXR_FLOAT32_I, SOXR_FLOAT32_I);
    auto quality = soxr_quality_spec(SOXR_HQ, 0);
    auto why = soxr_oneshot(44100, 22050, 1, in, count, nullptr, out, capacity, used, &io, &quality, nullptr);
    if (!why) return true;
    std::snprintf(error->message, sizeof(error->message), "%s", why);
    return false;
}

API bool velody_beats_mel(Models* models, float* audio, int64_t count, float* out, int64_t rows, Error* error) noexcept {
    return attempt(error, [&] {
        Unfused guard(models->device);
        auto input = at::from_blob(audio, {count}, at::kFloat).to(models->device);
        auto mel = models->mel.forward({input}).toTensor().to(at::kCPU, at::kFloat);
        require_shape(mel, {rows, 128});
        std::memcpy(out, mel.contiguous().const_data_ptr<float>(), mel.nbytes());
    });
}

API bool velody_beats_frames(Models* models, float* mel, int64_t rows, int64_t left, int64_t right,
                             int64_t first, int64_t count, float* beats, float* bars, Error* error) noexcept {
    return attempt(error, [&] {
        Unfused guard(models->device);
        auto input = at::from_blob(mel, {1, rows, 128}, at::kFloat).to(models->device);
        if (left || right) input = at::constant_pad_nd(input, {0, 0, left, right});
        auto pair = models->beats.forward({input}).toTuple();
        TORCH_CHECK(pair->elements().size() == 2, "expected beat and downbeat scores");
        auto copy = [&](size_t index, float* out) {
            auto scores = pair->elements()[index].toTensor();
            require_shape(scores, {1, input.size(1)});
            auto fresh = scores.narrow(1, first, count).to(at::kCPU, at::kFloat).contiguous();
            std::memcpy(out, fresh.const_data_ptr<float>(), fresh.nbytes());
        };
        copy(0, beats);
        copy(1, bars);
    });
}
