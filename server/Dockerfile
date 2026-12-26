FROM rust:1.95.0-bookworm@sha256:6258907abe69656e41cd992e0b705cdcfabcbbe3db374f92ed2d47121282d4a1 AS base
WORKDIR /src
ENV RUSTUP_TOOLCHAIN=1.95.0

FROM base AS toolchain
COPY deploy/musl-packages.sha256 deploy/
COPY scripts/install-static-toolchain.sh scripts/
RUN sh scripts/install-static-toolchain.sh

FROM base AS source
ARG POOL_SOURCE_SHA256
COPY . .
RUN --network=none python3 scripts/build_inputs.py --check-context --expect "$POOL_SOURCE_SHA256"

FROM toolchain AS build
COPY --from=source /src/ /src/
ARG CARGO_BUILD_JOBS=2
# Precreate Docker's init and secret mount parents for strict runtime umasks.
RUN --mount=type=cache,id=compute-pool-server-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=compute-pool-server-static-target,target=/src/target,sharing=locked \
    host="$(rustc -vV | sed -n 's/^host: //p')" \
    && target="${host%-gnu}-musl" \
    && cc_target="$(printf '%s' "$target" | tr '-' '_')" \
    && linker_var="CARGO_TARGET_$(printf '%s' "$cc_target" | tr '[:lower:]' '[:upper:]')_LINKER" \
    && cargo clean --locked --release --target "$target" -p compute-server -p compute-protocol \
    && env "CC_$cc_target=musl-gcc" "AR_$cc_target=ar" "$linker_var=musl-gcc" \
      cargo rustc --locked --release --target "$target" -p compute-server --bin compute-server \
      --message-format=json-render-diagnostics -- -C link-self-contained=no -L native=/opt/compute-pool-rust-unwind \
      > /tmp/build.jsonl \
    && install -D -m 0755 "target/$target/release/compute-server" /out/rootfs/usr/local/bin/compute-server \
    && readelf -lW /out/rootfs/usr/local/bin/compute-server > /tmp/program.txt \
    && readelf -dW /out/rootfs/usr/local/bin/compute-server > /tmp/dynamic.txt \
    && ! grep -qw INTERP /tmp/program.txt \
    && ! grep -q '(NEEDED)' /tmp/dynamic.txt \
 && install -d -m 0755 -o 0 -g 0 /out/rootfs/sbin /out/rootfs/run /out/rootfs/run/secrets \
 && install -d -m 0700 -o 10001 -g 10001 /out/rootfs/state \
    && install -D -m 0644 LICENSE /out/rootfs/usr/share/doc/compute-pool/LICENSE \
    && cargo metadata --locked --format-version 1 --filter-platform "$target" > /tmp/metadata.json \
    && python3 scripts/image-evidence.py --binary /out/rootfs/usr/local/bin/compute-server --target "$target" \
      --metadata /tmp/metadata.json --messages /tmp/build.jsonl --out /out/rootfs/usr/share/doc/compute-pool \
      --rust-docs "$(rustc --print sysroot)/share/doc/rust" \
      --notice frontend-LICENSES.md=crates/compute-server/src/console/generated/server-signin.license.md \
      --notice musl-COPYRIGHT=/usr/share/doc/musl/copyright

FROM scratch
ARG POOL_SOURCE_SHA256
LABEL io.compute-pool.build-inputs-sha256="$POOL_SOURCE_SHA256" io.compute-pool.runtime=static-musl
COPY --from=build /out/rootfs/ /
USER 10001:10001
WORKDIR /state
HEALTHCHECK --interval=15s --timeout=4s --start-period=20s --retries=5 CMD ["/usr/local/bin/compute-server", "health-check", "--ca", "/state/pki/ca.pem"]
ENTRYPOINT ["/usr/local/bin/compute-server"]
CMD ["serve", "--pki", "/state/pki", "--publisher", "/run/secrets/workload_publisher", "--bind", "0.0.0.0:9443"]
