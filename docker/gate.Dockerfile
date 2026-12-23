# Runtime image of barking-gate, the admission gate (anti-abuse spec §8): the
# static musl binary of a release, alone on an empty base (no shell, no libc,
# no package; the bulletin's TLS roots are built in). The build context is a
# release directory (binaries and SHA256SUMS, see scripts/repro-build.sh):
# x-release-please-start-version
#   docker build -f docker/gate.Dockerfile --build-arg VERSION=0.13.1 -t barking-gate dist
# x-release-please-end

# Preparation only (checksum, tree, ownership); nothing of it is kept. It runs
# on the build platform and never executes the binary. Base pinned by digest
# (multi-architecture index, Alpine 3.25.1).
FROM --platform=$BUILDPLATFORM alpine:3.25.1@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e AS prepare
ARG VERSION
ARG TARGETARCH
COPY . /release/
RUN set -eu; \
    [ -n "$VERSION" ] || { echo "error: --build-arg VERSION is required" >&2; exit 1; }; \
    case "$TARGETARCH" in \
      amd64) arch=x86_64 ;; \
      arm64) arch=aarch64 ;; \
      *) echo "error: unsupported architecture $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    name="barking-gate-$VERSION-$arch-unknown-linux-musl"; \
    cd /release; \
    grep "  $name\$" SHA256SUMS | sha256sum -c -; \
    mkdir -p /out/var/lib/barking-gate /out/tmp; \
    install -m 0755 "$name" /out/barking-gate; \
    chown 65532:65532 /out/var/lib/barking-gate; \
    chmod 0700 /out/var/lib/barking-gate; \
    chmod 1777 /out/tmp

FROM scratch
COPY --from=prepare /out/ /
# Unprivileged numeric user (no /etc/passwd); UDP port > 1024.
USER 65532:65532
# gate.key (seal key), node.key (the gate's identity), seeds/ (the secrets the
# day keys are derived from) and days/ (keys of earlier releases), all 0600. A
# named volume takes the ownership and mode 0700 of this directory at its
# creation.
VOLUME /var/lib/barking-gate
EXPOSE 4435/udp
ENTRYPOINT ["/barking-gate"]
# Created once with: init --data /var/lib/barking-gate --host <host> --port 4435
# [::] takes IPv4 and IPv6 alike (the relay does the same): with 0.0.0.0, the
# IPv6 packets Docker forwards to the container reach nothing.
CMD ["run", "--data", "/var/lib/barking-gate", "--listen", "[::]:4435"]
