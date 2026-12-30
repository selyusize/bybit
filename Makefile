ARCHTEST_MANIFEST := tools/archtest/Cargo.toml
CONTRACTS_MANIFEST := tools/contracts/Cargo.toml

.PHONY: archtest fmt lint test contract-test packages-check check build history-check

archtest:
	cargo run --quiet --locked --manifest-path $(ARCHTEST_MANIFEST) -- --config archtest.toml

fmt:
	cargo fmt --manifest-path $(ARCHTEST_MANIFEST) --all -- --check
	cargo fmt --manifest-path $(CONTRACTS_MANIFEST) -- --check

lint:
	cargo clippy --locked --manifest-path $(ARCHTEST_MANIFEST) --all-targets -- -D warnings
	cargo clippy --locked --manifest-path $(CONTRACTS_MANIFEST) --all-targets --no-deps -- -D warnings

contract-test:
	cargo test --locked --manifest-path $(CONTRACTS_MANIFEST) --all-targets

test: contract-test
	cargo test --locked --manifest-path $(ARCHTEST_MANIFEST) --all-targets

packages-check:
	@sh tools/check-packages.sh check

check: fmt lint test archtest packages-check

build: check
	@sh tools/check-packages.sh build

history-check:
	@sh tools/history-check.sh
