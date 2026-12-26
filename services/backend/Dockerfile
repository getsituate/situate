FROM rust:1.98.1-slim-bookworm@sha256:ff521445a372125ed4f76e1453a1f8098f2d05332d1601d30db1c1f62757e730 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY sync-protocol/Cargo.toml sync-protocol/Cargo.toml
COPY sync-protocol/src/ sync-protocol/src/
RUN cargo build --locked --release --bin situate-backend
COPY LICENSE image-notices.sh ./
RUN bash image-notices.sh

FROM scratch AS admin

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=build /build/target/release/situate-backend /usr/local/bin/situate-backend
COPY --from=build /build/notices/ /usr/share/doc/situate-backend/
COPY --from=admin /index.html /usr/share/situate-admin/index.html
COPY --from=admin /assets/* /usr/share/situate-admin/assets/
USER 65532:65532
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/situate-backend"]
CMD ["--listen", "0.0.0.0:8080"]
