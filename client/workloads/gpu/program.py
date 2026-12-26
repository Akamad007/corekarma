"""Fixed CUDA child process. Only the Rust recipient-encrypting wrapper is an entrypoint."""

import json
import os
import sys
import uuid

MODEL = "/opt/model"


def require_device(expected, observed):
    """Require the assigned physical UUID, even if the driver omits its GPU- prefix."""
    if not isinstance(expected, str) or not expected.startswith("GPU-"):
        raise ValueError("missing physical GPU UUID")
    device = uuid.UUID(expected[4:])
    if not device.int or expected != f"GPU-{device}":
        raise ValueError("noncanonical GPU UUID")
    actual = uuid.UUID(bytes=observed) if isinstance(observed, bytes) else str(observed)
    if str(actual).removeprefix("GPU-").lower() != str(device):
        raise RuntimeError("unexpected CUDA device")


def vector_add(artifact, elements, seed):
    # No executable input. The artifact is a bounded JSON array of two offsets.
    offsets = json.loads(artifact)
    if not (
        isinstance(offsets, list)
        and len(offsets) == 2
        and all(type(v) is int and abs(v) <= 65535 for v in offsets)
    ):
        raise ValueError("invalid vector offsets")
    if not (1 <= elements <= 1048576 and 0 <= seed <= 2**32 - 1):
        raise ValueError("vector bounds")
    import torch

    x = torch.arange(elements, dtype=torch.int64, device="cuda:0") + offsets[0] + seed
    y = torch.arange(elements, dtype=torch.int64, device="cuda:0") + offsets[1]
    z = torch.add(x, y)
    checksum = int(z.sum().item())
    expected = elements * (elements - 1 + offsets[0] + offsets[1] + seed)
    if checksum != expected:
        raise RuntimeError("GPU result check failed")
    return {"elements": elements, "sum": checksum, "device": "cuda"}


def embeddings(artifact, max_tokens):
    import torch
    from safetensors.torch import load_file
    from tokenizers import Tokenizer
    from transformers import BertConfig, BertModel

    text = artifact.decode("utf-8")
    if not (1 <= max_tokens <= 256 and len(text) <= 32768):
        raise ValueError("embedding bounds")
    # Explicit reviewed BERT implementation and tensor-only weights. No Auto
    # class, dynamic plugin, pickle loader, or remote-code discovery.
    model = BertModel(
        BertConfig.from_json_file(MODEL + "/config.json"), add_pooling_layer=False
    )
    state = load_file(MODEL + "/model.safetensors", device="cpu")
    state = {k: v for k, v in state.items() if not k.startswith("pooler.")}
    model.load_state_dict(state, strict=True)
    model.eval().to("cuda:0")
    tokenizer = Tokenizer.from_file(MODEL + "/tokenizer.json")
    # BERT's tokenizer adds two special tokens. Never subtract two from an
    # unsigned length of one. Limit the actual tensors to the signed maximum.
    tokenizer.enable_truncation(max_length=max(2, max_tokens))
    encoded = tokenizer.encode(text)
    ids = torch.tensor([encoded.ids[:max_tokens]], dtype=torch.long, device="cuda:0")
    mask = torch.tensor(
        [encoded.attention_mask[:max_tokens]], dtype=torch.long, device="cuda:0"
    )
    hidden = model(input_ids=ids, attention_mask=mask).last_hidden_state
    active = mask.unsqueeze(-1).to(hidden.dtype)
    pooled = (hidden * active).sum(dim=1) / active.sum(dim=1).clamp(min=1)
    output = torch.nn.functional.normalize(pooled, p=2, dim=1).cpu().tolist()[0]
    return {
        "model": "all-MiniLM-L6-v2",
        "revision": "1110a243fdf4706b3f48f1d95db1a4f5529b4d41",
        "embedding": output,
    }


# Private exit code consumed only by the fixed Rust wrapper. Do not expose
# exception text, device diagnostics or customer input in container logs.
CUDA_OOM_EXIT = 86


def checked_run(operation, oom_error):
    try:
        operation()
    except oom_error as error:
        # Some builds alias torch.cuda.OutOfMemoryError to torch.OutOfMemoryError.
        # A host allocation failure must never be classified as GPU pressure.
        if not str(error).startswith("CUDA out of memory."):
            raise
        raise SystemExit(CUDA_OOM_EXIT) from None


def require_sandbox():
    # Inspect local metadata only. Never try to open a socket or another GPU.
    from pathlib import Path
    import re
    import stat

    if (os.geteuid(), os.getegid()) != (65532, 65532):
        raise RuntimeError("unexpected workload identity")
    if not os.statvfs("/").f_flag & os.ST_RDONLY:
        raise RuntimeError("writable root filesystem")
    if any(
        os.path.lexists(p)
        for p in (
            "/dev/dri",
            "/dev/kfd",
            "/dev/kvm",
            "/dev/mem",
            "/run/docker.sock",
            "/var/run/docker.sock",
            "/run/containerd/containerd.sock",
        )
    ):
        raise RuntimeError("unexpected host interface")
    cards = [p for p in Path("/dev").iterdir() if re.fullmatch(r"nvidia[0-9]+", p.name)]
    if len(cards) != 1 or not stat.S_ISCHR(cards[0].lstat().st_mode):
        raise RuntimeError("expected a single NVIDIA card")
    links = Path("/proc/net/dev").read_text().splitlines()
    if len(links) < 2 or any(
        line.partition(":")[0].strip() != "lo" for line in links[2:]
    ):
        raise RuntimeError("unexpected network interface")


def main():
    import torch

    if not torch.cuda.is_available() or torch.cuda.device_count() != 1:
        raise RuntimeError("exactly one CUDA device required")
    require_device(
        os.environ.get("POOL_GPU_UUID"), torch.cuda.get_device_properties(0).uuid
    )
    data = sys.stdin.buffer.read(32769)
    if len(data) > 32768:
        raise ValueError("input byte limit")
    kind = sys.argv[1]
    with torch.inference_mode():
        if kind == "vector-add" and len(sys.argv) == 4:
            value = vector_add(data, int(sys.argv[2]), int(sys.argv[3]))
        elif kind == "embeddings" and len(sys.argv) == 3:
            value = embeddings(data, int(sys.argv[2]))
        else:
            raise ValueError("unrecognized fixed program")
    sys.stdout.write(json.dumps(value, allow_nan=False, separators=(",", ":")))


if __name__ == "__main__":
    require_sandbox()
    import torch

    checked_run(main, torch.cuda.OutOfMemoryError)
