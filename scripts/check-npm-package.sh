#!/bin/sh
# Checks the npm package: the TypeScript types match the JSON Schemas, the API tests pass on a
# real binary and the TypeScript example type-checks. Needs node, npm and a binary from
# `cargo build -p mockdog` (or MOCKDOG_BINARY).
set -eu

cd "$(dirname "$0")/.."

scripts/generate-npm-types.sh
if ! git diff --exit-code --quiet -- npm/mockdog/lib; then
  echo "npm/mockdog/lib types are out of date: run scripts/generate-npm-types.sh" >&2
  git diff --stat -- npm/mockdog/lib >&2
  exit 1
fi

node --test npm/mockdog/test/api.test.mjs

tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
npm install --silent --no-audit --no-fund --prefix "$tools" typescript@7.1.2 @types/node@24
"$tools/node_modules/.bin/tsc" -p npm/mockdog/test --typeRoots "$tools/node_modules/@types"
echo "npm package checks passed"
