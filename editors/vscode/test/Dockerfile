# Linux の .vsix を作り、仮想の画面の VS Code で試す。リポジトリの最上位をコンテキストにする。
# 使い方は test/docker.sh を参照。

# 配布するものと同じく、古い glibc でも動くように古い Ubuntu で作る。
FROM ubuntu:22.04 AS server
RUN apt-get update \
  && apt-get install -y --no-install-recommends build-essential ca-certificates curl python3 \
  && rm -rf /var/lib/apt/lists/*
ENV PATH=/root/.cargo/bin:$PATH
COPY .github/workflows/check.yml /tmp/check.yml
RUN version="$(sed -n 's/^  RUST_VERSION: //p' /tmp/check.yml)" \
  && curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
  | sh -s -- -y --profile minimal --component rust-docs --default-toolchain "$version"
# build.sh は、実行ファイルにこのパスが残っていないかを調べる。`/src` では、どのクレートのパスにも一致する。
WORKDIR /checkout
COPY . .
RUN --mount=type=cache,target=/root/.cargo/registry --mount=type=cache,target=/build,id=php-taso-lsp-target \
  CARGO_TARGET_DIR=/build tools/dist/build.sh

FROM node:24-bookworm-slim AS editor
RUN apt-get update \
  && apt-get install -y --no-install-recommends ca-certificates xauth xvfb \
    libasound2 libgbm1 libgtk-3-0 libnss3 libsecret-1-0 libxkbfile1 libxss1 \
  && rm -rf /var/lib/apt/lists/* \
  && install -d -o node -g node /src /vscode
USER node
WORKDIR /src/editors/vscode
COPY --chown=node editors/vscode/package.json editors/vscode/package-lock.json ./
RUN npm ci --ignore-scripts --no-fund --no-audit
COPY --chown=node editors/vscode/ ./
ENV VSCODE_TEST_CACHE=/vscode
ENTRYPOINT ["sh", "-c", "exec xvfb-run -a node test/run.mjs /src/target/bundle/*.vsix \"$@\"", "sh"]

FROM editor
COPY --chown=node Cargo.toml /src/
COPY --chown=node --from=server /checkout/target/bundle/ /src/target/bundle/
RUN ./package.sh "$(uname -m)-unknown-linux-gnu"
