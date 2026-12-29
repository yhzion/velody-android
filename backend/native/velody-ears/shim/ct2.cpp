// What velody-ears asks of CTranslate2's Whisper, as C functions. It does what the Python binding of the same version does
// (python/cpp/whisper.cc, replica_pool.h) and nothing else: the decisions around the model are the Rust's.
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <memory>
#include <string>
#include <utility>
#include <vector>

#include <ctranslate2/models/whisper.h>

#define VELODY_C extern "C" __attribute__((visibility("default")))

namespace {

  thread_local std::string wrong;

  struct Model {
    std::unique_ptr<ctranslate2::models::Whisper> pool;
  };

  // A C++ exception must not cross into Rust: its words are kept for velody_ct2_wrong.
  template <typename Work>
  int guarded(Work work) {
    try {
      work();
      return 0;
    } catch (const std::exception& error) {
      wrong = error.what();
    } catch (...) {
      wrong = "an unknown error of CTranslate2";
    }
    return 1;
  }

}

VELODY_C const char* velody_ct2_wrong() {
  return wrong.c_str();
}

VELODY_C void* velody_ct2_load(const char* path, int cuda, int device_index, const char* compute_type, size_t threads) {
  Model* model = nullptr;
  guarded([&] {
    ctranslate2::models::ModelLoader loader(std::make_shared<ctranslate2::models::ModelFileReader>(path));
    loader.device = cuda ? ctranslate2::Device::CUDA : ctranslate2::Device::CPU;
    loader.device_indices = {device_index};
    loader.compute_type = ctranslate2::str_to_compute_type(compute_type);
    loader.num_replicas_per_device = 1;
    ctranslate2::ReplicaPoolConfig config;
    config.num_threads_per_replica = threads;
    auto made = std::make_unique<Model>();
    made->pool = std::make_unique<ctranslate2::models::Whisper>(loader, config);
    model = made.release();
  });
  return model;
}

VELODY_C void velody_ct2_free(void* model) {
  delete static_cast<Model*>(model);
}

VELODY_C int velody_ct2_multilingual(void* model) {
  return static_cast<Model*>(model)->pool->is_multilingual() ? 1 : 0;
}

VELODY_C size_t velody_ct2_mels(void* model) {
  return static_cast<Model*>(model)->pool->n_mels();
}

// `features` holds mels rows of `frames` numbers. The answer is freed with velody_ct2_drop.
VELODY_C void* velody_ct2_encode(void* model, float* features, size_t mels, size_t frames) {
  ctranslate2::StorageView* encoded = nullptr;
  guarded([&] {
    ctranslate2::StorageView given(ctranslate2::Shape{1, static_cast<ctranslate2::dim_t>(mels), static_cast<ctranslate2::dim_t>(frames)},
                                   ctranslate2::DataType::FLOAT32);
    std::memcpy(given.data<float>(), features, mels * frames * sizeof(float));
    encoded = new ctranslate2::StorageView(static_cast<Model*>(model)->pool->encode(given, false).get());
  });
  return encoded;
}

VELODY_C void velody_ct2_drop(void* encoded) {
  delete static_cast<ctranslate2::StorageView*>(encoded);
}

// The most likely language token and its probability, most likely first: at most `room` of them.
VELODY_C int velody_ct2_languages(void* model, void* encoded, void (*take)(void*, const char*, float), void* to) {
  return guarded([&] {
    auto futures = static_cast<Model*>(model)->pool->detect_language(*static_cast<ctranslate2::StorageView*>(encoded));
    for (const auto& pair : futures.at(0).get())
      take(to, pair.first.c_str(), pair.second);
  });
}

struct VelodyDecoding {
  size_t beam_size;
  float patience;
  size_t max_length;
  size_t max_initial_timestamp_index;
  float temperature;
  size_t hypotheses;
  size_t sampling_topk;
};

// The first hypothesis: its token ids (at most `room`), its score and the chance that nothing is said.
VELODY_C int velody_ct2_generate(void* model,
                                 void* encoded,
                                 const uint32_t* prompt,
                                 size_t prompt_length,
                                 const int32_t* suppressed,
                                 size_t suppressed_length,
                                 const VelodyDecoding* how,
                                 uint32_t* ids,
                                 size_t room,
                                 size_t* count,
                                 float* score,
                                 float* no_speech) {
  return guarded([&] {
    ctranslate2::models::WhisperOptions options;
    options.beam_size = how->beam_size;
    options.patience = how->patience;
    options.length_penalty = 1;
    options.repetition_penalty = 1;
    options.no_repeat_ngram_size = 0;
    options.max_length = how->max_length;
    options.sampling_topk = how->sampling_topk;
    options.sampling_temperature = how->temperature;
    options.num_hypotheses = how->hypotheses;
    options.return_scores = true;
    options.return_logits_vocab = false;
    options.return_no_speech_prob = true;
    options.max_initial_timestamp_index = how->max_initial_timestamp_index;
    options.suppress_blank = true;
    options.suppress_tokens.assign(suppressed, suppressed + suppressed_length);

    std::vector<std::vector<size_t>> prompts(1);
    prompts[0].assign(prompt, prompt + prompt_length);
    auto futures = static_cast<Model*>(model)->pool->generate(
        *static_cast<ctranslate2::StorageView*>(encoded), std::move(prompts), options);
    const auto result = futures.at(0).get();
    const auto& best = result.sequences_ids.at(0);
    if (best.size() > room)
      throw std::length_error("the answer is longer than the room for it");
    for (size_t i = 0; i < best.size(); ++i)
      ids[i] = static_cast<uint32_t>(best[i]);
    *count = best.size();
    *score = result.scores.at(0);
    *no_speech = result.no_speech_prob;
  });
}
