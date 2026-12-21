#!/usr/bin/env bash
# ---
# relationships:
#   validates: architecture
# ---
# Fails when the public docs differ from their last release and no pending
# intent releases toha-docs, so the docs version moves with the docs. A
# product release that leaves docs/user/ unchanged needs no toha-docs intent.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

docs=docs/user/docs.yml
docs_version="$(sed -nE 's/^    docs-version: ([^ #]+).*$/\1/p' "$docs")"
tag="toha-docs@$docs_version"
if [[ -z "$(git tag --list 'toha-docs@*')" ]]; then
  echo "No toha-docs tags here. Fetch the tags (git fetch --tags) and run again." >&2
  exit 1
fi
if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  echo "docs-version $docs_version is applied and waits for its tag $tag."
  exit 0
fi

# Intentional writes both versions in docs.yml and the docs changelog.
without_versions() { grep -vE '^    (docs-)?version: ' || true; }
changed="$(
  git diff --name-only "$tag" -- docs/user \
    ':(exclude)docs/user/CHANGELOG.md' ':(exclude)docs/user/docs.yml'
  git ls-files --others --exclude-standard -- docs/user
  if ! cmp -s <(git show "$tag:$docs" | without_versions) <(without_versions < "$docs"); then
    echo "$docs"
  fi
)"
if [[ -z "$changed" ]]; then
  echo "docs/user/ matches $tag."
  exit 0
fi

for intent in .intentional/intents/*.md; do
  [[ -f "$intent" ]] || continue
  if sed -n '2,/^---$/p' "$intent" | grep -qE '^toha-docs:'; then
    echo "docs/user/ changed since $tag, and $intent releases toha-docs."
    exit 0
  fi
done
{
  echo "docs/user/ changed since $tag, and no pending intent releases toha-docs:"
  sed 's/^/  /' <<< "$changed"
  echo "Name toha-docs in the change's intent as well, for example:"
  echo "  intentional add --release-unit toha:minor --release-unit toha-docs:patch --message '...'"
} >&2
exit 1
