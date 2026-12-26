# ClusterFuzzLite's (and OSS-Fuzz's) build of the fuzz targets in fuzz/: their Rust image, with
# a nightly Rust and cargo-fuzz, pinned by digest (Dependabot moves it). build.sh does the build.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:8a0bf96cbd755ae274d9841aa27c7d2f6fa18e5362e50c9cf304e9d6bc0ca92c
COPY . $SRC/ductus
WORKDIR $SRC/ductus
COPY .clusterfuzzlite/build.sh $SRC/
