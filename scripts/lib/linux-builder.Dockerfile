# Ubuntu 22.04 (glibc 2.35) builder image for Linux desktop installers.
# Built natively on ubuntu-24.04 (amd64) and ubuntu-24.04-arm (arm64) runners so
# compiled binaries and bundled AppImage libraries stay within GLIBC_2.35 while
# natively linking against WebKit2GTK 4.1 and OpenSSL 3.
FROM ubuntu:22.04

ARG RUST_CHANNEL
ARG BUN_VERSION

ENV DEBIAN_FRONTEND=noninteractive \
    RUSTUP_HOME=/opt/rust/rustup \
    CARGO_HOME=/opt/rust/cargo \
    PATH=/opt/rust/cargo/bin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin

COPY scripts/install-linux-build-deps.sh /tmp/install-linux-build-deps.sh

# rustup-init is fetched from the versioned archive and verified against the
# official SHA-256 for each architecture instead of piping a remote script
# into a shell. The version and both hashes are pinned here on purpose.
ARG RUSTUP_VERSION=1.29.4
ARG RUSTUP_SHA256_X86_64=dd881cd289f588cae10e098b675fe77e2dc66cba7246a2ef2381f33a0f363c13
ARG RUSTUP_SHA256_AARCH64=62688ed6e38d7331725d3d7d6029811188350be85d74f07f6edf22929a8a9125

RUN test -n "$RUST_CHANNEL" && test -n "$BUN_VERSION" && \
    bash /tmp/install-linux-build-deps.sh --packaging && \
    rm -rf /var/lib/apt/lists/* /tmp/install-linux-build-deps.sh && \
    case "$(dpkg --print-architecture)" in \
      amd64) rustup_arch=x86_64-unknown-linux-gnu; rustup_sha="$RUSTUP_SHA256_X86_64"; bun_pkg=bun-linux-x64 ;; \
      arm64) rustup_arch=aarch64-unknown-linux-gnu; rustup_sha="$RUSTUP_SHA256_AARCH64"; bun_pkg=bun-linux-aarch64 ;; \
      *) echo "Unsupported builder architecture: $(dpkg --print-architecture)" >&2; exit 2 ;; \
    esac && \
    curl --proto '=https' --tlsv1.2 -fsSL \
      "https://static.rust-lang.org/rustup/archive/${RUSTUP_VERSION}/${rustup_arch}/rustup-init" \
      -o /tmp/rustup-init && \
    echo "${rustup_sha}  /tmp/rustup-init" | sha256sum -c - && \
    chmod +x /tmp/rustup-init && \
    /tmp/rustup-init -y --no-modify-path --default-toolchain "$RUST_CHANNEL" --profile minimal -c clippy,rustfmt && \
    rm -f /tmp/rustup-init && \
    /opt/rust/cargo/bin/rustc --version && \
    chmod -R a+rX /opt/rust && \
    curl --proto '=https' --tlsv1.2 -fsSL \
      "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/${bun_pkg}.zip" \
      -o /tmp/bun.zip && \
    curl --proto '=https' --tlsv1.2 -fsSL \
      "https://github.com/oven-sh/bun/releases/download/bun-v${BUN_VERSION}/SHASUMS256.txt" \
      -o /tmp/bun-SHASUMS256.txt && \
    (cd /tmp && grep "  ${bun_pkg}.zip\$" bun-SHASUMS256.txt | sha256sum -c -) && \
    unzip -q /tmp/bun.zip -d /tmp/bun-unpack && \
    install -m 0755 "/tmp/bun-unpack/${bun_pkg}/bun" /usr/local/bin/bun && \
    rm -rf /tmp/bun.zip /tmp/bun-unpack /tmp/bun-SHASUMS256.txt && \
    test "$(/usr/local/bin/bun --version)" = "$BUN_VERSION"
