// CPU tensor and sample-rate operations for the Beat This! frame model.
#include <soxr.h>
#include <torch/script.h>

#include <cstdio>
#include <cstring>
#include <string>

namespace {
struct Models {
    torch::jit::Module mel, beats;

    explicit Models(const std::string& dir)
        : mel(torch::jit::load(dir + "/mel.pt", at::kCPU)), beats(torch::jit::load(dir + "/beats.pt", at::kCPU)) {
        mel.eval();
        beats.eval();
    }
};

struct Error {
    char message[1024];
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
    TORCH_CHECK(t.device().is_cpu() && t.scalar_type() == at::kFloat && t.sizes() == dims, "unexpected beat model tensor");
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_beats_load(const char* directory, Error* error) noexcept {
    Models* models = nullptr;
    attempt(error, [&] { models = new Models(directory); });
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
        auto input = at::from_blob(audio, {count}, at::kFloat);
        auto mel = models->mel.forward({input}).toTensor();
        require_shape(mel, {rows, 128});
        std::memcpy(out, mel.contiguous().const_data_ptr<float>(), mel.nbytes());
    });
}

API bool velody_beats_frames(Models* models, float* mel, int64_t rows, int64_t left, int64_t right,
                             int64_t first, int64_t count, float* beats, float* bars, Error* error) noexcept {
    return attempt(error, [&] {
        auto input = at::from_blob(mel, {1, rows, 128}, at::kFloat);
        if (left || right) input = at::constant_pad_nd(input, {0, 0, left, right});
        auto pair = models->beats.forward({input}).toTuple();
        TORCH_CHECK(pair->elements().size() == 2, "expected beat and downbeat scores");
        auto copy = [&](size_t index, float* out) {
            auto scores = pair->elements()[index].toTensor();
            require_shape(scores, {1, input.size(1)});
            auto fresh = scores.narrow(1, first, count).contiguous();
            std::memcpy(out, fresh.const_data_ptr<float>(), fresh.nbytes());
        };
        copy(0, beats);
        copy(1, bars);
    });
}
