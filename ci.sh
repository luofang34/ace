#!/usr/bin/env bash
set -euo pipefail

bash scripts/check_design_ignores.sh
bash scripts/test_dependency_paths.sh
bash scripts/check_dependency_paths.sh
bash scripts/test_rust_size_limits.sh
bash scripts/check_rust_size_limits.sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
RUSTDOCFLAGS="-D missing_docs -D rustdoc::broken_intra_doc_links" cargo doc --no-deps
cargo build --release
python3 crates/ace-cfd/benchmarks/dependency_guard.py
python3 -m unittest discover -s crates/ace-cfd/benchmarks
