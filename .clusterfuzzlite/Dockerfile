# ClusterFuzzLite's (and OSS-Fuzz's) build of the fuzz targets in fuzz/: their Rust image, with
# a nightly Rust and cargo-fuzz, pinned by digest (Dependabot moves it). build.sh does the build.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:3f35ec0cc553e88fc93f2b4c3a10a49b2cbd16ee93b63c1bab088ad17737ed87
COPY . $SRC/ductus
WORKDIR $SRC/ductus
COPY .clusterfuzzlite/build.sh $SRC/
