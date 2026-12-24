#!/usr/bin/env bash
set -euo pipefail

semver='[0-9]+\.[0-9]+\.[0-9]+'
version="$(sed -nE "s/^    version: ($semver)\$/\\1/p" docs/user/docs.yml)"
docs_version="$(sed -nE "s/^    docs-version: ($semver)\$/\\1/p" docs/user/docs.yml)"
[[ "$version" =~ ^$semver$ && "$docs_version" =~ ^$semver$ ]] || {
  echo '::error::docs/user/docs.yml must name one Toha version and one docs version.'
  exit 1
}

# The site publisher needs the product's GitHub Release, including for a docs-only release.
[[ "$(gh release view "$version" --repo "$GITHUB_REPOSITORY" --json isDraft --jq .isDraft)" == false ]] || {
  echo "::error::Toha $version must have a public GitHub Release before publishing its docs."
  exit 1
}

if content="$(gh api 'repos/wyrd-company/wyrd.foo/contents/content/toha/tool.yaml?ref=main' \
    --jq .content 2>&1)"; then
  content="$(base64 -d <<< "$content")"
  site_version="$(sed -nE "s/^version: ($semver)\$/\\1/p" <<< "$content")"
  site_docs_version="$(sed -nE "s/^docs-version: ($semver)\$/\\1/p" <<< "$content")"
  [[ "$site_version" =~ ^$semver$ && "$site_docs_version" =~ ^$semver$ ]] || {
    echo '::error::The published Toha page must name one Toha version and one docs version.'
    exit 1
  }

  candidate="$version $docs_version"
  published="$site_version $site_docs_version"
  newest="$(printf '%s\n' "$published" "$candidate" | sort -k1,1V -k2,2V | tail -1)"
  if [[ "$candidate" == "$published" || "$candidate" != "$newest" ]]; then
    echo "wyrd.foo already has docs $site_docs_version for Toha $site_version."
    exit 0
  fi
elif [[ "$content" != *'HTTP 404'* ]]; then
  echo "::error::Could not read the published Toha docs: $content"
  exit 1
fi

echo 'publish=true' >> "$GITHUB_OUTPUT"
