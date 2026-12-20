# Operations live in mercenary_meditate.yaml; edit and re-run to retune.
# Push to a live server afterwards with: cargo run -p server-utils --bin template-sync -- --chars
cargo run -q -p server-utils --bin template-search -- --ops "$(dirname "$0")/mercenary_meditate.yaml" --write
