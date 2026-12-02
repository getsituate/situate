FROM rust:1.98.1-slim-bookworm@sha256:ff521445a372125ed4f76e1453a1f8098f2d05332d1601d30db1c1f62757e730 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
RUN cargo build --locked --release --bin situate-sync \
    && install -d -o 65532 -g 65532 -m 0700 /runtime/var/lib/situate-sync

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=build /build/target/release/situate-sync /usr/local/bin/situate-sync
COPY --from=build --chown=65532:65532 /runtime/var/lib/ /var/lib/
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/situate-sync", "--listen", "0.0.0.0:8080", "--data-dir", "/var/lib/situate-sync"]
