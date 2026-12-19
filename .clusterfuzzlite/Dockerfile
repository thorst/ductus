# ClusterFuzzLite's (and OSS-Fuzz's) build of the fuzz targets in fuzz/: their Rust image, with
# a nightly Rust and cargo-fuzz, pinned by digest (Dependabot moves it). build.sh does the build.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:3ed8bf79986e2c6b008d871c387303c9f9a01d21f92a559dc5e4ce17ea5a2ef8
COPY . $SRC/ductus
WORKDIR $SRC/ductus
COPY .clusterfuzzlite/build.sh $SRC/
