#!/bin/bash -eu
# The fuzz targets for ClusterFuzzLite (and OSS-Fuzz, which reads the same script): built by
# cargo-fuzz with the image's sanitizer flags into $OUT, each with its seed corpus
# (fuzz/seeds.sh) zipped beside it.
cd "$SRC/ductus"
# The image's nightly Rust, not the stable one rust-toolchain.toml pins for the engine: the
# sanitizers need nightly. (Only this container's copy; the fuzz targets build on either.)
rm -f rust-toolchain.toml
cargo fuzz build -O --fuzz-dir fuzz
release=fuzz/target/x86_64-unknown-linux-gnu/release
bash fuzz/seeds.sh "$WORK/seeds"
for target in $(cargo fuzz list --fuzz-dir fuzz); do
  cp "$release/$target" "$OUT/"
  (cd "$WORK/seeds/$target" && zip -q -r "$OUT/${target}_seed_corpus.zip" .)
done
