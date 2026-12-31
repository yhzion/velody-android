// The exported graphs keep the original bfloat16 kernels, including their reductions, on the device they were traced for.
#include <c10/core/CachingDeviceAllocator.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <cstdint>
#include <cstdio>
#include <cstring>
#include <memory>
#include <string>

namespace {
using torch::jit::Module;

// Loaded as they were saved. Asked for a device, load() takes the constants of a graph along, and the card reckons with a constant of
// its own other than with a plain number.
struct Models {
    Module ear, meaning;
    at::Device device;
    int64_t window;
    explicit Models(const std::string& dir)
        : ear(torch::jit::load(dir + "/ear.pt")), meaning(torch::jit::load(dir + "/meaning.pt")), device((*ear.parameters().begin()).device()),
          window(meaning.attr("window").toTensor().item<int64_t>()) {
        ear.eval();
        meaning.eval();
        rest();
    }

    // torch.cuda.empty_cache()
    void rest() const {
        if (device.is_cuda()) at::getDeviceAllocator(at::kCUDA)->emptyCache();
    }
};

template<class Call>
int32_t run(const Models& models, Call call) noexcept {
    try {
        c10::InferenceMode guard;
        // Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
        torch::jit::GraphOptimizerEnabledGuard fused(!models.device.is_cuda());
        call();
        return 0;
    } catch (const c10::OutOfMemoryError&) {
        models.rest();
        return 1;
    } catch (const std::bad_alloc&) {
        return 1;
    } catch (const std::exception& e) {
        // The interpreter of a graph throws on what its operations have thrown as a mere runtime_error with their words.
        if (std::strstr(e.what(), "CUDA out of memory") == nullptr) return 2;
        models.rest();
        return 1;
    } catch (...) {
        return 2;
    }
}

void copy(const at::Tensor& tensor, int64_t rows, int64_t width, float* dest) {
    TORCH_CHECK(tensor.scalar_type() == at::kFloat && tensor.sizes() == at::IntArrayRef({rows, width}));
    auto values = tensor.cpu().contiguous();
    std::memcpy(dest, values.const_data_ptr<float>(), values.nbytes());
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_senses_open(const char* dir, char* why, size_t room) noexcept {
    try {
        return new Models(dir);
    } catch (const std::exception& e) {
        std::snprintf(why, room, "%s", e.what());
    } catch (...) {
        std::snprintf(why, room, "unknown libtorch exception");
    }
    return nullptr;
}

API void velody_senses_close(Models* models) noexcept {
    delete models;
}

// The inputs are borrowed only for forward. Neither trusted graph modifies or retains its arguments.
API int32_t velody_senses_sound(Models* models, float* samples, int64_t frames, float* scores) noexcept {
    return run(*models, [&] {
        TORCH_CHECK(frames >= 13 && frames <= 750);
        auto wave = at::from_blob(samples, {frames * 1920}, at::kFloat).to(models->device);
        copy(models->ear.forward({wave}).toTensor(), frames, 9, scores);
    });
}

API int32_t velody_senses_mean(Models* models, int64_t* ids, int64_t* mask, int64_t rows, int64_t columns, float* vectors) noexcept {
    return run(*models, [&] {
        TORCH_CHECK(rows > 0 && rows <= 32 && columns > 0 && columns <= 768);
        auto tokens = at::from_blob(ids, {rows, columns}, at::kLong).to(models->device);
        auto attention = at::from_blob(mask, {rows, columns}, at::kLong);
        // The three ways of tools/senses/native/export.py.
        auto way = !attention.all().item<bool>() ? "padded" : columns < models->window ? "plain" : "long";
        copy(models->meaning.get_method(way)({tokens, attention.to(models->device)}).toTensor(), rows, 768, vectors);
    });
}
