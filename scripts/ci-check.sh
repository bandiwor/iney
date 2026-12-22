#!/usr/bin/env bash
# Unified local & CI verification gate for Iney:
#   ./scripts/ci-check.sh         -> fmt + clippy + workspace tests + --no-default-features matrix
#   ./scripts/ci-check.sh --gpu   -> also requires live Vulkan GPU tests (INEY_REQUIRE_VULKAN=1)
set -euo pipefail

REQUIRE_GPU=0
for arg in "$@"; do
    case "$arg" in
        --gpu) REQUIRE_GPU=1 ;;
        -h|--help)
            echo "Usage: $0 [--gpu]"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg" >&2
            exit 2
            ;;
    esac
done

echo "==> [1/5] Formatting check (cargo fmt)"
cargo fmt --all -- --check

echo "==> [2/5] Clippy pedantic gate (workspace --all-targets)"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> [3/5] Full workspace test suite"
cargo test --workspace

echo "==> [4/5] Modular --no-default-features & partial-feature matrix"
cargo test -p iney --no-default-features
cargo test -p iney --no-default-features --features dsl
cargo clippy -p iney --no-default-features --features ui -- -D warnings
cargo clippy -p iney --no-default-features --features router -- -D warnings
cargo test -p iney --features full
cargo test -p iney-core --features devtools
cargo clippy -p iney --features devtools --all-targets -- -D warnings
cargo test -p iney-storage --no-default-features
cargo test -p iney-storage --no-default-features --features reactive
cargo test -p iney-storage --no-default-features --features async
cargo test -p iney-db --no-default-features
cargo test -p iney-db --no-default-features --features reactive
cargo test -p iney-db --no-default-features --features async
cargo test -p iney-plugins --no-default-features
cargo test -p iney-router --no-default-features
cargo test -p iney-router --no-default-features --features reactive
cargo test -p iney-i18n --no-default-features

if [[ "$REQUIRE_GPU" -eq 1 ]]; then
    echo "==> [5/5] Mandatory GPU Vulkan test suite (INEY_REQUIRE_VULKAN=1)"
    INEY_REQUIRE_VULKAN=1 cargo test -p iney-render -- live_vulkan --nocapture
else
    echo "==> [5/5] GPU check skipped (pass --gpu to enforce INEY_REQUIRE_VULKAN=1)"
fi

echo "==> All CI gates passed!"
