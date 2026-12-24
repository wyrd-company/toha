#!/usr/bin/env bash
set -euo pipefail

imports="$(llvm-readobj --coff-imports "$1")"
if ! grep -Ei '^[[:space:]]*Name: [^[:space:]]+\.dll[[:space:]]*$' <<< "$imports"; then
  echo '::error::No DLL imports found in the Windows release binary'
  exit 1
fi

vc_runtime='^[[:space:]]*Name: (vcruntime|msvcp|concrt)[0-9][^[:space:]]*\.dll[[:space:]]*$'
if grep -Ei "$vc_runtime" <<< "$imports"; then
  echo '::error::The Windows release binary imports Visual C++ Redistributable DLLs'
  exit 1
fi
