#!/usr/bin/env bash
set -euo pipefail

case "$RELEASE_TARGET" in
  x86_64-unknown-linux-gnu) system=linux; arch=x86_64; package_arch=amd64 ;;
  aarch64-unknown-linux-gnu) system=linux; arch=aarch64; package_arch=arm64 ;;
  x86_64-apple-darwin) system=macos; arch=x86_64 ;;
  aarch64-apple-darwin) system=macos; arch=aarch64 ;;
  x86_64-pc-windows-msvc) system=windows; arch=x86_64 ;;
  *) echo "::error::No Toha release build for $RELEASE_TARGET"; exit 1 ;;
esac

if [[ "$system" == windows ]]; then
  OUTPUT_DIRECTORY="$(cygpath -u "$OUTPUT_DIRECTORY")"
fi
mkdir -p "$OUTPUT_DIRECTORY"
output="$(cd "$OUTPUT_DIRECTORY" && pwd -P)"
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT
mkdir "$scratch/stage"

version="$(sed -nE 's/^version = "([^"]+)"/\1/p' Cargo.toml | head -1)"
[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]
case "$REHEARSAL" in
  true)
    # Building from a source archive makes build.rs use the manifest version.
    mkdir "$scratch/source"
    git archive HEAD | tar -xf - -C "$scratch/source"
    cd "$scratch/source"
    ;;
  false)
    [[ "$GITHUB_REF_TYPE" == tag && "$GITHUB_REF_NAME" == "$version" ]]
    ;;
  *) echo '::error::rehearsal must be true or false'; exit 1 ;;
esac

binary="target/$RELEASE_TARGET/release/toha"
if [[ "$system" == linux ]]; then
  LIBCURL_NO_PKG_CONFIG=1 LIBZ_SYS_STATIC=1 \
    cargo zigbuild --release --locked --target "$RELEASE_TARGET.2.17"
  python3 scripts/release/verify-linux-elf.py "$binary"
else
  cargo build --release --locked --target "$RELEASE_TARGET"
fi

stem="toha_${version}_${system}_${arch}"
if [[ "$system" == windows ]]; then
  bash scripts/release/verify-windows-imports.sh "$binary.exe"
  cp "$binary.exe" "$scratch/stage/toha.exe"
  (cd "$scratch/stage" && 7z a "$output/$stem.zip" toha.exe)
else
  cp "$binary" "$scratch/stage/toha"
  if [[ "$system" == linux ]]; then
    cp LICENSE README.md "$scratch/stage/"
  fi
  tar -C "$scratch/stage" -czf "$output/$stem.tar.gz" .
fi

if [[ "$system" == linux ]]; then
  go install github.com/goreleaser/nfpm/v2/cmd/nfpm@v2.47.0
  nfpm="$(go env GOPATH)/bin/nfpm"
  config="$PWD/scripts/release/nfpm.yml"
  cd "$scratch/stage"
  for format in deb rpm; do
    RELEASE_VERSION="$version" PACKAGE_ARCH="$package_arch" \
      "$nfpm" package --config "$config" --packager "$format" --target "$output/$stem.$format"
  done
fi
