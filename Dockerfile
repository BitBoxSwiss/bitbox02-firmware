# SPDX-License-Identifier: Apache-2.0

# If you are building for a foreign target and you get segfaults, try the latest version of qemu
# $ docker pull tonistiigi/binfmt:latest
# $ docker run --privileged --rm tonistiigi/binfmt --uninstall qemu-*
# $ docker run --privileged --rm tonistiigi/binfmt --install arm64

FROM ubuntu:22.04@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f
ENV DEBIAN_FRONTEND=noninteractive

# These are automatically provided by docker (no need for --build-arg)
ARG TARGETPLATFORM
ARG TARGETARCH

RUN echo 'Acquire::ForceIPv4 "true";' > /etc/apt/apt.conf.d/99force-ipv4

# The base image has no CA certificates for the HTTPS snapshot service.
ADD --checksum=sha256:e356a5219f234da64b8589947e3a6f1ed9fc0906358c8d354d804bf3c0ff2f12 --chmod=644 \
    https://curl.se/ca/cacert-2026-12-03.pem /tmp/ca.pem

# InRelease authenticates the package indexes, which pin every .deb including dependencies.
RUN set -eu; \
    snapshot=20261220T000000Z; \
    for suite in jammy jammy-updates jammy-security; do \
        echo "deb https://snapshot.ubuntu.com/ubuntu/$snapshot/ $suite main universe"; \
    done > /etc/apt/sources.list; \
    apt-get -o Acquire::https::CaInfo=/tmp/ca.pem -o APT::Update::Error-Mode=any update; \
    cd /var/lib/apt/lists; \
    prefix=snapshot.ubuntu.com_ubuntu_${snapshot}_dists_jammy; \
    echo "c14060cd8c6d625874dfcb9523a35a395bf4865c28b6b6a82569ef326fe92dc6  ${prefix}_InRelease" | sha256sum -c; \
    echo "3db9a6f451f04c28a7fe4097a2008baddc8be4738b52104ebc186551f8b9d83d  ${prefix}-updates_InRelease" | sha256sum -c; \
    echo "43eec78c2c49027f1154d508fce151102547b9c5b58f504e59ea0699312ad863  ${prefix}-security_InRelease" | sha256sum -c

# SHA-256 from the signed llvm-toolchain-jammy-22 package indexes (2026-06-13).
RUN set -eu; \
    version=22.1.8~++20260613092327+e80beda6e255-1~exp1~20260613092437.81; \
    install -d -o _apt /tmp/llvm; \
    download_llvm() { \
        file="${1}_${version}_${TARGETARCH}.deb"; \
        /usr/lib/apt/apt-helper -o Acquire::https::CaInfo=/tmp/ca.pem download-file \
            "https://apt.llvm.org/jammy/pool/main/l/llvm-toolchain-22/$file" "/tmp/llvm/$file" "SHA256:$2"; \
    }; \
    case "$TARGETARCH" in \
        amd64) \
            download_llvm clang-22 0153d60799f66344f4b1d13e0de28edaf25aed384453b3ac2e5dd15e06ba70e7; \
            download_llvm clang-format-22 0e6dcc409f97629a3a65231994508ac00ad79f175967dfd9c905b55cb24450d4; \
            download_llvm clang-tidy-22 f1d6ff57dc2f028be16f593c5b9cb29e39939479c706890fa582635cfb9cc1ab; \
            download_llvm clang-tools-22 ac892fc10747d72b26f02cb3c256100db5f07d7fafab3a50742ea4e3d7f841ce; \
            download_llvm libclang-common-22-dev d3a8cd0089d4756f045aea2f320c35dd372ca88c774e3e90c9645b6a404110f7; \
            download_llvm libclang-cpp22 819cccae27885e70ecb23c4a42065ce50bba8c62740b6728f637698de76faa3d; \
            download_llvm libclang-rt-22-dev d409b94c94b01a3a701965527470345d276657032132c70444e061b52269bee4; \
            download_llvm libclang1-22 00c093f3028f821df6272d74b66bdcd4a8db474d1b4d22769a0ba166d5864e79; \
            download_llvm libllvm22 4bd592cab11e90e5b8625b5e3a1ceb5936e843c63bf7394f6f6506aa41302164; \
            download_llvm llvm-22 867511067985ba99704fb55a6517111f51f75a2006d80f927271d6fce434ecbf; \
            download_llvm llvm-22-dev d3aa93146a17065a12428a0db4f94eaf77475e25030784235396dc67b841cd01; \
            download_llvm llvm-22-linker-tools 458f1f12623e9b529e56cc1937909a5bf6ba01eb035a7cfc3f38004d8e86e165; \
            download_llvm llvm-22-runtime 705c26bf6518f209558dd8eada84a87c90adc827c1f906c1eecbcdf1e472c7da; \
            download_llvm llvm-22-tools 5cb83fa958970200d7952004f9471e4e314056cf8a11f188bb03f8a48d14dd56; \
            ;; \
        arm64) \
            download_llvm clang-22 1d73d19f97a7bcca5d40b748188367d9e88f8f90b6aef5b2677b5855fe850854; \
            download_llvm clang-format-22 e4378b65880c08f7a9413b20f8604947c2b7f07fef86fdf3d9166402371ca4e6; \
            download_llvm clang-tidy-22 9fcf2fafc82d462eee17265caccd1444109c2d18781aad2ec04d6361ba665eb2; \
            download_llvm clang-tools-22 1e4fa8e298af7600576cdfbe606f6d19b04eb7a490bd2ae6c35346aad8a41d54; \
            download_llvm libclang-common-22-dev b5484fbaef25bc8c8f6b48bfca3c72afc01009468fb6be1030a248e79515bc38; \
            download_llvm libclang-cpp22 dcba95cac5976cba8e2b43cad0fcfa7518a789492713c2e28e118594ba4a5b9e; \
            download_llvm libclang-rt-22-dev dedcd0e61f47aae0bc0e555ee9c085bbcea6cd9884d4e1d9c1129414a016e1db; \
            download_llvm libclang1-22 ca25da135ca08a4d9dbe8f6eadc7b8d53523e26afadbb34cdf1b9569edae220c; \
            download_llvm libllvm22 da22322e05193d13260229d93c6f1c313031478e7fca846690a1771537c78cc4; \
            download_llvm llvm-22 b5ddc39dc08a2b87a66ac95e93a8b59f5ded939f0524e255ffdb5754c1526f46; \
            download_llvm llvm-22-dev 87064cebf1800d7253deab20de78d22762974dea63a0f8f3f4a7442c4e7ca1a2; \
            download_llvm llvm-22-linker-tools f8aa944f8c638fa3c2f6d33c66c5d25713c6a2abf7ef6c61699003531b4d3f93; \
            download_llvm llvm-22-runtime 8f5c9d5b4be9fcaff6e01ef4f19f208c0e13db6fe76175d7c29b5206bd1fa923; \
            download_llvm llvm-22-tools bf91e749f4737c4d9a4c56e1339228ed52c176cd384142bd3b37ed3efa19c32b; \
            ;; \
        *) exit 1 ;; \
    esac

# libncurses5 is needed by the ARM toolchain's GDB.
# Snapshot downloads are slow. Fetch the exact packages in parallel from the regular archive
# when available, falling back to the snapshot for packages that have dropped off the mirror.
RUN set -eu; \
    set -- ca-certificates wget nano rsync curl gnupg2 jq unzip bzip2 xz-utils \
        make gcc-10 binutils valgrind cmake git autotools-dev automake autoconf libtool pkg-config \
        libcmocka-dev libfreetype6-dev libicu-dev libusb-1.0-0-dev libudev-dev libhidapi-dev \
        doxygen graphviz libncurses5 python3 python3-pip python3-venv bash-completion /tmp/llvm/*.deb; \
    case "$TARGETARCH" in \
        amd64) export mirror=https://archive.ubuntu.com/ubuntu ;; \
        arm64) export mirror=https://ports.ubuntu.com/ubuntu-ports ;; \
    esac; \
    apt-get -o Acquire::ForceHash=sha256 install -y --print-uris "$@" > /tmp/packages; \
    grep ' SHA256:' /tmp/packages | xargs -P 8 -n 4 sh -ec ' \
        fetch() { /usr/lib/apt/apt-helper -o Acquire::https::CaInfo=/tmp/ca.pem download-file "$@"; }; \
        path="/var/cache/apt/archives/partial/$2"; \
        fetch "$mirror/pool/${1#*/pool/}" "$path" "$4" || fetch "$1" "$path" "$4" \
    ' sh; \
    mv /var/cache/apt/archives/partial/*.deb /var/cache/apt/archives/; \
    apt-get install -y "$@"; \
    # Clean temporary files to reduce image size
    rm -rf /tmp/ca.pem /tmp/packages /tmp/llvm /var/lib/apt/lists/*

# Set gcc-10 as the default gcc
RUN update-alternatives --install /usr/bin/gcc gcc /usr/bin/gcc-10 100

# Install the ARM GNU toolchain
RUN if [ "${TARGETPLATFORM}" = "linux/arm64" ]; then \
      GNU_TOOLCHAIN=https://developer.arm.com/-/media/Files/downloads/gnu/15.2.rel1/binrel/arm-gnu-toolchain-15.2.rel1-aarch64-arm-none-eabi.tar.xz \
      GNU_TOOLCHAIN_HASH=d061559d814b205ed30c5b7c577c03317ec447ca51cd5a159d26b12a5bbeb20c; \
    else \
      GNU_TOOLCHAIN=https://developer.arm.com/-/media/Files/downloads/gnu/15.2.rel1/binrel/arm-gnu-toolchain-15.2.rel1-x86_64-arm-none-eabi.tar.xz \
      GNU_TOOLCHAIN_HASH=597893282ac8c6ab1a4073977f2362990184599643b4c5ee34870a8215783a16; \
    fi; \
    curl -4 -sSL -o gcc.tar.xz ${GNU_TOOLCHAIN} && \
    echo "$GNU_TOOLCHAIN_HASH gcc.tar.xz" | sha256sum -c && \
    tar -xvf gcc.tar.xz -C /usr/local --strip-components=1 && \
    rm -f gcc.tar.xz

# Python modules for the build, CI and packaging
COPY py/requirements-docker.txt /tmp/
RUN python3 -m pip install --disable-pip-version-check --no-cache-dir \
        --no-build-isolation --no-deps --require-hashes -r /tmp/requirements-docker.txt && \
    rm /tmp/requirements-docker.txt
COPY py/requirements.txt /tmp/
COPY py/bitbox02 /tmp/bitbox02
RUN python3 -m pip install --no-index --no-build-isolation --no-deps \
        -r /tmp/requirements.txt /tmp/bitbox02 && \
    rm -r /tmp/requirements.txt /tmp/bitbox02 && \
    python3 -m pip check

# Install Go, used for the tools in tools/go and for test/gounittest
ENV GOPATH=/opt/go
ENV GOROOT=/opt/go_dist/go
ENV PATH=$GOROOT/bin:$GOPATH/bin:$PATH
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) hash=74b9640724fd4e6bb0ed2a1bc44ae813a03f1e72a4c76253e2d5c015494430ba ;; \
        arm64) hash=99de2fe112a52ab748fb175edea64b313a0c8d51d6157dba683a6be163fd5eab ;; \
        *) exit 1 ;; \
    esac; \
    curl -4 -fsSL "https://dl.google.com/go/go1.19.3.linux-${TARGETARCH}.tar.gz" -o /tmp/go.tar.gz; \
    echo "$hash  /tmp/go.tar.gz" | sha256sum -c; \
    mkdir -p /opt/go_dist; \
    tar -xzf /tmp/go.tar.gz -C /opt/go_dist; \
    rm /tmp/go.tar.gz

# Install Rust from a local mirror so rustup verifies all components against the pinned manifest.
ENV PATH=/opt/cargo/bin:$PATH
ENV RUSTUP_HOME=/opt/rustup
COPY rust-toolchain.toml rust-toolchain.toml
# Keep the manifest hash and component list below in sync with rust-toolchain.toml.
RUN set -eu; \
    case "$TARGETARCH" in \
        amd64) host=x86_64-unknown-linux-gnu; \
            rustup_hash=b1c8cb14e30889e7e2999e6b69e62d9e9b9ffc0f4df8180564d306d9680e6c55 ;; \
        arm64) host=aarch64-unknown-linux-gnu; \
            rustup_hash=9f608c142e0e38a78957d0661ba1dfaf0b6fb37184cfaa4b9a0aa57af6184282 ;; \
        *) exit 1 ;; \
    esac; \
    curl -4 -fsSL "https://static.rust-lang.org/rustup/archive/1.29.3/$host/rustup-init" -o /tmp/rustup-init; \
    echo "$rustup_hash  /tmp/rustup-init" | sha256sum -c; \
    chmod +x /tmp/rustup-init; \
    version=$(grep -oP '(?<=channel = ")[^"]+' rust-toolchain.toml); \
    manifest="channel-rust-$version.toml"; \
    mkdir -p /tmp/rust/dist; \
    cd /tmp/rust/dist; \
    curl -4 -fsSL "https://static.rust-lang.org/dist/$manifest" -o "$manifest"; \
    echo "9af50610e1d82699f78a40b985c9277ae1a2c5a0bec86ae430cfe58832038285  $manifest" > "$manifest.sha256"; \
    sha256sum -c "$manifest.sha256"; \
    date=$(grep -oP '(?<=^date = ")[^"]+' "$manifest"); \
    mkdir "$date"; \
    for component in "rustc-$version-$host" "cargo-$version-$host" "rust-std-$version-$host" \
        "clippy-$version-$host" "rustfmt-$version-$host" "rust-analyzer-$version-$host" \
        "rust-src-$version" "rust-std-$version-thumbv7em-none-eabi" "rust-std-$version-thumbv8m.main-none-eabihf"; do \
        curl -4 -fsSL "https://static.rust-lang.org/dist/$date/$component.tar.xz" -o "$date/$component.tar.xz"; \
    done; \
    cd /; \
    export CARGO_HOME=/opt/cargo RUSTUP_DIST_SERVER=file:///tmp/rust; \
    /tmp/rustup-init -y --no-modify-path --default-toolchain none; \
    rustup toolchain install --no-self-update; \
    rustup default "$version"; \
    rm -rf /tmp/rust /tmp/rustup-init

RUN set -eu; \
    install_crate() { \
        curl -4 -fsSL "https://static.crates.io/crates/$1/$1-$2.crate" -o /tmp/tool.crate; \
        echo "$3  /tmp/tool.crate" | sha256sum -c; \
        tar -xzf /tmp/tool.crate -C /tmp; \
        CARGO_HOME=/opt/cargo cargo install --path "/tmp/$1-$2" --locked; \
        rm -rf /tmp/tool.crate "/tmp/$1-$2"; \
    }; \
    install_crate cbindgen 0.29.2 befbfd072a8e81c02f8c507aefce431fe5e7d051f83d48a23ffc9b9fe5a11799; \
    install_crate bindgen-cli 0.72.1 8a408c0fcb20bf7bd4ceaf4bf990e223e3543a04b84d2394f3edeee29a0e87e2

# Until cargo vendor supports vendoring dependencies of the rust std libs we
# need a copy of this file next to the toml file. It also has to be world
# writable so that invocations of `cargo vendor` can update it. Below is the
# tracking issue for `cargo vendor` to support rust std libs.
# https://github.com/rust-lang/wg-cargo-std-aware/issues/23
RUN cp "$(rustc --print=sysroot)/lib/rustlib/src/rust/library/Cargo.lock" "$(rustc --print=sysroot)/lib/rustlib/src/rust/library/test/"
RUN chmod 777 $(rustc --print=sysroot)/lib/rustlib/src/rust/library/test/Cargo.lock

COPY tools/prost-build-proto prost-build-proto
RUN CARGO_HOME=/opt/cargo cargo install --path prost-build-proto --locked
