FROM rust:1.100.1-slim-trixie@sha256:bdf548b9314415469f081d13981d641e7720fb716ca288af2006993cdf8fd819 AS build
WORKDIR /src/futures-lab
COPY futures-lab/Cargo.toml futures-lab/Cargo.lock ./
COPY futures-lab/src ./src
RUN cargo fetch --locked
RUN cargo build --release --locked --offline

FROM debian:trixie-slim@sha256:62bd423aeee912639ca8ee681c2b762cb3e25137e0a92b20be455898a9f034ad
COPY --from=build /src/futures-lab/target/release/futures-lab /usr/local/bin/futures-lab
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/futures-lab"]
