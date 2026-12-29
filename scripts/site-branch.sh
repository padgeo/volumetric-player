#!/usr/bin/env bash
# Builds the site and puts it on the local branch gh-pages, for GitHub Pages. It pushes nothing, and leaves your
# files and current branch alone. The branch holds only the newest site, so old clips do not pile up in the repository.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/build-site.sh
touch dist/.nojekyll # GitHub should serve the files as they are

index=$(mktemp -u)
trap 'rm -f "$index"' EXIT
git_dir=$(git rev-parse --absolute-git-dir)
# With --force, because the project ignores .mkv files.
GIT_INDEX_FILE=$index git --git-dir="$git_dir" --work-tree=dist add --all --force .
tree=$(GIT_INDEX_FILE=$index git write-tree)
commit=$(git commit-tree "$tree" -m "Site built from $(git describe --always --dirty)")
git update-ref refs/heads/gh-pages "$commit"
echo "gh-pages is ready: $(git ls-tree -r --name-only gh-pages | wc -l) files"
