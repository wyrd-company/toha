#!/usr/bin/env bash
set -euo pipefail

[[ "$RELEASE_TAG" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]
commit="$(git rev-parse HEAD)"
[[ "$commit" == "$GITHUB_SHA" ]]
files="$1"
(
  cd "$files"
  for arch in x86_64 aarch64; do
    for format in tar.gz deb rpm; do
      filename="toha_${RELEASE_TAG}_linux_${arch}.$format"
      checksum="$(awk -v file="$filename" '$2 == file { print; count++ } END { if (count != 1) exit 1 }' SHA256SUMS)" || {
        echo "::error::Expected exactly one checksum for $filename"
        exit 1
      }
      sha256sum --check --strict <<< "$checksum"
    done
  done
)
python3 scripts/release/create-manifest.py "$files" "$RELEASE_TAG" "$commit" "$RUNNER_TEMP/release-manifest.json"
