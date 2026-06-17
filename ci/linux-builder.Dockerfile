# Pre-baked Linux build image for the desktop Tauri release jobs
# (build:linux-packages, build:linux-appimage).
#
# WHY: those jobs run tag-only and frequently land on the ephemeral autoscale
# DO runner, which starts every job with a COLD cargo cache → a ~24m release
# compile of the whole dependency graph, every release. Local runner caching
# can't fix an ephemeral runner. This image bakes:
#   1. the system deps + node + rust + cargo-tauri (the slow before_script), and
#   2. all Rust *dependencies* pre-compiled for the release profile, via
#      cargo-chef — so they live in the image, pulled from the shared registry,
#      and even the throwaway DO runner starts warm.
# The CI job copies the baked target/ into $CI_PROJECT_DIR/target (same as a
# warm cache restore) and only compiles the workspace crates + final binary.
#
# Rebuild + push (CI does this automatically when this file or Cargo.lock
# changes — see build:ci-linux-image in .gitlab-ci.yml):
#   docker build -f ci/linux-builder.Dockerfile -t gitlab.futo.org:5050/futo-notes/futo-notes/ci/linux-builder:latest .
#   docker push gitlab.futo.org:5050/futo-notes/futo-notes/ci/linux-builder:latest

# ── base: ubuntu 22.04 (glibc 2.35 floor, matches the release jobs) + toolchain ──
FROM ubuntu:22.04 AS base
ENV DEBIAN_FRONTEND=noninteractive \
    CARGO_HOME=/usr/local/cargo \
    RUSTUP_HOME=/usr/local/rustup \
    PATH=/usr/local/cargo/bin:/usr/bin:/bin:/usr/local/bin
# System deps = union of .setup-linux-deps + the linux build before_script.
RUN apt-get update && apt-get install -y --no-install-recommends \
      curl ca-certificates build-essential git file pkg-config unzip \
      libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev \
      librsvg2-dev libfuse2 libssl-dev patchelf xdg-utils \
    && rm -rf /var/lib/apt/lists/*
# Node 22 + pnpm (corepack) — matches .gitlab-ci.yml's pinned pnpm.
RUN curl -fsSL https://deb.nodesource.com/setup_22.x | bash - \
    && apt-get install -y --no-install-recommends nodejs \
    && rm -rf /var/lib/apt/lists/* \
    && corepack enable \
    && corepack prepare pnpm@10.29.2 --activate
# Rust stable (minimal profile) + cargo-chef + tauri-cli. The CI job reuses this
# exact baked toolchain, so dependency fingerprints from the cook below match.
RUN curl https://sh.rustup.rs -sSf | sh -s -- -y --default-toolchain stable --profile minimal \
    && cargo install cargo-chef --locked \
    && (curl -L --proto '=https' --tlsv1.2 -sSf https://raw.githubusercontent.com/cargo-bins/cargo-binstall/main/install-from-binstall-release.sh | bash \
        && cargo binstall tauri-cli --no-confirm --locked)

# ── planner: distill the dependency graph into recipe.json ──
# Uses the full source but only reads Cargo.toml/Cargo.lock manifests.
FROM base AS planner
WORKDIR /app
COPY . .
RUN cargo chef prepare --recipe-path /recipe.json

# ── builder: cook (compile) all dependencies for the release profile ──
# CARGO_TARGET_DIR is an absolute, repo-independent path so the cooked rlibs
# are reusable no matter where the CI job checks the source out.
FROM base AS builder
ENV CARGO_TARGET_DIR=/opt/cargo-cache/target
WORKDIR /app
COPY --from=planner /recipe.json /recipe.json
RUN cargo chef cook --release --recipe-path /recipe.json \
    && rm -rf /app
# /opt/cargo-cache/target now holds every compiled dependency; /usr/local/cargo
# holds the matching registry sources. The CI job copies target/ into place.
WORKDIR /builds
