# ClusterFuzzLite's (and OSS-Fuzz's) build of the fuzz targets in fuzz/: their Rust image, with
# a nightly Rust and cargo-fuzz, pinned by digest (Dependabot moves it). build.sh does the build.
FROM gcr.io/oss-fuzz-base/base-builder-rust:v1@sha256:7b4e08f06ddb4aa715002abe8c24253d6304b52536ac027cd245134fafb44d37
COPY . $SRC/ductus
WORKDIR $SRC/ductus
COPY .clusterfuzzlite/build.sh $SRC/
