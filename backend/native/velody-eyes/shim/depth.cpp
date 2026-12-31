#include <ATen/Parallel.h>
#include <torch/script.h>

#include <cstdint>
#include <cstring>
#include <memory>

#define API extern "C" __attribute__((visibility("default")))

API torch::jit::Module* velody_depth_open(const char* path, int32_t threads) noexcept {
    try {
        at::set_num_threads(threads);
        auto model = std::make_unique<torch::jit::Module>(torch::jit::load(path, at::kCPU));
        model->eval();
        return model.release();
    } catch (...) {
        return nullptr;
    }
}

API void velody_depth_close(torch::jit::Module* model) noexcept {
    delete model;
}

API int32_t velody_depth_predict(torch::jit::Module* model, float* pixels, int64_t h, int64_t w, float* dest) noexcept {
    try {
        c10::InferenceMode guard;
        auto input = at::from_blob(pixels, {1, 3, h, w}, at::kFloat);
        auto map = model->forward({input}).toTensor();
        if (!map.device().is_cpu() || map.scalar_type() != at::kFloat || map.sizes() != at::IntArrayRef({1, h, w})) {
            return 1;
        }
        auto contiguous = map.contiguous();
        std::memcpy(dest, contiguous.const_data_ptr<float>(), contiguous.nbytes());
        return 0;
    } catch (...) {
        return 1;
    }
}
