#!/usr/bin/env bash
set -euo pipefail

: "${GH_TOKEN:?Configure RELEASES_TOKEN for the release repository}"
: "${GH_REPO:?Set the release repository}"
: "${RELEASE_TAG:?Set the release tag}"
: "${GITHUB_SHA:?Set the source revision}"

cd "$1"
packages=(
  "DevKit-$RELEASE_TAG-windows-x64.zip"
  "DevKit-$RELEASE_TAG-linux-x64.tar.gz"
  "DevKit-$RELEASE_TAG-macos-arm64.zip"
  "DevKit-$RELEASE_TAG-macos-x64.zip"
)
for package in "${packages[@]}"; do
  if [[ ! -f "$package" || ! -s "$package" ]]; then
    echo "Missing or empty release package: $package" >&2
    exit 1
  fi
done
sha256sum -- "${packages[@]}" > SHA256SUMS

# Include drafts so an interrupted upload can be retried.
releases=$(gh api --paginate --slurp "repos/$GH_REPO/releases?per_page=100")
existing=$(jq -c --arg tag "$RELEASE_TAG" \
  'first(.[][] | select(.tag_name == $tag)) // empty' <<< "$releases")
source_marker="<!-- devkit-source: $GITHUB_SHA -->"

if [[ -n "$existing" ]]; then
  if ! jq -e --arg marker "$source_marker" '(.body // "") | contains($marker)' <<< "$existing" >/dev/null; then
    echo "Release $RELEASE_TAG belongs to a different source revision." >&2
    exit 1
  fi
  if [[ $(jq -r '.draft' <<< "$existing") == false ]]; then
    echo "Release $RELEASE_TAG is already published."
    exit 0
  fi
else
  notes=$(printf 'DevKit %s\n\n发布包覆盖 Windows x64、Linux x64 和 macOS（Intel 与 Apple Silicon）。下载后可用 SHA256SUMS 校验。\n\n%s\n' \
    "$RELEASE_TAG" "$source_marker")
  gh release create "$RELEASE_TAG" --draft --target main \
    --title "DevKit $RELEASE_TAG" --notes "$notes"
fi

gh release upload "$RELEASE_TAG" --clobber -- "${packages[@]}" SHA256SUMS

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
gh release edit "$RELEASE_TAG" --draft=false "--latest=$latest"
