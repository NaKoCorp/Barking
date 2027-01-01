# Reproducible build image for barking-cli, barking-node and barking-push (static musl binaries).
# Base pinned by digest (multi-architecture index, rust 1.99.1, Alpine 3.24).
FROM rust:1.101.0-alpine3.24@sha256:35e1d77c3d3b5ba76e45a220f399bb331f6fdec5542b902bbbf76f4cd5c925ac

# The complete installed APK closure is pinned: a missing version fails the build.
COPY apk/install.sh apk/build.txt /etc/barking-apk/
RUN sh /etc/barking-apk/install.sh /etc/barking-apk/build.txt

# The image's compiler (1.99.1) is authoritative: rust-toolchain.toml is neutralized.
ENV RUSTUP_TOOLCHAIN=1.99.1
