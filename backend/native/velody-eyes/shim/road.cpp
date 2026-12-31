// The detector and the depth model of tools/eyes/server.py, and what it makes of their answers on the device they were traced for.
#include <c10/core/CachingDeviceAllocator.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <cstdint>
#include <cstdio>
#include <cstring>
#include <string>
#include <tuple>

namespace {
using torch::jit::Module;

struct Models {
    Module things, depth;
    at::Device device;
    explicit Models(const std::string& dir)
        : things(torch::jit::load(dir + "/things.pt")), depth(torch::jit::load(dir + "/depth.pt")), device((*things.parameters().begin()).device()) {
        things.eval();
        depth.eval();
    }
};
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Models* velody_road_open(const char* dir, char* why, size_t room) noexcept {
    try {
        return new Models(dir);
    } catch (const std::exception& e) {
        std::snprintf(why, room, "%s", e.what());
    } catch (...) {
        std::snprintf(why, room, "unknown libtorch exception");
    }
    return nullptr;
}

API void velody_road_close(Models* models) noexcept {
    delete models;
}

// `things` is 3 x 640 x 640 and `depth` 3 x rows x columns. Of what is found, at most `most` with a score above `sure` are written: the
// score, the label, and the corners in a picture of high x wide pixels. `map` takes the metres of every pixel of that picture.
API int64_t velody_road_see(Models* models, float* things, float* depth, int64_t rows, int64_t columns, int64_t high, int64_t wide, double sure, int64_t most,
                            float* scores, int64_t* labels, float* boxes, float* map) noexcept {
    try {
        c10::InferenceMode guard;
        // Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
        torch::jit::GraphOptimizerEnabledGuard fused(!models->device.is_cuda());
        auto told = models->things.forward({at::from_blob(things, {1, 3, 640, 640}, at::kFloat).to(models->device)}).toTuple();
        auto logits = told->elements().at(0).toTensor(), centred = told->elements().at(1).toTensor();
        // center_to_corners_format, then post_process_object_detection
        auto side = centred.unbind(-1);
        auto corners = at::stack({side.at(0) - 0.5 * side.at(2), side.at(1) - 0.5 * side.at(3), side.at(0) + 0.5 * side.at(2), side.at(1) + 0.5 * side.at(3)}, -1);
        corners = corners * at::tensor({wide, high, wide, high}, at::kLong).to(models->device).view({1, 1, 4});
        auto count = logits.size(1), classes = logits.size(2);
        auto [best, index] = at::sigmoid(logits).flatten(1).topk(count);
        auto label = at::remainder(index, classes).cpu();
        corners = corners.gather(1, at::floor_divide(index, classes).unsqueeze(-1).repeat({1, 1, 4})).cpu().contiguous();
        auto keep = (best > sure).cpu();
        best = best.cpu();
        int64_t found = 0;
        for (int64_t i = 0; i < count && found < most; i++) {
            if (!keep.data_ptr<bool>()[i]) continue;
            scores[found] = best.data_ptr<float>()[i];
            labels[found] = label.data_ptr<int64_t>()[i];
            std::memcpy(boxes + 4 * found++, corners.data_ptr<float>() + 4 * i, 4 * sizeof(float));
        }
        auto near = models->depth.forward({at::from_blob(depth, {1, 3, rows, columns}, at::kFloat).to(models->device)}).toTensor();
        near = at::upsample_bilinear2d(near.unsqueeze(0), {high, wide}, false).to(at::kFloat).cpu().contiguous();
        TORCH_CHECK(near.sizes() == at::IntArrayRef({1, 1, high, wide}));
        std::memcpy(map, near.data_ptr<float>(), near.nbytes());
        return found;
    } catch (...) {
        return -1;
    }
}
