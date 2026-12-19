# Offline integration tests of the release scripts; no compiler, no GitHub token.
FROM alpine:3.25.1@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
COPY apk/install.sh apk/release.txt /etc/barking-apk/
RUN sh /etc/barking-apk/install.sh /etc/barking-apk/release.txt
