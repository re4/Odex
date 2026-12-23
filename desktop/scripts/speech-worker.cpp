// One isolated NeMo recognizer. Only the Odex process supplies audio over a
// private pipe. No microphone, files containing recordings or network listener.
#include <nemo_speech/asr.h>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fcntl.h>
#include <io.h>
#include <memory>
#include <string>
#include <vector>

using Stream = std::unique_ptr<nemo_speech_asr_stream, decltype(&nemo_speech_asr_stream_close)>;
using Result = std::unique_ptr<nemo_speech_asr_result, decltype(&nemo_speech_asr_result_destroy)>;

static void check(nemo_speech_asr_status status) {
    if (status != NEMO_SPEECH_ASR_OK) throw status;
}

static void read_exact(void* dest, size_t bytes) {
    if (bytes && fread(dest, 1, bytes, stdin) != bytes) throw NEMO_SPEECH_ASR_ERROR_INVALID_ARGUMENT;
}

static std::string text(nemo_speech_asr_result* result) {
    Result owner(result, nemo_speech_asr_result_destroy);
    if (!result || !nemo_speech_asr_result_alternative_count(result)) return {};
    return nemo_speech_asr_result_transcript(result, 0);
}

// Little-endian frame shared with speech.rs. Begin/append push only the new
// samples. Finish flushes lookahead. Whole decodes an independent utterance.
enum Operation : uint8_t { Begin, Append, Finish, Whole };

static void serve(nemo_speech_asr_recognizer* model) {
    Stream stream(nullptr, nemo_speech_asr_stream_close);
    uint8_t op;
    while (fread(&op, 1, 1, stdin) == 1) {
        uint8_t length;
        uint32_t count;
        read_exact(&length, sizeof length);
        read_exact(&count, sizeof count);
        if (op > Whole || length > 16 || count > 16000 * 60) return;
        std::string language(length, '\0');
        read_exact(language.data(), length);
        std::vector<int16_t> pcm(count);
        read_exact(pcm.data(), count * sizeof(int16_t));
        std::vector<float> audio(count);
        for (size_t i = 0; i < count; ++i) audio[i] = pcm[i] / 32768.0f;

        auto opts = nemo_speech_asr_recognition_options_default();
        opts.language_code = language.c_str();
        opts.enable_automatic_punctuation = true;
        opts.interim_results = op != Whole;
        // Bias both sides of common one-word greetings equally. The audio
        // still determines which word wins, and either can be absent.
        const char* words[] = { "Odex", "Odive", "Hi", "Bye" };
        const bool brief = op == Whole && count <= 32000;
        const nemo_speech_asr_speech_context vocab{sizeof(vocab), words, brief ? 4u : 2u, brief ? 1.5f : 2.0f};
        if (language == "auto" || language.rfind("en-", 0) == 0) {
            opts.speech_contexts = &vocab;
            opts.speech_context_count = 1;
        }
        std::string transcript;
        if (op == Whole) {
            nemo_speech_asr_result* result = nullptr;
            check(nemo_speech_asr_recognize_f32(model, &opts, audio.data(), count, 16000, &result));
            transcript = text(result);
        } else {
            if (op == Begin) {
                stream.reset();
                nemo_speech_asr_stream* next = nullptr;
                check(nemo_speech_asr_streaming_recognize(model, &opts, &next));
                stream.reset(next);
            }
            if (!stream) return;
            if (count) check(nemo_speech_asr_stream_push_f32(stream.get(), audio.data(), count, 16000));
            if (op == Finish) check(nemo_speech_asr_stream_finish(stream.get()));
            for (;;) {
                nemo_speech_asr_result* result = nullptr;
                check(nemo_speech_asr_stream_next(stream.get(), &result));
                if (!result) break;
                transcript = text(result);
            }
            if (op == Finish) stream.reset();
        }
        const auto size = static_cast<uint32_t>(transcript.size());
        if (fwrite(&size, sizeof size, 1, stdout) != 1 ||
            fwrite(transcript.data(), 1, size, stdout) != size || fflush(stdout)) return;
    }
}

int main(int argc, char** argv) {
    if (argc != 3) return 1;
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
    const nemo_speech_asr_backend_config backend{sizeof(backend), !strcmp(argv[1], "vulkan") ? 0 : -1};
    const nemo_speech_asr_model_config file{sizeof(file), argv[2], nullptr};
    // 320 ms of context. The WebView owns pause detection, so internal endpointing
    // must not split a phrase. Single-user inference needs no dynamic batching.
    const nemo_speech_asr_streaming_config streaming{sizeof(streaming), 0.16f, 1.92f, 1.92f, 3};
    const nemo_speech_asr_endpointing_config endpoint{sizeof(endpoint), false, false, 0};
    nemo_speech_asr_batching_config batching{};
    batching.size = sizeof(batching);
    nemo_speech_asr_recognizer_config cfg{};
    cfg.size = sizeof(cfg);
    cfg.backend = &backend;
    cfg.model = &file;
    cfg.streaming = &streaming;
    cfg.endpointing = &endpoint;
    cfg.batching = &batching;
    nemo_speech_asr_recognizer* model = nullptr;
    if (nemo_speech_asr_create(&cfg, &model) != NEMO_SPEECH_ASR_OK) return 2;
    try {
        serve(model);
    } catch (nemo_speech_asr_status) {
        nemo_speech_asr_destroy(model);
        return 3;
    }
    nemo_speech_asr_destroy(model);
    return 0;
}
