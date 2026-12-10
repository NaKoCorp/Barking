# Offline integration tests of the release scripts; no compiler, no GitHub token.
FROM alpine:3.25.0@sha256:69447917796609cfd4bc55d0e4989e311549510ca3c5ee4eb768e25dce5f78bc
COPY apk/install.sh apk/release.txt /etc/barking-apk/
RUN sh /etc/barking-apk/install.sh /etc/barking-apk/release.txt
