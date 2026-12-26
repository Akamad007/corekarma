FROM rust:1.95.0-bookworm@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1 AS toolchain
WORKDIR /src
ENV RUSTUP_TOOLCHAIN=1.95.0
COPY deploy/musl-packages.sha256 deploy/
COPY scripts/install-static-toolchain.sh scripts/
RUN sh scripts/install-static-toolchain.sh

FROM toolchain AS source
ARG POOL_SOURCE_SHA256
ARG CARGO_BUILD_JOBS=2
COPY . .
RUN --network=none python3 scripts/build_inputs.py --check-context --expect "$POOL_SOURCE_SHA256"

FROM source AS provider-build
RUN --mount=type=cache,id=compute-pool-client-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=compute-pool-client-static-target,target=/src/target,sharing=locked \
    sh scripts/build-container-client.sh compute-agent

FROM source AS desktop-build
RUN --mount=type=cache,id=compute-pool-client-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=compute-pool-client-static-target,target=/src/target,sharing=locked \
    sh scripts/build-container-client.sh compute-cli

FROM scratch AS provider-artifacts
COPY --from=provider-build /export/rootfs.tar /

FROM scratch AS desktop-artifacts
COPY --from=desktop-build /export/rootfs.tar /

FROM toolchain AS provider-rootfs
RUN --mount=type=bind,from=provider-artifacts,source=/,target=/release \
    mkdir /rootfs && tar -xf /release/rootfs.tar -C /rootfs

FROM toolchain AS desktop-rootfs
RUN --mount=type=bind,from=desktop-artifacts,source=/,target=/release \
    mkdir /rootfs && tar -xf /release/rootfs.tar -C /rootfs

FROM scratch AS provider
COPY --from=provider-rootfs /rootfs/ /
USER 10001:10001
WORKDIR /state
ENTRYPOINT ["/usr/local/bin/compute-agent"]
CMD ["run", "/state", "/run/compute-pool/worker.sock"]

FROM scratch AS desktop
COPY --from=desktop-rootfs /rootfs/ /
ENV HOME=/state
USER 10001:10001
WORKDIR /state
ENTRYPOINT ["/usr/local/bin/compute-cli"]
CMD ["container-desktop"]
