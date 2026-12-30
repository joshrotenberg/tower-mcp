# Ported servers

Forty real MCP servers (20 PyPI, 20 npm) on the tower-mcp bindings, each checked by replaying a recorded
session of its original. Results: [STATUS.md](STATUS.md); harness: `replay/README.md`; list: `manifest/README.md`.

## Reproduce

All commands run from the repository root. Needs Rust, Python 3.13 with `uv`, Node 22, `bun`, a C
compiler, `git`, `patch`, PostgreSQL 16, Java, Chrome and LibreOffice, and about 10 GB of disk.

**1. Upstream installs.** Every original is installed at a pinned version under `bindings/ports/upstream/`
(git-ignored): one uv venv per PyPI server in `upstream/pypi/<package>/.venv`, one `npm install` per npm
server in `upstream/npm/<dir>/`. The commands are in the last section of `manifest/README.md`, with the
pins in `manifest/servers.json`. This step was NOT rerun for the integration pass: it used the installs
already on the machine.

**2. Build both bindings once.**

    (cd bindings/python && .venv/bin/maturin build --release)   # wheel in bindings/target/wheels/
    (cd bindings/node && npm run build)                         # tower-mcp.<platform>.node

**3. Put the wheel into every upstream venv a Python port uses** (they are uv venvs without pip):

    W=$PWD/bindings/target/wheels/tower_mcp-0.1.0-cp310-abi3-manylinux_2_38_x86_64.whl
    for v in bindings/ports/upstream/pypi/*/.venv; do
      [ -d $v/lib/python*/site-packages/tower_mcp ] || continue   # the 20 venvs that have had it before
      uv pip install --offline --force-reinstall --no-deps --python $v/bin/python $W
    done

On a fresh install leave the `[ -d ... ]` line out for the 20 packages of `servers.json`.
Do this again after every rebuild of the wheel: a venv keeps the wheel it was given, and `report.py`
fails every pypi port whose server loaded another build than the newest wheel (see step 6).

**4. Fixtures.** PostgreSQL on 127.0.0.1:8301 for js-modelcontextprotocol-server-postgres (it was already
running here; `manifest/tools/pg_fixture.sh start` starts it, `stop` removes it). py-postgres-mcp does not use
it: its entries start a throwaway cluster of their own for every run (`pypi/py-postgres-mcp/pg_run.py`; needs
the PostgreSQL server binaries and `psql`), so the two postgres ports can run at the same time.

Everything else is started by each port's own entry, on fixed local ports (8710-8712, 8721, 8821, 8861).
basic-memory needs its embedding model once (`pypi/py-basic-memory/fetch-model.sh`; not rerun here).

**5. Generate the runnable ports** (large or copyleft upstreams are kept as a patch):

    rm -rf bindings/ports/upstream/_work/*-port
    for d in bindings/ports/pypi/* bindings/ports/npm/*; do
      for s in apply.sh setup.sh; do [ -f $d/$s ] && (cd $d && sh ./$s); done
    done

Fifteen npm ports link `@tower-mcp/server` to `bindings/node`, so they always run the current build.
Five (js-chrome-devtools-mcp, js-playwright-mcp, js-qwen-code-node-repl-mcp, js-react-grab-mcp,
js-shopify-dev-mcp) hold a copy of the package in their generated tree, as `npm install` would leave
it. The copy is not made by hand: `port.json` of each names `manifest/tools/sync_node_binding.mjs` as
its `"prepare"` step, which the harness runs before every start of the port and which brings the copy
up to date with `bindings/node` (the files it publishes, and the addon). `apply.sh` calls the same script.

**6. Check.** One port, without recording again:

    python3 bindings/ports/replay/replay.py check-port bindings/ports/pypi/py-mcp-server-git

Exit code 0 is a pass; `result.json` has the detail. Never run two replays of the same server at once,
nor the two postgres ports together. All of them, with the summary files:

    python3 bindings/ports/replay/report.py --verify   # writes STATUS.json and STATUS.md, about 6 minutes

Every replay records which build of the binding the server had loaded (the sha256 of the addon or of the
`_native` module, and of the package files next to it, read from the running process), and `check-port`
prints it. `report.py` exits 1, and reports the port as FAIL, if a port ran on anything but the current
build (`bindings/node` as it is; the newest wheel in `bindings/target/wheels`), if the ports of one
ecosystem ran on different builds, or if the wheel or addon is older than its sources. So a stale copy
or a venv that missed a reinstall cannot go unnoticed; the hashes are in the `Binding` section of `STATUS.md`.

## Recordings that do not keep

`session.jsonl` is the original's recorded answer. Three of them hold only for a while, and the check
then fails for the original and the port alike. Show that with the original, then record again:

    d=bindings/ports/pypi/py-mcp-server-time
    python3 bindings/ports/replay/replay.py replay --server-json $d/original.json --session $d/session.jsonl \
        --out /tmp/original-vs-recording.json --rules $d/rules.json      # add --fixture $d/fixture if it has one
    python3 bindings/ports/replay/replay.py check-port $d --rerecord

- `py-mcp-server-time`: the clock is not frozen; the recording holds for part of the day it was made.
- `py-postgres-mcp`: one answer carries table OIDs, which change every time `pg_setup.sh` rebuilds the
  database. On a fresh checkout this port therefore needs `--rerecord`.
- `py-awslabs-aws-documentation-mcp-server`: live AWS search results; stale within hours.
- `js-shopify-dev-mcp`, `js-ui5-mcp-server` and three requests of `py-dbt-mcp` also read the live network.

## Tests of the bindings themselves

    (cd bindings && cargo test -p tower-mcp-host && cargo clippy --workspace --all-targets -- -D warnings)
    (cd bindings/python && .venv/bin/maturin develop --release && .venv/bin/python -m unittest discover -s tests)
    (cd bindings/node && npm test)
    bindings/python/conformance/run.sh && bindings/node/conformance/run.sh
