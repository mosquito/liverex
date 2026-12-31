# LiveRex with everything it calls: FFmpeg for exports, lsblk and udisksctl for
# USB drives. The host mounts the drives.
#
#     docker build -t liverex .

# One computer compiles for every processor. An emulator would need hours.
FROM --platform=$BUILDPLATFORM tonistiigi/xx:1.10.0 AS xx
FROM --platform=$BUILDPLATFORM rust:1-alpine3.23 AS build
COPY --from=xx / /
RUN apk add --no-cache clang clang-libclang cmake lld make pkgconf
# Alpine links Rust programs statically at first. The ALSA library comes only as a
# shared one, and bindgen has to load libclang. RUSTFLAGS would leave out bindgen.
RUN printf '#!/bin/sh\nexec "$@" -C target-feature=-crt-static\n' > /usr/local/bin/shared \
    && chmod +x /usr/local/bin/shared
ENV RUSTC_WRAPPER=/usr/local/bin/shared
ARG TARGETPLATFORM
RUN xx-apk add --no-cache alsa-lib-dev g++ && apk add --no-cache g++
WORKDIR /src
COPY . .
# xx-cargo sets the C compiler for the target, but not the one for C++.
RUN target=$(xx-cargo --print-target-triple) \
    && export "CXX_$(echo "$target" | tr - _)=xx-clang++" \
    && export BINDGEN_EXTRA_CLANG_ARGS="--target=$(xx-info triple) --sysroot=$(xx-info sysroot)" \
    && xx-cargo build --locked --release --bin liverex \
    && install -D "target/$target/release/liverex" /out/liverex \
    && xx-verify /out/liverex

FROM alpine:3.23
RUN apk add --no-cache alsa-lib ffmpeg libgcc lsblk tzdata udisks2
COPY --from=build /out/liverex /usr/local/bin/liverex
COPY LICENSE /usr/share/licenses/liverex/LICENSE
ENV HOST=:: PORT=80 RECORDINGS=/var/lib/liverex/recordings EXPORTS=/var/lib/liverex/exports
WORKDIR /var/lib/liverex
VOLUME /var/lib/liverex
EXPOSE 80
CMD ["liverex", "serve"]
