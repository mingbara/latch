FROM rust:1.94-slim-bookworm AS source
WORKDIR /app/backend
COPY backend/Cargo.toml backend/Cargo.lock ./
RUN mkdir -p src/bin && touch src/bin/server.rs && cargo fetch --locked
COPY backend/src ./src
COPY backend/migrations ./migrations
COPY backend/build.rs ./

FROM source AS tests
COPY backend/tests ./tests
COPY backend/examples ./examples
COPY contracts/openapi.json /app/contracts/openapi.json
RUN cargo test --locked --all-targets --no-run
CMD ["cargo", "test", "--locked", "--all-targets"]

FROM source AS build
RUN --mount=type=cache,target=/app/backend/target,sharing=locked \
    cargo build --locked --release --bin server \
    && install -Dm755 target/release/server /out/server

FROM debian:bookworm-slim AS runtime
COPY --from=build /out/server /usr/local/bin/server
USER 10001:10001
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/server"]
