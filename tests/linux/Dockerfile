# Type-checks the backend for Linux, to show that only the platform layer knows it runs on macOS
# (SRS POR-02). From the repository, as the README's Portability section says:
#
#   docker build -t twominal-linux tests/linux
#   docker run --rm -v "$PWD":/src:ro -v twominal-linux:/cache twominal-linux
#
# The source is mounted read-only and copied in, as Tauri's build script writes beside it; what
# Cargo downloads and builds stays in the volume.
FROM rust:1.96-bookworm

# What Tauri needs to build on Linux: WebKitGTK and GTK, with their headers.
RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev \
        librsvg2-dev libayatana-appindicator3-dev libxdo-dev rsync \
    && rm -rf /var/lib/apt/lists/*

ENV CARGO_HOME=/cache/cargo CARGO_TARGET_DIR=/cache/target
CMD ["sh", "-c", "rsync -a --delete --exclude /.git --exclude /src-tauri/target /src/ /cache/src/ && cd /cache/src/src-tauri && cargo check --locked --all-targets"]
