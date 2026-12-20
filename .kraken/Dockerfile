FROM kraken/tentacle-base
USER root
ARG DEBIAN_FRONTEND=noninteractive
# build-essential: the tree-sitter grammar's C build (crates/al-syntax/build.rs); python3: the
# bench and trace scripts, gate-env, gate-inert; python-is-python3: the hooks call `python`
# (run-timer); python3-psutil: scripts/bench_ab.py (no pip); libicu: .NET aborts without it.
# TLS-239 dropped cmake (no build step needs it since TLS-121: libz-ng-sys is gone) and
# python3-pytest (agentflow's suite was its only user; TLS-230 retired it);
# time: GNU `/usr/bin/time -v` for peak-memory measurements (CLAUDE.md's `aldump --snapshot-memory`
# recipe; the image lacked it, TLS-26); gcc-mingw-w64-x86-64: `ci-steps clippy-windows` (TLS-240) compiles
# the grammar's C for x86_64-pc-windows-gnu (hand-installed until the 2026-12-07 redeploy dropped it)
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential pkg-config python3 python-is-python3 python3-psutil jq libicu-dev time \
      ca-certificates curl gcc-mingw-w64-x86-64 \
    && rm -rf /var/lib/apt/lists/*
# Rust as rust-toolchain.toml pins it, outside the cache volume (the base points CARGO_HOME at ~/.cache
# for the registry). A toolchain bump in the repo makes rustup install the new one on first use.
ENV RUSTUP_HOME=/opt/rustup
RUN curl -fsSL https://sh.rustup.rs | CARGO_HOME=/opt/cargo sh -s -- -y --profile minimal \
      --default-toolchain 1.96.0 --component rustfmt,clippy,rust-analyzer --no-modify-path \
      --target x86_64-pc-windows-gnu
ENV PATH=/opt/cargo/bin:$PATH
# cargo-nextest: ci-steps test, check-goldens and the pre-commit hook refuse to run without it (prebuilt binary).
# This image builds on x86-64 and arm64 (TLS-322). Each prebuilt download picks its file by dpkg's
# architecture: that is the image's own, and unlike TARGETARCH a plain `docker build` always has it.
RUN case "$(dpkg --print-architecture)" in \
      amd64) file=linux ;; \
      arm64) file=linux-arm ;; \
      *) echo "cargo-nextest: no download chosen for $(dpkg --print-architecture), only amd64 and arm64" >&2; exit 1 ;; \
    esac \
    && curl -fsSL https://get.nexte.st/latest/$file | tar -xzf - -C /opt/cargo/bin && cargo-nextest nextest --version
# .NET 10 SDK and the AL dev tools (`al`, incl. `al graph`): the same tool package as on Windows. The
# ...Development.Tools.Linux package holds only the analyzers, not the CLI (spike 2026-10-19).
RUN curl -fsSL https://dot.net/v1/dotnet-install.sh -o /tmp/dotnet-install.sh \
    && bash /tmp/dotnet-install.sh --channel 10.0 --install-dir /opt/dotnet && rm /tmp/dotnet-install.sh
ENV DOTNET_ROOT=/opt/dotnet PATH=/opt/dotnet:/opt/al-tool:$PATH DOTNET_CLI_TELEMETRY_OPTOUT=1
ARG AL_TOOL_VERSION=18.0.41.62505
# a throwaway HOME, so dotnet and NuGet leave no root-owned ~/.dotnet or ~/.nuget in /home/dev
RUN mkdir -p /tmp/build-home && export HOME=/tmp/build-home \
    && dotnet tool install microsoft.dynamics.businesscentral.development.tools \
      --version $AL_TOOL_VERSION --tool-path /opt/al-tool \
    && al --version && rm -rf /tmp/build-home
# Node for the pi coding agent and pi-mcp (the reviewer models, panel-review), as in LethAL's image.
# pi's login and state go on the config volume (PI_CODING_AGENT_DIR) so a recreation keeps them.
RUN curl -fsSL https://deb.nodesource.com/setup_lts.x | bash - && apt-get install -y nodejs \
    && rm -rf /var/lib/apt/lists/*
RUN HOME=/tmp/build-home npm install -g --cache /tmp/npm-cache @earendil-works/pi-coding-agent \
    && HOME=/tmp/build-home pi --version && rm -rf /tmp/npm-cache /tmp/build-home
ENV PI_CODING_AGENT_DIR=/home/dev/.config/pi
# Login shells (bash -l: kraken's setup, ssh sessions) rebuild PATH from /etc/profile, so ENV alone is not enough
RUN printf '%s\n' 'export PATH=/opt/cargo/bin:/opt/dotnet:/opt/al-tool:$PATH' 'export DOTNET_ROOT=/opt/dotnet' \
      'export RUSTUP_HOME=/opt/rustup' 'export DOTNET_CLI_TELEMETRY_OPTOUT=1' \
      'export PI_CODING_AGENT_DIR=/home/dev/.config/pi' > /etc/profile.d/al-sem-tools.sh \
    && chown -R dev:dev /opt/rustup /opt/cargo
# samply: a sampling CPU profiler for every thread (TLS-70; the in-process pprof sampler kept 31% of
# the expected samples in TLS-66's rerun). Recording needs perf_event_open: the host's
# kernel.perf_event_paranoid <= 1 (set on the host; a reboot may revert it) AND a
# container that lets the call through (Docker's default seccomp filter allows it only with
# CAP_PERFMON or CAP_SYS_ADMIN). Check with scripts/perf-probe.
# A late layer: a version bump rebuilds nothing before it. Pinned version; CARGO_HOME overrides the
# base's ~/.cache one so the binary lands in /opt/cargo/bin.
RUN CARGO_HOME=/opt/cargo cargo install samply --version 0.13.1 --locked \
    && rm -rf /opt/cargo/registry /opt/cargo/git && chown -R dev:dev /opt/cargo && samply --version
# gdb: stack snapshots of a running engine process, where samply cannot attach (TLS-85; attaching
# needs the host's kernel.yama.ptrace_scope 0, see CLAUDE.md). Its own late layer, not the first
# apt line: a change there rebuilds every later layer, and the unpinned ones (nextest, .NET, Node,
# pi) would then move version unasked.
RUN apt-get update && apt-get install -y --no-install-recommends gdb \
    && rm -rf /var/lib/apt/lists/* && gdb --version | head -n 1
# cargo-sweep: scripts/sweep-builds deletes build output unused for 7 days with it (TLS-85; installed
# live as 0.8.0 before). Pinned version, same layout as samply's layer.
RUN CARGO_HOME=/opt/cargo cargo install cargo-sweep --version 0.8.0 --locked \
    && rm -rf /opt/cargo/registry /opt/cargo/git && chown -R dev:dev /opt/cargo && cargo-sweep sweep --version
# tree-sitter CLI: `tree-sitter parse <file.al>` to check a grammar shape against real output (the
# grammar-upgrade skill's rule; TLS-84: the image lacked it and agents built stand-ins). 0.27.0 is the
# version tree-sitter-al generates with (tsal's image pins the same).
ARG TREE_SITTER_VERSION=0.27.0
RUN case "$(dpkg --print-architecture)" in \
      amd64) arch=x64 ;; \
      arm64) arch=arm64 ;; \
      *) echo "tree-sitter: no download chosen for $(dpkg --print-architecture), only amd64 and arm64" >&2; exit 1 ;; \
    esac \
    && curl -fsSL https://github.com/tree-sitter/tree-sitter/releases/download/v$TREE_SITTER_VERSION/tree-sitter-linux-$arch.gz \
      | gunzip > /usr/local/bin/tree-sitter && chmod +x /usr/local/bin/tree-sitter && tree-sitter --version
# actionlint + shellcheck: lint the GitHub workflows; actionlint runs shellcheck on every `run:` block
# (TLS-282; installed live 2026-12-09 for TLS-279's nightly workflows). Pinned release archives, each
# checked against its sha256 (actionlint's from its published checksums file; shellcheck publishes none,
# so the GitHub release asset digest), so a changed download fails the build. A version bump needs both
# architectures' sha256.
ARG ACTIONLINT_VERSION=1.7.12
ARG ACTIONLINT_SHA256=8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8
ARG ACTIONLINT_SHA256_ARM64=325e971b6ba9bfa504672e29be93c24981eeb1c07576d730e9f7c8805afff0c6
ARG SHELLCHECK_VERSION=0.11.0
ARG SHELLCHECK_SHA256=b7af85e41cc99489dcc21d66c6d5f3685138f06d34651e6d34b42ec6d54fe6f6
ARG SHELLCHECK_SHA256_ARM64=68a8133197a50beb8803f8d42f9908d1af1c5540d4bb05fdfca8c1fa47decefc
RUN case "$(dpkg --print-architecture)" in \
      amd64) al_arch=amd64 al_sha=$ACTIONLINT_SHA256 sc_arch=x86_64 sc_sha=$SHELLCHECK_SHA256 ;; \
      arm64) al_arch=arm64 al_sha=$ACTIONLINT_SHA256_ARM64 sc_arch=aarch64 sc_sha=$SHELLCHECK_SHA256_ARM64 ;; \
      *) echo "actionlint, shellcheck: no download chosen for $(dpkg --print-architecture), only amd64 and arm64" >&2; exit 1 ;; \
    esac \
    && curl -fsSL -o /tmp/actionlint.tar.gz https://github.com/rhysd/actionlint/releases/download/v$ACTIONLINT_VERSION/actionlint_${ACTIONLINT_VERSION}_linux_$al_arch.tar.gz \
    && echo "$al_sha  /tmp/actionlint.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/actionlint.tar.gz --no-same-owner -C /usr/local/bin actionlint && rm /tmp/actionlint.tar.gz \
    && curl -fsSL -o /tmp/shellcheck.tar.gz https://github.com/koalaman/shellcheck/releases/download/v$SHELLCHECK_VERSION/shellcheck-v$SHELLCHECK_VERSION.linux.$sc_arch.tar.gz \
    && echo "$sc_sha  /tmp/shellcheck.tar.gz" | sha256sum -c - \
    && tar -xzf /tmp/shellcheck.tar.gz --no-same-owner -C /usr/local/bin --strip-components=1 shellcheck-v$SHELLCHECK_VERSION/shellcheck \
    && rm /tmp/shellcheck.tar.gz && actionlint --version && shellcheck --version
# perf: `perf stat -e instructions:u` counts retired instructions, which resolve a 0.1 % change where
# CPU seconds swung ±10 % (TLS-91; ENG-121's measurement on an x86-64 laptop). Counting needs perf_event_open,
# as samply does (CAP_PERFMON, perf_event_paranoid <= 1; scripts/perf-probe). The package is
# linux-perf, a plain /usr/bin/perf that does not look for the running kernel's tools: it is only a
# Recommends of linux-tools-common, so `linux-tools-generic` under --no-install-recommends brings no
# perf. Its own late layer, as gdb's. On a hybrid CPU (more than one core type) pin to one type with
# `taskset -c <its cores>`; `lscpu -e` helps tell them apart.
RUN apt-get update && apt-get install -y --no-install-recommends linux-perf \
    && rm -rf /var/lib/apt/lists/* && perf --version
# strace: file-access traces of a running engine or test phase (TLS-235; kraken installed 6.19 live on
# 2026-12-04 for TLS-231/232's design work). Its own late layer, as gdb's and perf's.
RUN apt-get update && apt-get install -y --no-install-recommends strace \
    && rm -rf /var/lib/apt/lists/* && strace --version | head -n 1
# mc: Midnight Commander, asked for by the owner on 2026-12-20 (TLS-427). Its own late layer, as strace's.
RUN apt-get update && apt-get install -y --no-install-recommends mc \
    && rm -rf /var/lib/apt/lists/* && mc --version | head -n 1
# ~/.al-sem (timings.jsonl, the analyzer's cache) lives on the work volume: a rebuild keeps only /work,
# /coord and a few home folders, so a plain ~/.al-sem was wiped every time. scripts/kraken-setup.sh makes
# the target; the link is made here, not there, because kraken re-runs setup only when its inputs change.
RUN ln -s /work/.al-sem /home/dev/.al-sem && chown -h dev:dev /home/dev/.al-sem
# ends as root: the base entrypoint drops to dev
