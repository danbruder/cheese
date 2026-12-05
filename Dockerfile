# Build: Elm app + Rust server in one stage (build.rs runs `elm make
# --optimize` and embeds the output in release builds). Tuned for build
# speed: dependencies compile in their own cached layer, and the release
# profile skips LTO.
FROM rust:1-bookworm AS build
RUN curl -fsSL https://github.com/elm/compiler/releases/download/0.19.1/binary-for-linux-64-bit.gz \
      | gunzip > /usr/local/bin/elm \
 && chmod +x /usr/local/bin/elm
WORKDIR /app

# Elm packages in their own layer.
COPY frontend/elm.json frontend/elm.json
RUN cd frontend && mkdir -p src \
 && printf 'module Main exposing (main)\nimport Browser\nimport Http\nimport Json.Decode\nimport Time\nimport Url\nimport Html\nmain = Html.text ""\n' > src/Main.elm \
 && elm make src/Main.elm --output=/dev/null && rm -rf src

# The browser's engine (local/: the rules, computer and coach as wasm, for
# offline games). Its dependencies get their own cached layer too.
RUN rustup target add wasm32-unknown-unknown
COPY local/Cargo.toml local/Cargo.lock local/
RUN cd local && mkdir -p src && touch src/lib.rs \
 && cargo build --release --locked --target wasm32-unknown-unknown \
 && rm -rf src target/wasm32-unknown-unknown/release/.fingerprint/cheese-local-* target/wasm32-unknown-unknown/release/deps/cheese_local*

# Rust dependencies, compiled once and cached until Cargo.lock changes.
COPY Cargo.toml Cargo.lock ./
RUN mkdir -p src && echo 'fn main() {}' > src/main.rs && echo 'fn main() {}' > build.rs \
 && cargo build --release --locked \
 && rm -rf src build.rs target/release/.fingerprint/cheese-* target/release/build/cheese-* target/release/deps/cheese-*

COPY build.rs ./
COPY frontend frontend
COPY static static
COPY src src
COPY local/src local/src
RUN touch local/src/lib.rs && cd local && cargo build --release --locked --target wasm32-unknown-unknown
# COPY keeps old mtimes, which can look older than the stub above: touch so
# cargo rebuilds (and re-runs build.rs, which embeds the Elm app).
RUN touch build.rs src/main.rs && cargo build --release --locked \
 && cp target/release/cheese /usr/local/bin/cheese \
 && strings /usr/local/bin/cheese | grep -q 'Elm.Main.init' || (echo 'frontend not embedded' && exit 1)

# Run: small Debian with just the binary.
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --create-home cheese && mkdir -p /data && chown cheese /data
COPY --from=build /usr/local/bin/cheese /usr/local/bin/cheese
USER cheese
ENV PORT=8080 DATABASE_PATH=/data/app.db RUST_LOG=info
EXPOSE 8080
VOLUME /data
CMD ["cheese"]
