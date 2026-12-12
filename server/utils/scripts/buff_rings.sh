# Operations live in buff_rings.yaml; edit and re-run to retune. Extra args (e.g. --output) pass through.
cargo run -q -p server-utils --bin template-search -- --ops "$(dirname "$0")/buff_rings.yaml" --write "$@"
