#!/bin/sh
# Checks the npm package: the TypeScript types match the JSON Schemas, the API tests pass on a
# real binary and the TypeScript example type-checks. Needs node, npm and a binary from
# `cargo build -p mockdog` (or MOCKDOG_BINARY).
set -eu

cd "$(dirname "$0")/.."

# Only the generated files. People write index.mjs and index.d.mts by hand.
generated="npm/mockdog/lib/scenario.d.mts npm/mockdog/lib/transcript.d.mts"
scripts/generate-npm-types.sh
# shellcheck disable=SC2086
if ! git diff --exit-code --quiet -- $generated; then
  echo "generated npm types are out of date: run scripts/generate-npm-types.sh" >&2
  # shellcheck disable=SC2086
  git diff --stat -- $generated >&2
  exit 1
fi

node --test npm/mockdog/test/api.test.mjs

tools=$(mktemp -d)
trap 'rm -rf "$tools"' EXIT
npm install --silent --no-audit --no-fund --prefix "$tools" typescript@7.1.2 @types/node@24
"$tools/node_modules/.bin/tsc" -p npm/mockdog/test --typeRoots "$tools/node_modules/@types"
echo "npm package checks passed"
