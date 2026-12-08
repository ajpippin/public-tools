# syntax=docker/dockerfile:1
# Builds one tool for Linux amd64, Linux arm64 and macOS (universal), for
# `make cross`. Everything compiles on the builder's own platform and
# cross-compiles to each target with cargo-zigbuild, so nothing runs under
# emulation. The Linux binaries are static (musl).
ARG ZIGBUILD_IMAGE=ghcr.io/rust-cross/cargo-zigbuild:latest

FROM --platform=$BUILDPLATFORM ${ZIGBUILD_IMAGE} AS build
ARG TOOL
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl \
    aarch64-apple-darwin x86_64-apple-darwin
WORKDIR /src
COPY . .
# .git is copied too, so that the tools' build.rs can read the commit and tags.
RUN test -n "$TOOL" \
 && git config --global --add safe.directory /src \
 && cargo zigbuild --release --locked --manifest-path "$TOOL/Cargo.toml" \
      --target x86_64-unknown-linux-musl \
      --target aarch64-unknown-linux-musl \
      --target universal2-apple-darwin \
 && mkdir /out \
 && cp "$TOOL/target/x86_64-unknown-linux-musl/release/$TOOL" "/out/$TOOL-linux-amd64" \
 && cp "$TOOL/target/aarch64-unknown-linux-musl/release/$TOOL" "/out/$TOOL-linux-arm64" \
 && cp "$TOOL/target/universal2-apple-darwin/release/$TOOL" "/out/$TOOL-macos-universal"

# Only the binaries leave the build, through --output type=local.
FROM scratch
COPY --from=build /out/ /
USER 65534:65534
