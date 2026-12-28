# Build from the repository root or the clean public export.
FROM rust:1.99.1-bookworm AS build
WORKDIR /source
COPY Cargo.toml Cargo.lock ./
COPY src/ src/
COPY core/Cargo.toml core/bulkparse-formats.json core/
COPY core/src/ core/src/
COPY vendor/chromiumoxide/ vendor/chromiumoxide/
COPY bindings/node/Cargo.toml bindings/node/build.rs bindings/node/
COPY bindings/node/src/ bindings/node/src/
COPY bindings/python/Cargo.toml bindings/python/build.rs bindings/python/
COPY bindings/python/src/ bindings/python/src/
COPY local/Cargo.toml local/
COPY local/src/ local/src/
COPY examples/loopback.rs examples/
COPY benchmarks/scale/site.rs benchmarks/scale/
RUN --mount=type=cache,id=bulkcrawl-comparison-cargo,target=/usr/local/cargo/registry \
    --mount=type=cache,id=bulkcrawl-comparison-target,target=/source/target,sharing=locked \
    cargo build --locked --release -j 3 -p bulkcrawl-local -p bulkcrawl --bin bulkcrawl --example loopback \
    && mkdir /out && cp target/release/bulkcrawl target/release/examples/loopback /out/

FROM python:3.12-slim-bookworm
RUN apt-get update && apt-get install -y --no-install-recommends chromium fonts-liberation ca-certificates \
    && rm -rf /var/lib/apt/lists/* && useradd --create-home --uid 1000 bench
COPY --from=build /out/ /usr/local/bin/
COPY benchmarks/scale/regression.py /bench/scale/regression.py
USER bench
ENV BULKCRAWL_CHROME_EXECUTABLE=/usr/bin/chromium PORT=8080
WORKDIR /home/bench
ENTRYPOINT ["python3", "/bench/scale/regression.py", "--container", "--binary", "/usr/local/bin/bulkcrawl", "--loopback", "/usr/local/bin/loopback", "--report", "/home/bench/regression.json"]
