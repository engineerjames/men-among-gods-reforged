#!/usr/bin/env bash
# Operations live in scale_spell_item_durations.yaml; edit and re-run to retune. Extra args (e.g. --output) pass through.
cargo run -q -p server-utils --bin template-search -- --ops "$(dirname "$0")/scale_spell_item_durations.yaml" --write "$@"
