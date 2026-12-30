ARCHTEST_MANIFEST := tools/archtest/Cargo.toml

.PHONY: archtest fmt lint test check

archtest:
	cargo run --quiet --locked --manifest-path $(ARCHTEST_MANIFEST) -- --config archtest.toml

fmt:
	cargo fmt --manifest-path $(ARCHTEST_MANIFEST) --all -- --check

lint:
	cargo clippy --locked --manifest-path $(ARCHTEST_MANIFEST) --all-targets -- -D warnings

test:
	cargo test --locked --manifest-path $(ARCHTEST_MANIFEST) --all-targets

check: fmt lint test archtest
