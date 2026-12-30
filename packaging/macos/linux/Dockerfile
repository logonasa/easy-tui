# Образ для сборки dmg на Linux, без мака:
#   docker build -t easy-tui-mac packaging/macos/linux
#   docker run --rm -v "$PWD:/src" -w /src easy-tui-mac packaging/macos/build-dmg.sh all
FROM ubuntu:26.04 AS dmg
RUN apt-get update -q && apt-get install -yq --no-install-recommends ca-certificates curl patch gcc g++ cmake make zlib1g-dev libbz2-dev liblzma-dev
# утилита Mozilla: так собирают dmg для Firefox
ARG DMG=fa1f1561cad074f5bd75811d3914a4d6191679e1
COPY hfs-utf8.patch /
RUN curl -fsSL --retry 3 -o /dmg.tgz https://codeload.github.com/mozilla/libdmg-hfsplus/tar.gz/$DMG \
 && echo "edfd8feffd2a4115405116ab1d96e3f25e00e7be7a334ac1851aff02077844e1  /dmg.tgz" | sha256sum -c \
 && mkdir /src && tar xzf /dmg.tgz -C /src --strip-components=1 \
 && patch -d /src -p1 </hfs-utf8.patch \
 && cmake -S /src -B /build -DCMAKE_BUILD_TYPE=Release && make -C /build -j2 dmg-bin hfsplus

FROM ubuntu:26.04
RUN apt-get update -q && apt-get install -yq --no-install-recommends \
      ca-certificates curl git nodejs python3 unzip clang lld llvm hfsprogs libbz2-1.0 liblzma5 zlib1g \
 && rm -rf /var/lib/apt/lists/*
COPY --from=dmg /build/dmg/dmg /build/hfs/hfsplus /usr/local/bin/
ARG RCODESIGN=0.29.0
RUN curl -fsSL --retry 3 -o /tmp/cs.tgz "https://github.com/indygreg/apple-platform-rs/releases/download/apple-codesign%2F$RCODESIGN/apple-codesign-$RCODESIGN-x86_64-unknown-linux-musl.tar.gz" \
 && echo "dbe85cedd8ee4217b64e9a0e4c2aef92ab8bcaaa41f20bde99781ff02e600002  /tmp/cs.tgz" | sha256sum -c \
 && tar xzf /tmp/cs.tgz -C /usr/local/bin --strip-components=1 --wildcards '*/rcodesign' && rm /tmp/cs.tgz
ENV RUSTUP_HOME=/usr/local/rustup CARGO_HOME=/usr/local/cargo PATH=/usr/local/cargo/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
RUN curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y --profile minimal --no-modify-path \
      --target aarch64-apple-darwin --target x86_64-apple-darwin
