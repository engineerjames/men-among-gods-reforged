# Operations live in stackable_items.yaml; edit and re-run to retune.
cargo run -q -p server-utils --bin template-search -- --ops "$(dirname "$0")/stackable_items.yaml" --write
