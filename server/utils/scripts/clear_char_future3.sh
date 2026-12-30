#!/usr/bin/env bash
# Operations live in clear_char_future3.yaml; edit and re-run to retune. Extra args (e.g. --output) pass through.
cargo run -q -p server-utils --bin template-search -- --ops "$(dirname "$0")/clear_char_future3.yaml" --write "$@"
