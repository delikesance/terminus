# Distribution binaries must be linked against distro libraries, even when
# release.sh is launched from a Nix shell. Jammy provides glibc 2.35 / GCC 11.
FROM ubuntu:22.04@sha256:b000e69a50ff940390233025e7a337fb8469b509e2334fa4d018ac30f3e18cdb

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    ca-certificates curl build-essential binutils cmake clang libclang-dev \
    pkg-config python3 glslang-tools libfontconfig1-dev libfreetype6-dev \
    libkrb5-dev libssl-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev \
    libxcb1-dev libwayland-dev libxkbcommon-dev libgl1-mesa-dev libvulkan-dev \
    && rm -rf /var/lib/apt/lists/*

ARG RUST_VERSION
ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo
ENV PATH=/opt/cargo/bin:${PATH}
# A fixed rustup-init, checked before it runs. To update, take version and sum
# from https://static.rust-lang.org/rustup/archive/<version>/<target>/.
ARG RUSTUP_VERSION=1.29.3
ARG RUSTUP_SHA256=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55
RUN curl --proto '=https' --tlsv1.2 -sSf -o /tmp/rustup-init \
        "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/x86_64-unknown-linux-gnu/rustup-init" \
    && echo "${RUSTUP_SHA256}  /tmp/rustup-init" | sha256sum -c - \
    && chmod +x /tmp/rustup-init \
    && /tmp/rustup-init -y --profile minimal --default-toolchain "${RUST_VERSION}" \
    && chmod -R a+rX /opt/rustup /opt/cargo \
    && rm /tmp/rustup-init

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends musl-tools \
    && rm -rf /var/lib/apt/lists/* \
    && rustup target add --toolchain "${RUST_VERSION}" x86_64-unknown-linux-musl \
    && chmod -R a+rX /opt/rustup

WORKDIR /work
