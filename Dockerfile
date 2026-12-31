# LiveRex with everything it calls: FFmpeg for exports, lsblk and udisksctl for
# USB drives. The host mounts the drives.
#
# Nothing is compiled here. The program comes from dist/<processor>/liverex, where
# "release.py package alpine-<processor>" puts it.
FROM alpine:3.23
# BusyBox has a date and an hwclock, too, but they lack the options LiveRex needs.
RUN apk add --no-cache alsa-lib coreutils ffmpeg libgcc lsblk pipewire-libs tzdata udisks2 util-linux-misc
COPY LICENSE /usr/share/licenses/liverex/LICENSE
ENV HOST=:: PORT=80 RECORDINGS=/var/lib/liverex/recordings EXPORTS=/var/lib/liverex/exports
WORKDIR /var/lib/liverex
VOLUME /var/lib/liverex
EXPOSE 80
CMD ["liverex", "serve"]
# Last, so that a new program changes nothing but this layer.
ARG TARGETARCH
COPY --chmod=755 dist/$TARGETARCH/liverex /usr/local/bin/liverex
