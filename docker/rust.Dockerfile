FROM node:22-bookworm AS ui
WORKDIR /src/cat-ui
COPY cat-ui/package.json cat-ui/package-lock.json ./
RUN npm ci
COPY cat-ui ./
RUN npm run build -- --outDir /out/web --emptyOutDir

FROM rust:1.100.1-bookworm AS build
WORKDIR /src
COPY cat-rs ./
RUN cargo build --release --locked -p cat-server

FROM debian:bookworm-slim
RUN useradd --uid 10001 --create-home cat && install -d -o cat -g cat /data/logview
COPY --from=build /src/target/release/cat-server /usr/local/bin/cat-server
COPY --from=ui /out/web /app/web
ENV CAT_WEB_DIR=/app/web CAT_LOGVIEW_DIR=/data/logview CAT_TIMEZONE=Asia/Shanghai
USER cat
VOLUME /data/logview
EXPOSE 8080 2280
HEALTHCHECK --interval=30s --timeout=3s --start-period=10s CMD ["cat-server", "healthcheck"]
ENTRYPOINT ["cat-server"]
