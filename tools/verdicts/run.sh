#!/bin/sh
# The verdicts bench (CONTRIBUTING.md, « Monter jsonschema »). Fetches the
# JSON-Schema-Test-Suite once, at the commit below, then compares the
# verdicts of old/ and new/ on it and on cases/.
set -eu
cd "$(dirname "$0")"
commit=e2a68a15cd490750fd6b95e604e4054d7d978d1f
if [ ! -d suite ]; then
  git clone --quiet https://github.com/json-schema-org/JSON-Schema-Test-Suite suite
fi
if [ "$(git -C suite rev-parse HEAD)" != "$commit" ]; then
  git -C suite fetch --quiet origin
  git -C suite checkout --quiet --detach "$commit"
fi
cargo run --release --locked --quiet -- suite/validation/tests cases
