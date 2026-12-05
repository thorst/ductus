# ClusterFuzzLite's (and OSS-Fuzz's) build of the fuzz targets in fuzz/: their Rust image, with
# a nightly Rust and cargo-fuzz, pinned by digest (Dependabot moves it). build.sh does the build.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:04d8f7402b077287a508306c1c16a2eddef2bcf99f12b6bb0cf7b3e00d904b23
COPY . $SRC/ductus
WORKDIR $SRC/ductus
COPY .clusterfuzzlite/build.sh $SRC/
