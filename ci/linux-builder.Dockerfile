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
# Cook into a fixed, repo-independent path. The build jobs inherit this
# CARGO_TARGET_DIR and build IN this same dir, so the cooked rlibs are reused in
# place — no relocation, so fingerprints can't drift on a path change.
#
# The CARGO_PROFILE_RELEASE_* env vars force the cook to match the workspace's
# [profile.release] (lto=thin, codegen-units=1, panic=abort, strip=debuginfo).
# cargo-chef otherwise cooks the DEFAULT release profile, and since panic/lto/
# codegen-units are part of every crate's fingerprint, the real build (which
# reads these from Cargo.toml) would treat all cooked deps as stale and rebuild
# from scratch. env-set and manifest-set profiles produce identical fingerprints.
FROM base AS builder
ENV CARGO_TARGET_DIR=/opt/cargo-deps/target \
    CARGO_PROFILE_RELEASE_LTO=thin \
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 \
    CARGO_PROFILE_RELEASE_PANIC=abort \
    CARGO_PROFILE_RELEASE_STRIP=debuginfo
WORKDIR /app
COPY --from=planner /recipe.json /recipe.json
# Purely additive RUN (no rm) so Kaniko's snapshot reliably layers the cooked
# target/. A mixed add+delete command previously tripped Kaniko into "No files
# changed, skipping snapshotting", which dropped the cooked deps from the image.
RUN cargo chef cook --release --recipe-path /recipe.json
# /opt/cargo-deps/target now holds every release dependency compiled with the
# real profile; /usr/local/cargo holds the matching registry sources. The build
# jobs inherit CARGO_TARGET_DIR=/opt/cargo-deps/target and reuse these in place.
WORKDIR /builds
