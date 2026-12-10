# The Ductus engine, built once, as a container image and as Linux packages.
#   docker build -t ductus:dev .                                         the image
#   docker build --target packages --build-arg VERSION=0.6.0-dev.20261028 --output dist .
#                                              .deb, .rpm and the portable .tar.gz into dist/
# Development builds until v1.0: the project (interfaces/, ductus.yaml, ...) is mounted at
# /project, and Postgres runs elsewhere (packaging/docker/compose.yaml). See packaging/README.md.
#
# x64 or arm64: whichever machine builds it (Docker's TARGETARCH, amd64 or arm64). CI builds each
# on its own runner (an arm64 runner for arm64), never under emulation: V8 and the engine would
# take hours under QEMU. The base images are all multi-arch.
#
# Each base image is pinned by its digest (the multi-arch index's: `docker buildx imagetools
# inspect <image>`), so a rebuild of a commit uses the same bases; Dependabot (.github/
# dependabot.yml) proposes the new digest each week, which is how the image gets Debian's and
# Rocky's security fixes. CI scans the image built here (scripts/dev/scan-image.sh).

# The web UI, embedded in the binary. The same files on every machine, so built on the builder's.
FROM --platform=$BUILDPLATFORM node:24-trixie-slim@sha256:83079001d4ca6bf276035aa1c7b819b9542fc87a858a4fdc52ccc014bbf92143 AS ui
WORKDIR /src/ui
COPY ui/package.json ui/package-lock.json ./
RUN npm ci --no-audit --no-fund
COPY ui/ ./
RUN npm run build

# The engine, built on Rocky Linux 9: it then needs glibc 2.34 or later, so the same binary runs
# on RHEL 9 and its rebuilds, Ubuntu 22.04, Debian 12 and later, and in the image below (a binary
# built on a newer system wouldn't start on older ones). Stays on 9 on purpose: Rocky 10's glibc
# 2.39 would drop those systems (Dependabot is told not to propose it, .github/dependabot.yml).
FROM quay.io/rockylinux/rockylinux:9@sha256:bb5755f96bec05ff26165e779ec843d7167544be9e50770508f307019a6d05c4 AS engine
# amd64 or arm64; the names TypeScript's packages and our archive use for it (linux-x64, linux-arm64).
ARG TARGETARCH
RUN dnf install -y --setopt=install_weak_deps=False gcc gcc-c++ make perl python3 \
    && dnf clean all \
    && curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain none
ENV PATH=/root/.cargo/bin:$PATH DUCTUS_REQUIRE_UI=1 CARGO_TARGET_DIR=/target
WORKDIR /src
# The Rust named in rust-toolchain.toml (pinned), in a layer of its own: kept until the file changes.
COPY rust-toolchain.toml .
RUN rustup toolchain install && rustc --version
# cargo-auditable puts the list of crates (names and versions, a few KB) in the binary, so a scanner
# can say what any installed `ductus` is made of (docs/operate/vulnerabilities.md). The same version
# in ci.yml's `windows` job.
RUN cargo install --locked cargo-auditable@0.7.8
# TypeScript 7's compiler (`tsc` and its lib.*.d.ts), what `validate` type-checks with: pinned by
# version and SHA-256 in tsc.sh, kept until the script changes. Shipped beside the binary below.
COPY scripts/dev/tsc.sh /tmp/tsc.sh
RUN bash /tmp/tsc.sh "linux-$(bash /tmp/tsc.sh --arch "$TARGETARCH")" /typescript
COPY . .
COPY --from=ui /src/ui/dist ui/dist
RUN --mount=type=cache,target=/root/.cargo/registry \
    --mount=type=cache,target=/target \
    cargo auditable build --release --locked --bin ductus && cp /target/release/ductus /ductus

# The .deb and .rpm (nfpm, packaging/linux/nfpm.yaml). Pinned by version and digest, so a release
# can be packaged again the same way; bumped on purpose (the digest: docker buildx imagetools
# inspect ghcr.io/goreleaser/nfpm:<version>).
FROM ghcr.io/goreleaser/nfpm:v2.49.0@sha256:9ea46a59c4d055ef7071b22f3520b53e8dad98e18043b2f881b53bd7ffec634e AS package-build
ARG VERSION=0.0.0-dev
# nfpm takes Go's names (amd64, arm64), Docker's too, and writes each format's own: the .deb is
# _amd64/_arm64, the .rpm .x86_64/.aarch64.
ARG TARGETARCH
WORKDIR /src
COPY packaging/linux packaging/linux
COPY --from=engine /ductus /ductus
COPY --from=engine /typescript /typescript
ENV ARCH=${TARGETARCH} VERSION=${VERSION}
RUN mkdir /out \
    && nfpm package --config packaging/linux/nfpm.yaml --packager deb --target /out/ \
    && nfpm package --config packaging/linux/nfpm.yaml --packager rpm --target /out/

# The portable archive (ductus-<version>-linux-x64.tar.gz, or -linux-arm64): the same binary with
# TypeScript's compiler in `typescript/` beside it, the license, and the unit and settings file as
# samples; for `ductus upgrade --check` before installing, and servers without a package manager's
# access.
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0 AS archive-build
ARG VERSION=0.0.0-dev
ARG TARGETARCH
COPY scripts/dev/tsc.sh /tmp/tsc.sh
COPY --from=engine /ductus /a/ductus-${VERSION}/ductus
COPY --from=engine /typescript /a/ductus-${VERSION}/typescript
COPY LICENSE packaging/archive/README.md packaging/linux/ductus.service packaging/linux/ductus.env /a/ductus-${VERSION}/
RUN mkdir /out && tar -C /a --owner=0 --group=0 \
    -czf "/out/ductus-${VERSION}-linux-$(bash /tmp/tsc.sh --arch "$TARGETARCH").tar.gz" ductus-${VERSION}

FROM scratch AS packages
COPY --from=package-build /out/ /
COPY --from=archive-build /out/ /

# The image (the default target).
FROM debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0
# Debian's security fixes first: its images are rebuilt only every few weeks, and the digest above
# can be weeks behind a glibc fix (2026-12-09: glibc's two highs fixed by Debian, the newest
# trixie-slim still without them). Then CA certificates: TLS to receivers, APIs and databases is
# verified against the system's.
RUN apt-get update && apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends ca-certificates tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --user-group --home-dir /project --no-create-home --shell /usr/sbin/nologin ductus
COPY --from=engine /ductus /usr/local/bin/ductus
# TypeScript's compiler, where ductus looks from /usr/local/bin (`validate`, the deploy gate).
COPY --from=engine /typescript /usr/local/lib/ductus/typescript
ARG VERSION=dev
LABEL org.opencontainers.image.title="Ductus" \
      org.opencontainers.image.description="Healthcare integration engine (development build: not for production before v1.0)" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.licenses="Apache-2.0" \
      org.opencontainers.image.source="https://github.com/thorst/ductus"
USER ductus
WORKDIR /project
# Inside a container the API must listen on every address to be reachable through a published
# port; publish it to 127.0.0.1 on the host unless a TLS proxy is in front. The project is the
# working folder, /project (no DUCTUS_PROJECT: release mode is then just -e DUCTUS_RELEASES=<folder>,
# deploys apply in the engine's own process, and SIGHUP reloads: `docker kill --signal HUP`).
ENV DUCTUS_API_LISTEN=0.0.0.0:7700
EXPOSE 7700
# The engine stops cleanly on SIGTERM within DUCTUS_STOP_TIMEOUT (30 s): give `docker stop` longer
# than its default 10 s (`--time 45`, or `stop_grace_period` in compose).
STOPSIGNAL SIGTERM
ENTRYPOINT ["ductus"]
CMD ["run"]
