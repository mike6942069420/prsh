all: build
	
build:
	RUSTFLAGS="-C target-cpu=znver2" cargo build --release

release_run: build
	./target/release/prsh

clean:
	cargo clean

run:
	cargo run

format:
	cargo fmt --all
	cargo clippy

format_fix: format
	cargo fmt -- --check
	cargo clippy --fix --bin "prsh" --allow-dirty