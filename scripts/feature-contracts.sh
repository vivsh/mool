#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MOOL="$ROOT/mool"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
LOCKFILES=(
    "$MOOL/tests/fixtures/backendless-consumer/Cargo.lock"
    "$MOOL/tests/fixtures/bounded-page-invalid-policy/Cargo.lock"
    "$MOOL/tests/fixtures/renamed-mool-consumer/Cargo.lock"
    "$MOOL/tests/fixtures/nullable-json-consumer/Cargo.lock"
    "$MOOL/tests/fixtures/backendless-query-rejected/Cargo.lock"
    "$MOOL/tests/fixtures/testing-consumer/Cargo.lock"
    "$MOOL/tests/fixtures/testing-rejected/Cargo.lock"
    "$MOOL/tests/fixtures/testing-backendless-rejected/Cargo.lock"
    "$MOOL/tests/fixtures/testing-mysql-migrations-rejected/Cargo.lock"
)

POLICY_LOG="$(mktemp)"
cleanup() {
    rm -f "${LOCKFILES[@]}" "$POLICY_LOG"
}

trap cleanup EXIT

cargo check -p mool --no-default-features
cargo check -p mool --no-default-features --features migrations
cargo check -p mool --no-default-features --features "sqlite test-support"
cargo check -p mool --no-default-features --features "postgres migrations test-support"
if cargo check --locked -p mool --no-default-features --features "postgres sqlite" >/dev/null 2>&1; then
    echo "expected multiple query backends to be rejected" >&2
    exit 1
fi
cargo check --offline --manifest-path "$MOOL/tests/fixtures/backendless-consumer/Cargo.toml"
if cargo build --offline --manifest-path "$MOOL/tests/fixtures/bounded-page-invalid-policy/Cargo.toml" >"$POLICY_LOG" 2>&1; then
    echo "expected the invalid static pagination policy to fail compilation" >&2
    exit 1
fi
if ! grep -Fq 'error[E0080]' "$POLICY_LOG" || ! grep -Fq 'invalid bounded page size policy' "$POLICY_LOG"; then
    cat "$POLICY_LOG" >&2
    exit 1
fi
cargo check --offline --manifest-path "$MOOL/tests/fixtures/renamed-mool-consumer/Cargo.toml"
cargo check --offline --manifest-path "$MOOL/tests/fixtures/nullable-json-consumer/Cargo.toml"
cargo check --offline --manifest-path "$MOOL/tests/fixtures/testing-consumer/Cargo.toml"

if cargo check --offline --manifest-path "$MOOL/tests/fixtures/backendless-query-rejected/Cargo.toml" >/dev/null 2>&1; then
    echo "expected Mool query APIs to be unavailable without a database backend" >&2
    exit 1
fi

for fixture in testing-rejected testing-backendless-rejected testing-mysql-migrations-rejected; do
    if cargo check --offline --manifest-path "$MOOL/tests/fixtures/$fixture/Cargo.toml" >/dev/null 2>&1; then
        echo "expected $fixture to reject an unavailable Mool testing API" >&2
        exit 1
    fi
done
