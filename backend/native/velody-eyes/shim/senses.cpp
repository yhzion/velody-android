// The exported graphs keep the original bfloat16 kernels, including their reductions.
#include <torch/script.h>

#include <cstdint>
#include <cstring>
#include <memory>
#include <string>

namespace {
using torch::jit::Module;

struct Models {
    Module ear, meaning;
    explicit Models(const std::string& dir)
        : ear(torch::jit::load(dir + "/ear.pt", at::kCPU)), meaning(torch::jit::load(dir + "/meaning.pt", at::kCPU)) {
        ear.eval();
        meaning.eval();
    }
};

template<class Call>
int32_t run(Call call) noexcept {
    try {
        c10::InferenceMode guard;
        call();
        return 0;
    } catch (const c10::OutOfMemoryError&) {
        return 1;
    } catch (const std::bad_alloc&) {
        return 1;
    } catch (...) {
        return 2;
    }
}

void copy(const at::Tensor& tensor, int64_t rows, int64_t width, float* dest) {
    TORCH_CHECK(tensor.device().is_cpu() && tensor.scalar_type() == at::kFloat && tensor.sizes() == at::IntArrayRef({rows, width}));
    auto values = tensor.contiguous();
    std::memcpy(dest, values.const_data_ptr<float>(), values.nbytes());
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_senses_open(const char* dir) noexcept {
    try {
        return new Models(dir);
    } catch (...) {
        return nullptr;
    }
}

API void velody_senses_close(Models* models) noexcept {
    delete models;
}

// The inputs are borrowed only for forward. Neither trusted graph modifies or retains its arguments.
API int32_t velody_senses_sound(Models* models, float* samples, int64_t frames, float* scores) noexcept {
    return run([&] {
        TORCH_CHECK(frames >= 13 && frames <= 750);
        auto wave = at::from_blob(samples, {frames * 1920}, at::kFloat);
        copy(models->ear.forward({wave}).toTensor(), frames, 9, scores);
    });
}

API int32_t velody_senses_mean(Models* models, int64_t* ids, int64_t* mask, int64_t rows, int64_t columns, float* vectors) noexcept {
    return run([&] {
        TORCH_CHECK(rows > 0 && rows <= 32 && columns > 0 && columns <= 768);
        auto tokens = at::from_blob(ids, {rows, columns}, at::kLong);
        auto attention = at::from_blob(mask, {rows, columns}, at::kLong);
        copy(models->meaning.forward({tokens, attention}).toTensor(), rows, 768, vectors);
    });
}
