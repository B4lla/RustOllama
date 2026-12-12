"""Pinned synthetic GGUF generator, extracted from the F20 laboratory fixture."""
import numpy as np
from gguf import GGUFWriter

COMMIT = "1579b02545274244eb159d204218d8dfab37baf0"


def synthetic_model(path):
    alphabet = list(range(33, 127)) + list(range(161, 173)) + list(range(174, 256))
    letters = list(alphabet)
    original = set(alphabet)
    for value in range(256):
        if value not in original:
            letters.append(256 + len(alphabet) - len(original))
            alphabet.append(value)
    encoding = dict(zip(alphabet, map(chr, letters), strict=True))
    tokens = ["<|bos|>", "<|eos|>"] + [encoding[i] for i in range(256)] + ["ab"]

    writer = GGUFWriter(path, "llama")
    writer.add_name("Synthetic F20 two-process fixture")
    writer.add_file_type(0)
    writer.add_context_length(256)
    writer.add_embedding_length(32)
    writer.add_block_count(2)
    writer.add_feed_forward_length(64)
    writer.add_head_count(4)
    writer.add_head_count_kv(4)
    writer.add_rope_dimension_count(8)
    writer.add_layer_norm_rms_eps(1e-5)
    writer.add_tokenizer_model("gpt2")
    writer.add_tokenizer_pre("gpt-2")
    writer.add_token_list(tokens)
    writer.add_token_types([3, 3] + [1] * (len(tokens) - 2))
    writer.add_token_merges(["a b"])
    writer.add_bos_token_id(0)
    writer.add_eos_token_id(1)
    writer.add_add_bos_token(False)

    writer.add_tensor("token_embd.weight", np.ones((len(tokens), 32), dtype=np.float32))
    writer.add_tensor("output_norm.weight", np.ones(32, dtype=np.float32))
    output = np.zeros((len(tokens), 32), dtype=np.float32)
    output[tokens.index("a")] = 1
    writer.add_tensor("output.weight", output)
    rng = np.random.default_rng(42)
    for layer in range(2):
        for norm in ("attn_norm", "ffn_norm"):
            writer.add_tensor(f"blk.{layer}.{norm}.weight", np.ones(32, dtype=np.float32))
        for name, shape in (
            ("attn_q", (32, 32)), ("attn_k", (32, 32)), ("attn_v", (32, 32)),
            ("attn_output", (32, 32)), ("ffn_gate", (64, 32)), ("ffn_up", (64, 32)),
            ("ffn_down", (32, 64)),
        ):
            writer.add_tensor(f"blk.{layer}.{name}.weight",
                              rng.standard_normal(shape, dtype=np.float32) * np.float32(.05))
    writer.write_header_to_file()
    writer.write_kv_data_to_file()
    writer.write_tensors_to_file(progress=False)
    writer.close()
