#!/usr/bin/env bash
set -euo pipefail

: "${GH_TOKEN:?Configure RELEASES_TOKEN for the release repository}"
: "${GH_REPO:?Set the release repository}"
: "${RELEASE_TAG:?Set the release tag}"
: "${SOURCE_COMMIT:?Set the source revision}"
: "${RELEASE_MATRIX:?Set the selected build matrix}"
: "${RELEASE_MODE:?Set draft or public release mode}"
if [[ "$RELEASE_MODE" != draft && "$RELEASE_MODE" != public ]]; then
  echo "Invalid release mode: $RELEASE_MODE" >&2
  exit 1
fi

cd "$1"
package_names=$(jq -er --arg tag "$RELEASE_TAG" \
  '.include[] | .platform as $platform | .suffixes[] | "DevKit-\($tag)-\($platform)\(.)"' \
  <<< "$RELEASE_MATRIX")
mapfile -t packages <<< "$package_names"
for package in "${packages[@]}"; do
  if [[ ! -f "$package" || ! -s "$package" ]]; then
    echo "Missing or empty release package: $package" >&2
    exit 1
  fi
done
sha256sum -- "${packages[@]}" > SHA256SUMS
assets=("${packages[@]}" SHA256SUMS)
expected_assets=$(printf '%s\n' "${assets[@]}" | jq -Rsc 'split("\n")[:-1]')

# Include drafts so an interrupted upload can be retried.
releases=$(gh api --paginate --slurp "repos/$GH_REPO/releases?per_page=100")
existing=$(jq -c --arg tag "$RELEASE_TAG" \
  'first(.[][] | select(.tag_name == $tag)) // empty' <<< "$releases")
source_marker="<!-- devkit-source: $SOURCE_COMMIT -->"
notes=$(printf '%s\n\n下载后可用 SHA256SUMS 校验发布包。\n\n%s\n' \
  "${RELEASE_NOTES:-DevKit $RELEASE_TAG}" "$source_marker")

if [[ -n "$existing" ]]; then
  if ! jq -e --arg marker "$source_marker" '(.body // "") | contains($marker)' <<< "$existing" >/dev/null; then
    echo "Release $RELEASE_TAG belongs to a different source revision." >&2
    exit 1
  fi
  if [[ $(jq -r '.draft' <<< "$existing") == false ]]; then
    if ! jq -e --argjson expected "$expected_assets" \
      '($expected - [.assets[].name]) | length == 0' <<< "$existing" >/dev/null; then
      echo "Published release $RELEASE_TAG is missing packages selected in this run." >&2
      exit 1
    fi
    echo "Release $RELEASE_TAG is already published."
    exit 0
  fi
  if ! jq -e --arg prefix "DevKit-$RELEASE_TAG-" --argjson expected "$expected_assets" \
    '([.assets[].name | select(startswith($prefix))] - $expected) | length == 0' \
      <<< "$existing" >/dev/null; then
    echo "Draft $RELEASE_TAG contains packages outside the current selection. Rerun with those platforms selected." >&2
    exit 1
  fi
else
  gh release create "$RELEASE_TAG" --draft --target main \
    --title "DevKit $RELEASE_TAG" --notes "$notes"
fi

gh release upload "$RELEASE_TAG" --clobber -- "${assets[@]}"

if [[ "$RELEASE_MODE" == draft ]]; then
  if [[ -n "$existing" ]]; then
    gh release edit "$RELEASE_TAG" --notes "$notes"
  fi
  echo "Release $RELEASE_TAG is ready to review as a draft."
  exit 0
fi

# Publishing an older tag must not move the application's update feed backward.
highest_tag=$(
  {
    printf '%s\n' "$RELEASE_TAG"
    jq -r '.[][] | select(.draft == false and .prerelease == false) |
      .tag_name | select(test("^v[0-9]+\\.[0-9]+\\.[0-9]+$"))' <<< "$releases"
  } | sort -V | tail -n 1
)
latest=false
if [[ "$RELEASE_TAG" == "$highest_tag" ]]; then
  latest=true
fi
gh release edit "$RELEASE_TAG" --draft=false "--latest=$latest" --notes "$notes"
