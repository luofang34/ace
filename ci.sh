#!/usr/bin/env bash
set -euo pipefail

bash scripts/check_design_ignores.sh
bash scripts/test_dependency_paths.sh
bash scripts/check_dependency_paths.sh
bash scripts/test_rust_size_limits.sh
bash scripts/check_rust_size_limits.sh
bash scripts/test_runs_manifest.sh
bash scripts/check_runs_manifest.sh
cargo fmt --all --check
cargo clippy --all-targets -- -D warnings
cargo test --all-targets
RUSTDOCFLAGS="-D missing_docs -D rustdoc::broken_intra_doc_links" cargo doc --no-deps
cargo build --release
python3 crates/ace-cfd/benchmarks/dependency_guard.py
if command -v uv >/dev/null 2>&1; then
    python3 -m unittest discover -s crates/ace-cfd/benchmarks
else
    PYTHONPATH=crates/ace-cfd/benchmarks python3 -m unittest $(find crates/ace-cfd/benchmarks -maxdepth 1 -name 'test_*.py' ! -name 'test_python_toolchain.py' | sort)
fi
