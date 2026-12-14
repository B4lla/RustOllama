// Fixed offline libllama bridge. Build only against the pinned API in the ADR.
// No shell, listener, chat template, tools, downloads, or runtime options from
// stdin. Input: frozen UTF-8 prompt then EOF. Output: bounded F15P counters, F15G and F15U.
#include "llama.h"

#include <algorithm>
#include <array>
#include <charconv>
#include <cstdint>
#include <cstdio>
#include <limits>
#include <memory>
#include <string>
#include <string_view>
#include <csignal>
#include <sched.h>
#include <sys/prctl.h>
#include <sys/resource.h>
#include <unistd.h>

namespace {
constexpr int context = 512;
constexpr size_t max_text = 8192;
constexpr size_t max_prompt = 4096;
void quiet(ggml_log_level, const char *, void *) {}

bool write_word(uint32_t value) {
    const unsigned char b[] = {
        static_cast<unsigned char>(value), static_cast<unsigned char>(value >> 8),
        static_cast<unsigned char>(value >> 16), static_cast<unsigned char>(value >> 24)
    };
    return std::fwrite(b, 1, sizeof(b), stdout) == sizeof(b);
}

bool write_wide(uint64_t value) {
    return write_word(static_cast<uint32_t>(value))
        && write_word(static_cast<uint32_t>(value >> 32));
}

bool micros(const timeval & time, uint64_t & value) {
    if (time.tv_sec < 0 || time.tv_usec < 0 || time.tv_usec >= 1000000) return false;
    const auto seconds = static_cast<uint64_t>(time.tv_sec);
    const auto remainder = static_cast<uint64_t>(time.tv_usec);
    if (seconds > (std::numeric_limits<uint64_t>::max() - remainder) / 1000000) return false;
    value = seconds * 1000000 + remainder;
    return true;
}

bool resource_frame() {
    rusage data{};
    uint64_t user = 0, kernel = 0;
    const bool known = getrusage(RUSAGE_SELF, &data) == 0
        && micros(data.ru_utime, user) && micros(data.ru_stime, kernel)
        && kernel <= std::numeric_limits<uint64_t>::max() - user
        && data.ru_maxrss > 0
        && static_cast<uint64_t>(data.ru_maxrss) <= std::numeric_limits<uint64_t>::max() / 1024;
    // Linux ru_maxrss is in KiB. No PID, paths, output or child tree.
    const uint64_t rss = known ? static_cast<uint64_t>(data.ru_maxrss) * 1024 : 0;
    return std::fwrite("F15U", 1, 4, stdout) == 4 && write_word(known ? 1 : 0)
        && write_wide(known ? user : 0) && write_wide(known ? kernel : 0) && write_wide(rss);
}

bool progress(uint32_t phase, uint32_t prompt, uint32_t sampled) {
    return std::fwrite("F15P", 1, 4, stdout) == 4 && write_word(phase)
        && write_word(prompt) && write_word(sampled) && std::fflush(stdout) == 0;
}

bool eval(llama_context * ctx, llama_batch_ext * batch,
          const llama_token * tokens, int n, int position) {
    llama_batch_ext_clear(batch);
    for (int i = 0; i < n; ++i) {
        const int idx = llama_batch_ext_add_token(batch, 0, tokens[i]);
        if (idx < 0) return false;
        const llama_pos pos = position + i;
        llama_batch_ext_set_pos(batch, idx, &pos);
    }
    llama_batch_ext_set_output_logits(batch, n - 1, true);
    return llama_process(ctx, LLAMA_PROCESS_TYPE_DECODE, batch) == 0;
}
} // namespace

int main(int argc, char ** argv) {
    const std::string_view option = argc == 5 ? argv[4] : "";
    const bool proposal = option == "--proposal-v1";
    const bool affinity = option.substr(0, 6) == "--cpu=";
    if ((argc != 4 && !proposal && !affinity) || argv[1][0] != '/') return 2;
    int parent = 0;
    const std::string_view owner(argv[3]);
    const auto pid = std::from_chars(owner.data(), owner.data() + owner.size(), parent);
    if (pid.ec != std::errc{} || pid.ptr != owner.data() + owner.size() || parent <= 1
        || getppid() != parent || prctl(PR_SET_PDEATHSIG, SIGKILL) != 0
        || getppid() != parent) return 2;
    if (affinity) {
        const auto value = option.substr(6);
        int cpu = -1;
        const auto parsed_cpu = std::from_chars(value.data(), value.data() + value.size(), cpu);
        if (parsed_cpu.ec != std::errc{} || parsed_cpu.ptr != value.data() + value.size()
            || cpu < 0 || cpu >= CPU_SETSIZE) return 2;
        cpu_set_t set;
        CPU_ZERO(&set);
        CPU_SET(cpu, &set);
        if (sched_setaffinity(0, sizeof(set), &set) != 0
            || sched_getaffinity(0, sizeof(set), &set) != 0
            || CPU_COUNT(&set) != 1 || !CPU_ISSET(cpu, &set)) return 2;
    }
    int budget = 0;
    const std::string_view number(argv[2]);
    const auto parsed = std::from_chars(number.data(), number.data() + number.size(), budget);
    if (parsed.ec != std::errc{} || parsed.ptr != number.data() + number.size()
        || budget < 2 || budget > context) return 2;
    std::array<char, max_prompt + 1> prompt{};
    const size_t size = std::fread(prompt.data(), 1, prompt.size(), stdin);
    if (std::ferror(stdin) || size == 0 || size > max_prompt
        || std::string_view(prompt.data(), size).find('\0') != std::string_view::npos) return 2;

    if (!progress(1, 0, 0)) return 5;
    llama_log_set(quiet, nullptr);
    llama_backend_init();
    const struct Backend { ~Backend() { llama_backend_free(); } } backend;
    auto model_params = llama_model_default_params();
    model_params.n_gpu_layers = 0;
    ggml_backend_dev_t cpu_only[] = {nullptr};
    model_params.devices = cpu_only;
    model_params.load_mode = LLAMA_LOAD_MODE_NONE;
    model_params.check_tensors = true;
    const auto close_file = [](FILE * file) { std::fclose(file); };
    const std::unique_ptr<FILE, decltype(close_file)> model_file(
        std::fopen(argv[1], "rb"), close_file);
    if (!model_file) return 3;
    // The pinned API's FILE* route reads only this file, never sibling shards.
    const std::unique_ptr<llama_model, decltype(&llama_model_free)> model(
        llama_model_load_from_file_ptr(model_file.get(), model_params), llama_model_free);
    if (!model || llama_model_has_encoder(model.get()) || !llama_model_has_decoder(model.get())) return 3;
    const auto * vocab = llama_model_get_vocab(model.get());
    if (!vocab) return 3;
    std::array<llama_token, context> tokens{};
    const int n = llama_tokenize(vocab, prompt.data(), static_cast<int>(size),
                                 tokens.data(), tokens.size(), true, false);
    // Reject a too-large prompt *before* llama_process or context allocation.
    const int used_context = std::min(context, llama_model_n_ctx_train(model.get()));
    budget = std::min(budget, used_context);
    if (n <= 0 || n >= budget) return 4;
    if (!progress(2, n, 0)) return 5;
    auto params = llama_context_default_params();
    params.n_ctx = used_context;
    params.n_batch = context;
    params.n_ubatch = context;
    params.n_threads = 1;
    params.n_threads_batch = 1;
    params.offload_kqv = false;
    params.op_offload = false;
    params.no_perf = true;
    const std::unique_ptr<llama_context, decltype(&llama_free)> ctx(
        llama_init_from_model(model.get(), params), llama_free);
    if (!ctx) return 3;
    const std::unique_ptr<llama_batch_ext, decltype(&llama_batch_ext_free)> batch(
        llama_batch_ext_init(ctx.get()), llama_batch_ext_free);
    const std::unique_ptr<llama_sampler, decltype(&llama_sampler_free)> sampler(
        proposal ? llama_sampler_chain_init(llama_sampler_chain_default_params())
                 : llama_sampler_init_greedy(),
        llama_sampler_free);
    if (!batch || !sampler) return 4;
    if (proposal) {
        auto * grammar = llama_sampler_init_grammar(vocab, "root ::= [ab]", "root");
        if (!grammar) return 4;
        llama_sampler_chain_add(sampler.get(), grammar);
        auto * greedy = llama_sampler_init_greedy();
        if (!greedy) return 4;
        llama_sampler_chain_add(sampler.get(), greedy);
    }
    if (!eval(ctx.get(), batch.get(), tokens.data(), n, 0)) return 4;

    const int limit = proposal ? 1 : std::min(budget - n, 64);
    int generated = 0;
    std::string output;
    for (; generated < limit;) {
        const llama_token token = llama_sampler_sample(sampler.get(), ctx.get(), -1);
        if (token < 0) return 4;
        ++generated; // count even a sampled EOS, not just displayed pieces
        if (!progress(3, n, generated)) return 5;
        if (llama_vocab_is_eog(vocab, token)) break;
        std::array<char, max_text> piece{};
        const int count = llama_token_to_piece(vocab, token, piece.data(), piece.size(), 0, false);
        if (count < 0 || output.size() + static_cast<size_t>(count) > max_text) return 4;
        output.append(piece.data(), static_cast<size_t>(count));
        if (generated < limit && !eval(ctx.get(), batch.get(), &token, 1, n + generated - 1)) return 4;
    }
    if (output.empty() || (proposal && output != "a" && output != "b")) return 4;
    if (std::fwrite("F15G", 1, 4, stdout) != 4 || !write_word(n) || !write_word(generated)
        || !write_word(static_cast<uint32_t>(output.size()))
        || std::fwrite(output.data(), 1, output.size(), stdout) != output.size()
        || !resource_frame() || std::fflush(stdout) != 0) return 5;
    return 0;
}
