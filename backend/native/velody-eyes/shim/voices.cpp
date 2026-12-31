// The voice model of tools/podcast/voices.py on the card: `TorchBackend.generate` and `CodecDecoder.decode` of libra_tts.
#include <ATen/cuda/CUDAGraph.h>
#include <c10/core/CachingDeviceAllocator.h>
#include <c10/core/StreamGuard.h>
#include <c10/cuda/CUDAFunctions.h>
#include <c10/cuda/CUDAStream.h>
#include <torch/csrc/jit/runtime/graph_executor.h>
#include <torch/script.h>

#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <deque>
#include <memory>
#include <string>
#include <vector>

namespace {
using torch::jit::Module;
using List = c10::List<at::Tensor>;

// What config.json says of the model.
struct Shape {
    int64_t layers, kv, side, hidden, vocab, near_layers, near_kv, near_side, groups, window, frame;
};

// Everything one frame of `count` utterances reads and changes, of a fixed size, and the frame itself as one launch on the card.
struct Frame {
    int64_t count, room;
    List keys, values, near_keys, near_values;
    at::Tensor h, seen, seed, turn, pos, codes, eos, places;
    std::unique_ptr<at::cuda::CUDAGraph> graph;
};

struct Voices {
    Module speaker, sounder;
    Shape shape;
    at::Device device;
    // As many as the original keeps.
    std::deque<std::unique_ptr<Frame>> frames;

    Voices(const std::string& dir, const Shape& shape)
        : speaker(torch::jit::load(dir + "/speaker.pt")), sounder(torch::jit::load(dir + "/sounder.pt")), shape(shape), device((*speaker.buffers().begin()).device()) {
        speaker.eval();
        sounder.eval();
    }

    at::Tensor there(void* data, at::IntArrayRef sizes, at::ScalarType type) const {
        return at::from_blob(data, sizes, type).to(device);
    }

    void step(Frame& f) {
        speaker.get_method("step")({f.h, f.seen, f.seed, f.turn, f.pos, f.codes, f.eos, f.places, f.keys, f.values, f.near_keys, f.near_values});
    }

    Frame& frame(int64_t count, int64_t room) {
        auto known = std::find_if(frames.begin(), frames.end(), [&](const auto& f) { return f->count == count && f->room == room; });
        if (known != frames.end()) {
            std::rotate(known, known + 1, frames.end());
            return *frames.back();
        }
        while (frames.size() >= 2) frames.pop_front();
        const auto real = at::TensorOptions(device).dtype(at::kBFloat16), whole = real.dtype(at::kLong), yes = real.dtype(at::kBool);
        auto rows = [&](int64_t layers, at::IntArrayRef sizes) {
            List all;
            for (int64_t n = 0; n < layers; n++) all.push_back(at::zeros(sizes, real));
            return all;
        };
        const auto& s = shape;
        auto made = std::make_unique<Frame>(Frame{
            count, room, rows(s.layers, {count, s.kv, room, s.side}), rows(s.layers, {count, s.kv, room, s.side}),
            rows(s.near_layers, {count, s.near_kv, s.groups, s.near_side}), rows(s.near_layers, {count, s.near_kv, s.groups, s.near_side}),
            at::zeros({count, s.hidden}, real), at::zeros({count, s.vocab}, yes), at::zeros({count}, whole), at::zeros({count}, whole), at::zeros({count}, whole),
            at::zeros({count, s.groups}, whole), at::zeros({count}, yes), at::arange(room, whole), std::make_unique<at::cuda::CUDAGraph>()});
        c10::cuda::device_synchronize();
        {
            c10::StreamGuard side(c10::cuda::getStreamFromPool().unwrap());
            // the kernels are chosen before they are recorded
            for (int n = 0; n < 2; n++) step(*made);
            c10::cuda::device_synchronize();
        }
        at::getDeviceAllocator(at::kCUDA)->emptyCache();
        {
            c10::StreamGuard side(c10::cuda::getStreamFromPool().unwrap());
            made->graph->capture_begin();
            step(*made);
            made->graph->capture_end();
        }
        frames.push_back(std::move(made));
        return *frames.back();
    }

    // The prompts stand one after the other. `codes` takes `most` frames for each of them.
    void speak(int64_t count, const int64_t* lengths, const int64_t* text, const int64_t* codec, const uint8_t* codec_real, const int64_t* seeds, const int64_t* caps,
               int64_t most, int16_t* codes, int64_t* made) {
        const int64_t longest = *std::max_element(lengths, lengths + count);
        int64_t end = 0;
        for (int64_t n = 0; n < count; n++) end = std::max(end, lengths[n] + std::min(caps[n], most));
        Frame& f = frame(count, (end + 1 + 255) / 256 * 256);
        auto words = at::zeros({count, longest}, at::kLong), marks = at::zeros({count, longest}, at::kLong);
        auto words_real = at::zeros({count, longest}, at::kBool), marks_real = at::zeros({count, longest}, at::kBool);
        std::vector<int64_t> last(count), at(lengths, lengths + count), turn(count, 0), pos(count), key(count);
        for (int64_t n = 0; n < count; n++) {
            const int64_t length = lengths[n];
            std::copy_n(text, length, words.data_ptr<int64_t>() + n * longest);
            std::copy_n(codec, length, marks.data_ptr<int64_t>() + n * longest);
            std::fill_n(words_real.data_ptr<bool>() + n * longest, length, true);
            std::transform(codec_real, codec_real + length, marks_real.data_ptr<bool>() + n * longest, [](uint8_t one) { return one != 0; });
            text += length, codec += length, codec_real += length;
            last[n] = length - 1;
            key[n] = seeds[n] & 0xFFFFFFFF;
        }
        auto row = [&](std::vector<int64_t>& all) { return at::from_blob(all.data(), {count}, at::kLong); };
        words_real = words_real.to(device);
        f.h.copy_(speaker.get_method("read")({words.to(device), words_real, marks.to(device), marks_real.to(device), words_real, row(last).to(device), f.keys, f.values}).toTensor());
        f.seen.zero_();
        f.seed.copy_(row(key));
        std::vector<bool> active(count, true);
        std::fill_n(made, count, 0);
        while (std::find(active.begin(), active.end(), true) != active.end()) {
            for (int64_t n = 0; n < count; n++) pos[n] = active[n] ? at[n] : 0;
            f.turn.copy_(row(turn));
            f.pos.copy_(row(pos));
            f.graph->replay();
            auto said = f.codes.cpu(), eos = f.eos.cpu();
            for (int64_t n = 0; n < count; n++) {
                if (!active[n]) continue;
                if (eos.data_ptr<bool>()[n]) {
                    active[n] = false;
                    continue;
                }
                const int64_t* from = said.data_ptr<int64_t>() + n * shape.groups;
                std::transform(from, from + shape.groups, codes + (n * most + made[n]) * shape.groups, [](int64_t code) { return static_cast<int16_t>(code); });
                made[n]++;
                turn[n]++;
                if (turn[n] >= std::min(caps[n], most)) active[n] = false;
                if (active[n]) at[n]++;
            }
        }
    }

    void sound(const int16_t* codes, int64_t count, float* out) {
        constexpr int64_t CHUNK = 48;
        auto all = at::from_blob(const_cast<int16_t*>(codes), {1, count, shape.groups}, at::kShort).to(at::kLong).clamp_min(0).to(device);
        const auto cos = sounder.attr("cos").toTensor(), sin = sounder.attr("sin").toTensor();
        std::vector<at::Tensor> first;
        for (int64_t n = 0; sounder.hasattr("first" + std::to_string(n)); n++) first.push_back(sounder.attr("first" + std::to_string(n)).toTensor());
        std::vector<c10::IValue> kept(first.begin(), first.end());
        auto state = c10::ivalue::Tuple::create(std::move(kept));
        for (int64_t from = 0; from < count; from += CHUNK) {
            const int64_t till = std::min(count, from + CHUNK);
            // a frame hears itself and the window before it, but nothing before the first
            auto at = at::arange(from, till, at::kLong).unsqueeze(1), heard = at::arange(from - (shape.window - 1), till, at::kLong).unsqueeze(0);
            auto mask = (heard >= 0) & (heard <= at) & (heard > at - shape.window);
            auto told = sounder.forward({all.slice(1, from, till), state, cos.slice(0, from, till), sin.slice(0, from, till), mask.to(device)}).toTuple();
            auto wave = told->elements().at(0).toTensor()[0].to(at::kFloat).cpu().contiguous();
            TORCH_CHECK(wave.numel() == (till - from) * shape.frame);
            std::memcpy(out + from * shape.frame, wave.data_ptr<float>(), wave.nbytes());
            state = told->elements().at(1).toTuple();
        }
    }
};

template <typename Work>
int32_t tried(Work work) noexcept {
    try {
        c10::InferenceMode guard;
        // Fused kernels of the card round other than the single operations of the eager model. This holds for one thread.
        torch::jit::GraphOptimizerEnabledGuard fused(false);
        work();
        return 0;
    } catch (const std::exception& e) {
        // no words of the caller are in these
        std::fprintf(stderr, "voices: %.300s\n", e.what());
    } catch (...) {
    }
    return 1;
}
} // namespace

#define API extern "C" __attribute__((visibility("default")))

API Voices* velody_voices_open(const char* dir, const Shape* shape) noexcept {
    Voices* made = nullptr;
    tried([&] { made = new Voices(dir, *shape); });
    return made;
}

API void velody_voices_close(Voices* voices) noexcept {
    delete voices;
}

API int32_t velody_voices_speak(Voices* voices, int64_t count, const int64_t* lengths, const int64_t* text, const int64_t* codec, const uint8_t* codec_real,
                                const int64_t* seeds, const int64_t* caps, int64_t most, int16_t* codes, int64_t* made) noexcept {
    return tried([&] { voices->speak(count, lengths, text, codec, codec_real, seeds, caps, most, codes, made); });
}

// `out` takes shape.frame samples for each of the `count` frames.
API int32_t velody_voices_sound(Voices* voices, const int16_t* codes, int64_t count, float* out) noexcept {
    return tried([&] { voices->sound(codes, count, out); });
}
