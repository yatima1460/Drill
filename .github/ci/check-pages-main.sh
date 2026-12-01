#!/usr/bin/env bash
set -euo pipefail

git fetch --no-tags origin refs/heads/main
inputs=(
  docs/
  tools/website-ci/render-release.py
  .github/workflows/{pages,pages-build}.yml
  .github/actions/publish-pages/
  .github/ci/{check-pages-main.sh,latest-release.py}
)
if [[ "$GITHUB_EVENT_NAME" == workflow_dispatch || "$GITHUB_RUN_ATTEMPT" != 1 || "${FORCE_VALIDATE:-false}" == true ]]; then
  inputs+=(.github/workflows/website.yml tools/website-ci/)
fi
if ! git diff --quiet HEAD FETCH_HEAD -- "${inputs[@]}"; then
  echo 'A newer version of the site is already on main.' >&2
  exit 1
fi
