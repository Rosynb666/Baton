FROM node:22-bookworm-slim AS web-builder
WORKDIR /app/web
COPY web/package.json web/package-lock.json* ./
RUN npm ci
COPY web/ ./
RUN npm run build

FROM rust:1.89-slim-bookworm AS rust-builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY crates/ ./crates/
COPY --from=web-builder /app/web/dist ./web/dist
RUN cargo build --locked --release --bin baton

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends python3 ca-certificates libstdc++6 && rm -rf /var/lib/apt/lists/*
WORKDIR /app
# Single self-contained binary with embedded Canvas Studio frontend!
COPY --from=rust-builder /app/target/release/baton /usr/local/bin/baton
COPY LICENSE NOTICE.txt THIRD_PARTY_RUST.txt web/THIRD_PARTY_NOTICES.txt /usr/local/share/doc/baton/
COPY --from=web-builder /usr/local/bin/node /usr/local/bin/node
COPY --from=web-builder /app/web/node_modules/typescript/lib/typescript.js /usr/local/bin/typescript.cjs
COPY --from=web-builder /app/web/node_modules/typescript/LICENSE.txt /app/web/node_modules/typescript/ThirdPartyNoticeText.txt /usr/local/share/doc/typescript/
RUN node -e "require('/usr/local/bin/typescript.cjs')" && baton --version
ENV PORT=3840
ENV BATON_DB_PATH=/app/data/baton.db
EXPOSE 3840
CMD ["baton", "serve", "--host", "0.0.0.0"]
