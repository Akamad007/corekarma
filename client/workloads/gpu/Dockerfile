# Use only with the small, reviewed build context in README.md. BuildKit required.
FROM pytorch/pytorch@sha256:7b324d212a4450795b49edba9949b7cdc72429148a64e974334bfe5774d51385 AS runtime
COPY --chmod=0444 program.py /opt/corekarma/program.py
RUN --network=none set -eu; \
    ln -s "$(command -v python)" /opt/corekarma/python; \
    /opt/corekarma/python -I -B -c 'import torch, sys; sys.exit(0 if torch.__version__.split("+")[0] == "2.9.1" and torch.version.cuda == "12.8" else 1)'

# The shell-free base supplies glibc. Driver libraries come from per-attempt CDI.
# The digest is the linux/amd64 manifest.
FROM gcr.io/distroless/base-debian13@sha256:b3ad66008b92865440cee1e6b792346619808497651ae660567e41b99a59514e AS vector-base
# Keep the reviewed filesystem and define the execution metadata here.
FROM scratch AS vector-add
COPY --from=vector-base / /
COPY --chmod=0555 vector-cuda /opt/corekarma/vector-cuda
COPY --chmod=0444 vector-sm89.cubin vector-sm120.cubin /opt/corekarma/
COPY --chmod=0555 vector-add /work/vector-add
USER 65532:65532
WORKDIR /tmp
ENTRYPOINT ["/work/vector-add"]

FROM runtime AS inference
COPY --chmod=0444 model/config.json model/tokenizer.json model/model.safetensors /opt/model/
RUN --network=none --mount=type=bind,source=review,target=/review \
    set -eu; \
    cd /opt/model; \
    test "$(wc -l < /review/model.sha256)" -eq 3; \
    for file in config.json tokenizer.json model.safetensors; do \
        grep -Fqx "$(sha256sum "$file")" /review/model.sha256; \
    done; \
    /opt/corekarma/python -I -B -m pip --isolated install --disable-pip-version-check \
        --no-index --no-cache-dir --only-binary=:all: --require-hashes \
        --find-links=/review/wheels -r /review/requirements.txt; \
    /opt/corekarma/python -I -B -m pip check; \
    /opt/corekarma/python -I -B -c 'import torch; from transformers import BertModel, BertConfig; from safetensors.torch import load_file; from tokenizers import Tokenizer; assert torch.__version__.split("+")[0] == "2.9.1" and torch.version.cuda == "12.8"'

# Drop inherited CMD, VOLUME and NVIDIA_VISIBLE_DEVICES metadata.
FROM scratch AS embeddings
COPY --from=inference / /
COPY --chmod=0555 embeddings /work/embeddings
USER 65532:65532
WORKDIR /tmp
ENTRYPOINT ["/work/embeddings"]
