// SAM and the depth model of tools/stage/vectors/server.py on the card, and what it makes of their answers there.
#include <c10/core/CachingDeviceAllocator.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace {
using torch::jit::Module;

struct Models {
    Module seer, gauge;
    at::Device device;
    explicit Models(const std::string& dir)
        : seer(torch::jit::load(dir + "/seer.pt")), gauge(torch::jit::load(dir + "/gauge.pt")), device((*seer.parameters().begin()).device()) {
        seer.eval();
        gauge.eval();
    }
};

at::Tensor grown(const at::Tensor& map, int64_t high, int64_t wide) {
    return at::upsample_bilinear2d(map.unsqueeze(0), {high, wide}, false).squeeze(0);
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_vectors_open(const char* dir, char* why, size_t room) noexcept {
    try {
        return new Models(dir);
    } catch (const std::exception& e) {
        std::snprintf(why, room, "%s", e.what());
    } catch (...) {
        std::snprintf(why, room, "unknown libtorch exception");
    }
    return nullptr;
}

API void velody_vectors_close(Models* models) noexcept {
    delete models;
}

// torch.cuda.empty_cache()
API void velody_vectors_rest() noexcept {
    try {
        at::getDeviceAllocator(at::kCUDA)->emptyCache();
    } catch (...) {
    }
}

// `view` is 3 x 1008 x 1008 and read only when there are names. A name is 32 tokens of `ids`, `real` where they are not there to fill it up.
// `near` is 3 x rows x columns. The masks of all names, at most `most` of high x wide bytes, are written one after the other, those of name n being counts[n];
// `map` takes 0 for the farthest and 1 for the nearest pixel.
API int32_t velody_vectors_look(Models* models, float* view, int64_t* ids, int64_t* real, int64_t names, float* near, int64_t rows, int64_t columns,
                                int64_t high, int64_t wide, int64_t most, int64_t* counts, uint8_t* masks, float* map) noexcept {
    try {
        c10::InferenceMode guard;
        // Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
        torch::jit::GraphOptimizerEnabledGuard fused(false);
        std::vector<at::Tensor> kinds;
        if (names > 0) {
            auto pixels = at::from_blob(view, {1, 3, 1008, 1008}, at::kFloat).to(models->device, at::kBFloat16);
            auto seen = models->seer.get_method("see")({pixels}).toTuple();
            for (int64_t n = 0; n < names; n++) {
                auto words = [&](int64_t* all) { return at::from_blob(all + 32 * n, {1, 32}, at::kLong).to(models->device); };
                const bool full = std::all_of(real + 32 * n, real + 32 * (n + 1), [](int64_t one) { return one != 0; });
                auto told = models->seer.get_method(full ? "find_full" : "find")({seen->elements().at(0), seen->elements().at(1), words(ids), words(real)}).toTuple();
                // post_process_instance_segmentation
                auto scores = told->elements().at(0).toTensor().sigmoid() * told->elements().at(1).toTensor().sigmoid();
                auto found = told->elements().at(2).toTensor().sigmoid()[0].index({scores[0] > 0.5});
                if (found.size(0) > 0) found = grown(found, high, wide);
                kinds.push_back(found > 0.5);
            }
        }
        auto all = [&] {
            int64_t sum = 0;
            for (const auto& kind : kinds) sum += kind.size(0);
            return sum;
        };
        while (all() > most) {
            auto kind = std::max_element(kinds.begin(), kinds.end(), [](const auto& a, const auto& b) { return a.size(0) < b.size(0); });
            TORCH_CHECK(kind->size(0) > 1, "too many names");
            *kind = kind->any(0, true);
        }
        for (size_t n = 0; n < kinds.size(); n++) {
            counts[n] = kinds[n].size(0);
            if (counts[n] == 0) continue;
            auto bytes = kinds[n].to(at::kByte).cpu().contiguous();
            TORCH_CHECK(bytes.sizes() == at::IntArrayRef({counts[n], high, wide}));
            std::memcpy(masks, bytes.data_ptr<uint8_t>(), bytes.nbytes());
            masks += bytes.nbytes();
        }
        auto depth = grown(models->gauge.forward({at::from_blob(near, {1, 3, rows, columns}, at::kFloat).to(models->device)}).toTensor(), high, wide)[0];
        depth = (depth - depth.min()) / (depth.max() - depth.min()).clamp(1e-6);
        depth = depth.cpu().contiguous();
        TORCH_CHECK(depth.scalar_type() == at::kFloat && depth.sizes() == at::IntArrayRef({high, wide}));
        std::memcpy(map, depth.data_ptr<float>(), depth.nbytes());
        return 0;
    } catch (const std::exception& e) {
        // no words of the caller are in these
        std::fprintf(stderr, "vectors: %.300s\n", e.what());
        return 1;
    } catch (...) {
        return 1;
    }
}
