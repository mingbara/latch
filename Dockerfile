FROM rust:1.94-slim-bookworm AS source
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src/bin && touch src/bin/server.rs && cargo fetch --locked
COPY src ./src
COPY migrations ./migrations
COPY build.rs ./

FROM source AS tests
COPY tests ./tests
COPY examples ./examples
COPY contracts/openapi.json ./contracts/openapi.json
RUN cargo test --locked --all-targets --no-run
CMD ["cargo", "test", "--locked", "--all-targets"]

FROM source AS build
RUN --mount=type=cache,target=/app/target,sharing=locked \
    cargo build --locked --release --bin server \
    && install -Dm755 target/release/server /out/server

FROM debian:bookworm-slim AS runtime
COPY --from=build /out/server /usr/local/bin/server
USER 10001:10001
EXPOSE 3000
ENTRYPOINT ["/usr/local/bin/server"]
