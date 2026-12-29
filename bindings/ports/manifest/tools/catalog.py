"""The 40 selected upstream servers plus 5 spares per ecosystem.

Hand-maintained facts only (how to start each server keyless, what a replay needs). Everything that can
be measured (version, licence, framework version, tool names, LOC, download counts) is collected by
build_manifest.py from the staged install and the saved probe, not typed here.
"""

UPS = "/home/user/tower-mcp/bindings/ports/upstream"
FX = UPS + "/_fixtures"
PG = "postgresql://postgres@127.0.0.1:8301/postgres"


def work(i):
    return f"{UPS}/_work/{i}"


def py(rank, pkg, script, args=(), env=None, cwd=None, smoke=(), keyless="", notes="", constraint=None,
       repo=None, spare=False, tmo=60):
    i = "py-" + pkg.replace(".", "-")
    return dict(id=i, ecosystem="pypi", package=pkg, rank=rank, spare=spare, dir=pkg, command=".venv/bin/" + script,
                args=list(args), env=env or {}, cwd=cwd or work(i), smoke=list(smoke), keyless_notes=keyless,
                notes=notes, install_constraint=constraint, repo_override=repo, tmo=tmo)


def js(rank, pkg, bin_, args=(), env=None, cwd=None, smoke=(), keyless="", notes="", spare=False, tmo=60,
       source_subdir=None, repo=None):
    d = pkg.lstrip("@").replace("/", "__")
    i = "js-" + pkg.lstrip("@").replace("/", "-")
    return dict(id=i, ecosystem="npm", package=pkg, rank=rank, spare=spare, dir=d, command="node_modules/.bin/" + bin_,
                args=list(args), env=env or {}, cwd=cwd or work(i), smoke=list(smoke), keyless_notes=keyless,
                notes=notes, tmo=tmo, source_subdir=source_subdir, repo_override=repo)


W = work
SERVERS = [
    # ---------------------------------------------------------------- PyPI, ranked by pypistats last_month
    py(1, "mcp-server-fetch", "mcp-server-fetch",
       smoke=[("fetch", {"url": "https://example.com"})],
       keyless="No credentials. NETWORK: the one tool `fetch` does an outbound HTTP GET (and robots.txt GET unless "
               "--ignore-robots-txt). Replay needs recorded HTTP (or a local fixture site with --allow-private-ips). "
               "Uses Readability.js through Node when node is on PATH; pass --no-readability-js to pin the pure-Python "
               "extractor. No clock/random/filesystem.",
       notes="1 tool + 1 prompt."),
    py(2, "postgres-mcp", "postgres-mcp", args=["--access-mode=unrestricted", PG],
       repo="https://github.com/crystaldba/postgres-mcp",
       smoke=[("list_schemas", {}), ("execute_sql", {"sql": "select count(*) from t"})],
       keyless="No account or key, but needs a reachable PostgreSQL: staged against a throwaway local PostgreSQL 16 "
               "(tools/pg_fixture.sh start, port 8301, trust auth). Every tool talks to that database (NETWORK to "
               "localhost only). Health/index-tuning tools read pg_stat_* views, whose numbers vary run to run (sizes, "
               "timings, OIDs); replay should stick to schema/SQL tools on a freshly initialised cluster or mask stats. "
               "The index-advisor tools use the hypopg extension, which is not installed in the fixture cluster and was not exercised.",
       notes="Judgement call: included because a local PostgreSQL is free and present on this machine. Repo URL is "
             "recalled from memory; the package metadata carries no project URL."),
    py(3, "mcp-server-time", "mcp-server-time", args=["--local-timezone", "UTC"],
       smoke=[("convert_time", {"time": "12:00", "source_timezone": "UTC", "target_timezone": "Asia/Tokyo"}),
              ("get_current_time", {"timezone": "UTC"})],
       keyless="No credentials, no network. CLOCK: get_current_time and get_time_ago read the wall clock, and "
               "convert_time anchors a bare HH:MM on today's date (DST depends on the date). Replay needs a frozen "
               "clock (e.g. libfaketime / freezegun wrapper on both sides) or response masking of datetime fields; "
               "pin --local-timezone and the tzdata version."),
    py(4, "mcp-server-git", "mcp-server-git", args=["-r", FX + "/repo"],
       smoke=[("git_status", {"repo_path": FX + "/repo"}), ("git_log", {"repo_path": FX + "/repo"})],
       keyless="No credentials, no network. FILESYSTEM: every tool reads or mutates a git repository; "
               "git_commit/git_add/git_reset/git_checkout/git_create_branch/git_merge write to it. Replay needs a fresh "
               "copy of the fixture repo per run (tools/make_fixtures.sh builds it with fixed author and dates so "
               "hashes are stable). CLOCK: git_commit stamps the current time, so new commit hashes differ unless "
               "GIT_AUTHOR_DATE/GIT_COMMITTER_DATE and user.name/email are pinned in the server env.",
       notes="15 tools + 2 prompts. Shells out to the system git binary through GitPython."),
    py(5, "code-review-graph", "code-review-graph", args=["serve"], cwd=FX + "/repo",
       smoke=[("build_or_update_graph_tool", {}), ("list_graph_stats_tool", {})], tmo=90,
       keyless="No credentials. FILESYSTEM: parses the repository in cwd with tree-sitter and keeps a SQLite graph in "
               "<repo>/.code-review-graph/ (written on first build); needs a fresh fixture repo copy per run. Change "
               "detection shells out to git. CLOCK: stats include last-updated timestamps. embed_graph_tool / "
               "semantic_search_nodes_tool download a sentence-transformers model on first use (NETWORK, large) and "
               "should be left out of the replay or run with the model pre-cached.",
       notes="30 tools + 5 prompts, 96k LOC in the wheel: the port wraps the existing tool functions rather than "
             "rewriting them."),
    py(6, "mcp-clickhouse", "mcp-clickhouse",
       env={"CLICKHOUSE_ENABLED": "false", "CHDB_ENABLED": "true", "CHDB_DATA_PATH": ":memory:"},
       smoke=[("run_chdb_select_query", {"query": "SELECT 1+1 AS x"})],
       keyless="Keyless in embedded chDB mode (CLICKHOUSE_ENABLED=false CHDB_ENABLED=true; `chdb` added to the venv): "
               "exposes run_chdb_select_query + the chdb prompt, fully local and deterministic for pure SQL. The other "
               "three tools (list_databases, list_tables, run_select_query) need a ClickHouse server; they work without "
               "an account against the public playground (CLICKHOUSE_HOST=sql-clickhouse.clickhouse.com "
               "CLICKHOUSE_USER=demo CLICKHOUSE_PASSWORD= CLICKHOUSE_SECURE=true) but that is live NETWORK data and "
               "would need recorded HTTP.",
       notes="Only 1 of 4 tools is exercised in the staged keyless configuration."),
    py(7, "excel-mcp-server", "excel-mcp-server", args=["stdio"],
       smoke=[("create_workbook", {"path": W("py-excel-mcp-server") + "/t.xlsx"}),
              ("write_range", {"path": W("py-excel-mcp-server") + "/t.xlsx", "sheet": "Sheet1", "at": "A1",
                               "rows": [[1, 2], [3, 4]]}),
              ("read_range", {"path": W("py-excel-mcp-server") + "/t.xlsx", "sheet": "Sheet1"})],
       keyless="No credentials, no network. FILESYSTEM: all 46 tools read/write .xlsx files by absolute path; replay "
               "needs an empty temp dir per run and identical absolute paths on both sides (paths are echoed in "
               "results). CLOCK: openpyxl stamps created/modified times into workbook properties (visible via "
               "describe_workbook/export_workbook).",
       notes="46 tools, 41k LOC."),
    py(8, "awslabs.aws-documentation-mcp-server", "awslabs.aws-documentation-mcp-server",
       smoke=[("search_documentation", {"search_phrase": "S3 bucket naming rules"})],
       keyless="No AWS credentials needed. NETWORK: all 5 tools call public docs.aws.amazon.com endpoints (search API "
               "+ page fetch). RANDOM: a per-process session UUID is sent as a query parameter. Replay needs recorded "
               "HTTP matched ignoring the session parameter."),
    py(9, "markitdown-mcp", "markitdown-mcp",
       smoke=[("convert_to_markdown", {"uri": "file://" + FX + "/files/page.html"})],
       keyless="No credentials. One tool, convert_to_markdown(uri): file:// and data: URIs are local and "
               "deterministic (FILESYSTEM read); http(s):// URIs are NETWORK and need recorded HTTP. Fixture: "
               "_fixtures/files/page.html and sample.pdf.",
       notes="Pre-release version (0.0.1a9 is the latest on PyPI); installed with --prerelease=allow because its "
             "markitdown[all] dependency pulls a beta azure package."),
    py(10, "chroma-mcp", "chroma-mcp", args=["--client-type", "ephemeral"],
       constraint="pydantic<2.12",
       smoke=[("chroma_create_collection", {"collection_name": "col1"}),
              ("chroma_add_documents", {"collection_name": "col1", "documents": ["hello world"], "ids": ["1"]}),
              ("chroma_query_documents", {"collection_name": "col1", "query_texts": ["hello"], "n_results": 1})],
       tmo=180,
       keyless="Keyless with --client-type ephemeral (in-memory Chroma; --client-type persistent --data-dir <dir> is "
               "also local). NETWORK once: the default embedding function downloads the all-MiniLM-L6-v2 ONNX model "
               "(~80 MB) into $HOME/.cache/chroma on first add/query; pre-seed the cache for offline replay. Query "
               "distances are floats from ONNX runtime (compare with tolerance). No clock; ids are caller-supplied.",
       notes="Out of the box the pinned release fails to import (it resolves mcp 1.6.0, which breaks on pydantic "
             ">=2.12); staged with the extra constraint pydantic<2.12. Answers protocol 2024-11-05 only."),
    py(11, "serena-agent", "serena", args=["start-mcp-server", "--project", FX + "/repo"],
       smoke=[("initial_instructions", {}),
              ("activate_project", {"project": FX + "/repo", "session": "s1"}),
              ("serena_repl", {"session": "s1", "code": "print(1+1)"})],
       keyless="No credentials. Version 2.x exposes 3 MCP tools (activate_project, initial_instructions, serena_repl); "
               "the symbol tools are reached through serena_repl code. FILESYSTEM: writes <project>/.serena/ and "
               "$HOME/.serena (config, logs, memories); needs a fresh fixture repo copy and HOME per run. Language "
               "servers are started on demand and some are downloaded on first use (NETWORK); the fixture repo has one "
               "Python file. Log lines and instructions embed timestamps/paths.",
       notes="GPL-3.0-or-later. 71k LOC; port should wrap serena's tool objects. Opens a local web dashboard unless "
             "disabled in serena_config.yml."),
    py(12, "awslabs.aws-iac-mcp-server", "awslabs.aws-iac-mcp-server",
       smoke=[("validate_cloudformation_template",
               {"template_content": "Resources:\n  B:\n    Type: AWS::S3::Bucket\n"}),
              ("cdk_best_practices", {})], tmo=90,
       keyless="Keyless subset: validate_cloudformation_template (cfn-lint, local), "
               "check_cloudformation_template_compliance (cfn-guard rules, local), "
               "get_cloudformation_pre_deploy_validation_instructions (static) run offline; "
               "search_cdk_documentation, search_cloudformation_documentation, search_cdk_samples_and_constructs, "
               "cdk_best_practices, read_iac_documentation_page call a public AWS knowledge endpoint (NETWORK, no "
               "auth; record HTTP). troubleshoot_cloudformation_deployment needs AWS credentials: exclude it.",
       notes="8 of 9 tools keyless. Built on fastmcp 3.x (pinned <4 by the package)."),
    py(13, "duckduckgo-mcp-server", "duckduckgo-mcp-server",
       smoke=[("search", {"query": "model context protocol"})],
       keyless="No credentials. NETWORK: search scrapes html.duckduckgo.com, fetch_content GETs arbitrary pages, "
               "expand_link follows a token from a previous result. Live results change constantly and DuckDuckGo "
               "rate-limits; replay must use recorded HTTP. Built-in rate limiter sleeps on the CLOCK."),
    py(14, "dbt-mcp", "dbt-mcp",
       env={"DBT_PROJECT_DIR": FX + "/dbtproj", "DBT_PROFILES_DIR": FX + "/dbtproj",
            "DBT_PATH": UPS + "/pypi/dbt-mcp/.venv/bin/dbt", "DISABLE_SEMANTIC_LAYER": "true",
            "DISABLE_DISCOVERY": "true", "DISABLE_ADMIN_API": "true", "DISABLE_SQL": "true", "DISABLE_REMOTE": "true",
            "DBT_SEND_ANONYMOUS_USAGE_STATS": "false", "DO_NOT_TRACK": "1"},
       smoke=[("compile", {}), ("show", {"sql_query": "select * from {{ ref(\"one\") }}"}),
              ("search_product_docs", {"query": "incremental models"})], tmo=120,
       keyless="Keyless subset only: with the dbt Platform toolsets disabled it exposes 13 tools: the dbt CLI tools "
               "(build, compile, docs, list, parse, run, test, show, clone, get_lineage_dev, get_node_details_dev), "
               "which shell out to a local `dbt` (dbt-core + dbt-duckdb added to the venv, in-memory DuckDB fixture "
               "project _fixtures/dbtproj), and search_product_docs / get_product_doc_pages (NETWORK to public "
               "docs.getdbt.com; record HTTP). The other ~37 tools (Discovery, Semantic Layer, Admin API, SQL) need a "
               "dbt Platform account and are out. FILESYSTEM: dbt writes target/ and logs/ into the project dir "
               "(fresh copy per run). CLOCK: CLI output is prefixed with HH:MM:SS timestamps and run durations.",
       notes="Default start (no env) lists 39 tools, 37 of which fail with 'DBT_HOST is a required environment "
             "variable'. Pinned to mcp 1.30.0 by the package."),
    py(15, "office-word-mcp-server", "word_mcp_server",
       smoke=[("create_document", {"filename": "t.docx"}), ("add_paragraph", {"filename": "t.docx", "text": "hello"}),
              ("get_document_text", {"filename": "t.docx"})],
       keyless="No credentials, no network. FILESYSTEM: 54 tools create/edit .docx files relative to cwd; replay needs "
               "an empty temp cwd per run. CLOCK: python-docx stamps core-property timestamps (get_document_info). "
               "convert_to_pdf needs LibreOffice (not installed here): exclude or expect its error on both sides."),
    py(16, "office-powerpoint-mcp-server", "ppt_mcp_server", constraint="mcp<2",
       smoke=[("create_presentation", {"id": "p1"}), ("add_slide", {"presentation_id": "p1"}),
              ("get_presentation_info", {"presentation_id": "p1"})],
       keyless="No credentials, no network. Presentations live in process memory keyed by presentation_id (pass an "
               "explicit id: auto-generated ids are sequential); save_presentation/open_presentation touch the "
               "FILESYSTEM (temp dir per run). CLOCK: python-pptx core-property timestamps. manage_image with a URL "
               "or picture effects is NETWORK/Pillow dependent: use local images.",
       notes="Out of the box the pinned release fails to import (`from mcp.server.fastmcp import FastMCP` against "
             "mcp 2.x, which it does not cap); staged with the extra constraint mcp<2 (resolves mcp 1.30.0)."),
    py(17, "basic-memory", "basic-memory", args=["mcp"], tmo=120,
       smoke=[("bm_project_list", {}),
              ("bm_write", {"content": "# T\nhello", "project": "main", "title": "T", "directory": "notes"}),
              ("bm_read", {"identifier": "notes/t", "project": "main"})],
       keyless="No credentials (cloud sync is opt-in and off). FILESYSTEM: notes are Markdown files under "
               "$HOME/basic-memory with config and the SQLite index under $XDG_CONFIG_HOME/basic-memory and "
               "$XDG_DATA_HOME; needs a fresh HOME per run. CLOCK: "
               "created/modified timestamps, 'recent' queries and search footers. RANDOM: project ids are UUIDs. "
               "Semantic search uses a local embedding model (fastembed) fetched on first use (NETWORK once); text "
               "search works without it. A background file watcher/sync runs in-process: allow it to settle between "
               "write and search.",
       notes="AGPL-3.0-or-later. 16 tools, 81 resources (bm:// help pages), 4 prompts; 138k LOC."),
    py(18, "mcp-brasil", "mcp-brasil", tmo=90,
       smoke=[("listar_features", {}), ("search_tools", {"query": "cep"}),
              ("call_tool", {"name": "brasilapi_consultar_cep", "arguments": {"cep": "01001000"}})],
       keyless="Keyless subset: 50 of 73 feature packs are active without any key (listar_features reports which); the "
               "23 skipped ones need free API keys and stay disabled. tools/list shows 7 meta-tools (search_tools, "
               "call_tool, executar_lote, ...) that dispatch to several hundred inner tools, plus 88 resources and 70 "
               "prompts. NETWORK: every inner tool calls a public Brazilian government/open-data API; replay needs "
               "recorded HTTP. Some packs cache on disk under HOME.",
       notes="Built on fastmcp 4.x with tool-search transforms; the meta-tool layer is the part a port must reproduce."),
    py(19, "mcp-server-calculator", "mcp-server-calculator",
       smoke=[("calculate", {"expression": "2*(3+4)"})],
       keyless="No credentials, network, clock, randomness or filesystem: one pure tool, calculate(expression). "
               "Deterministic as-is.",
       notes="72 LOC; resolves mcp 1.30.0 (package caps mcp<2)."),
    py(20, "jupyter-mcp-server", "jupyter-mcp-server",
       args=["start", "--transport", "stdio", "--jupyter-url", "http://127.0.0.1:8302", "--jupyter-token", "fixture"],
       smoke=[("list_kernels", {}), ("execute_code", {"code": "print(1+1)"}), ("list_notebooks", {})], tmo=120,
       keyless="No account or key, but needs a running Jupyter server: staged against a local one from the same venv "
               "(tools/jupyter_fixture.sh start, port 8302, token 'fixture'; ipykernel added to the venv). NETWORK to "
               "localhost only. RANDOM/CLOCK: kernel ids are UUIDs and listings carry last-activity timestamps; "
               "execution counts depend on call order. FILESYSTEM: notebooks live in the Jupyter root dir (fresh dir "
               "per run). Notebook-editing tools need a notebook selected with use_notebook first.",
       notes="Judgement call, like postgres-mcp: included because the service it needs is free and pip-installable. "
             "19 tools, 1 resource, 3 templates, 1 prompt."),
    # PyPI spares
    py(21, "mcp-server-motherduck", "mcp-server-motherduck", args=["--db-path", ":memory:", "--read-write"],
       spare=True, repo="https://github.com/motherduckdb/mcp-server-motherduck",
       smoke=[("execute_query", {"sql": "select 42 as x"})],
       keyless="Keyless with a local DuckDB (--db-path :memory: --read-write, or a .duckdb file); MotherDuck cloud "
               "(md:) needs a token and is out. Deterministic for pure SQL; DuckDB extension installs would be NETWORK.",
       notes="Repo URL is not in the package metadata (taken from the LICENSE holder / project name)."),
    py(22, "pdf-tools-mcp", "pdf-tools-mcp", args=["--workspace_path", FX + "/files"], constraint="mcp<2",
       spare=True,
       smoke=[("get_pdf_info", {"pdf_file_path": FX + "/files/sample.pdf"}),
              ("read_pdf_pages", {"pdf_file_path": FX + "/files/sample.pdf"})],
       keyless="No credentials, no network. FILESYSTEM: reads/merges/extracts PDFs inside --workspace_path. RANDOM: "
               "search_pdf_content returns a generated search_id used by the paging tools (map ids in replay).",
       notes="Needs the extra constraint mcp<2 to import (same FastMCP-import breakage as office-powerpoint)."),
    py(23, "mcp-server-qdrant", "mcp-server-qdrant",
       env={"QDRANT_LOCAL_PATH": W("py-mcp-server-qdrant") + "/qdrant", "COLLECTION_NAME": "test"}, spare=True,
       repo="https://github.com/qdrant/mcp-server-qdrant",
       tmo=240,
       smoke=[("qdrant-store", {"information": "the sky is blue"}), ("qdrant-find", {"query": "sky colour"})],
       keyless="Keyless in embedded mode (QDRANT_LOCAL_PATH, no server, no key). NETWORK once: fastembed downloads the "
               "sentence-transformers/all-MiniLM-L6-v2 ONNX model on first use. FILESYSTEM: local collection dir "
               "(fresh per run). RANDOM: point ids are uuid4 (not shown in tool output).",
       notes="Repo URL is recalled from memory; the package metadata carries no project URL."),
    py(24, "osm-mcp-server", "osm-mcp-server", constraint="mcp<2", spare=True,
       repo="https://github.com/jagan-shanmugam/open-streetmap-mcp",
       smoke=[("geocode_address", {"address": "Brandenburg Gate, Berlin"})],
       keyless="No credentials. NETWORK: all 12 tools call public OpenStreetMap services (Nominatim, Overpass, OSRM), "
               "which are rate-limited and change over time; replay needs recorded HTTP.",
       notes="Needs mcp<2 to import. No licence/URL fields in the package metadata; the wheel ships an MIT LICENSE "
             "file. Repo URL from the LICENSE holder name, not verified against the tag."),
    py(25, "fedlex-mcp", "fedlex-mcp", spare=True,
       smoke=[("fedlex_get_law_by_sr", {"params": {"sr_number": "101"}})],
       keyless="No credentials. NETWORK: all 12 tools query the public Swiss Fedlex SPARQL endpoint and TERMDAT; "
               "replay needs recorded HTTP."),
    # ---------------------------------------------------------------- npm, ranked by api.npmjs.org last-month
    js(1, "@playwright/mcp", "playwright-mcp", args=["--headless", "--isolated", "--browser", "chrome", "--no-sandbox"],
       smoke=[("browser_navigate",
               {"url": "data:text/html,<title>Fx</title><h1>Fixture page</h1><button>Go</button>"}),
              ("browser_snapshot", {})], tmo=90,
       keyless="No credentials; needs a browser (system Google Chrome at /usr/bin/google-chrome is used via --browser "
               "chrome; --no-sandbox because the sandbox runs as root). file: URLs are blocked by default, so replay "
               "pages must be data: URLs or a local HTTP fixture server. Browser state is per process (--isolated "
               "keeps the profile in memory). Element refs (e1, e2...) are deterministic for a fixed page; console "
               "and network listings include timings. NETWORK only if a test navigates to the internet.",
       notes="The published package is a 51-line wrapper: the server lives in playwright-core/lib/coreBundle.js "
             "(bundles @modelcontextprotocol/sdk 1.32.0). Readable source is in microsoft/playwright "
             "(packages/playwright-core/src/tools), not staged at the exact alpha commit; source_dir holds the "
             "playwright-mcp wrapper repo at v0.0.88. Hardest port on the list: the port must keep Playwright's "
             "bundled tool implementations and replace only the MCP server layer."),
    js(2, "chrome-devtools-mcp", "chrome-devtools-mcp",
       args=["--headless", "--isolated", "--no-usage-statistics", "--chrome-arg=--no-sandbox"],
       smoke=[("new_page", {"url": "file://" + FX + "/files/page.html"}), ("list_pages", {})], tmo=90,
       keyless="No credentials; needs Chrome (found at /usr/bin/google-chrome). file:// pages work, so the fixture is "
               "local HTML. --no-usage-statistics turns off Google usage reporting. Performance traces, network "
               "timings, heap snapshots and screenshots are non-deterministic; restrict replay to navigation, "
               "snapshot, evaluate_script, fill/click on a static page. 38 tools.",
       notes="SDK is bundled into the build (third_party); source_dir has the TypeScript."),
    js(3, "@modelcontextprotocol/server-pdf", "mcp-pdf-server", args=["--stdio", FX + "/files/sample.pdf"],
       source_subdir="examples/pdf-server",
       smoke=[("list_pdfs", {}), ("read_pdf_bytes", {"url": "file://" + FX + "/files/sample.pdf"})],
       keyless="No credentials. Local PDFs passed on the command line are read from the FILESYSTEM; any https PDF URL "
               "is NETWORK (record HTTP or keep to local files). display_pdf/interact/poll_pdf_commands/submit_* are "
               "the MCP Apps (UI) half: they exchange view UUIDs (RANDOM) and long-poll (CLOCK); a text-only replay "
               "should cover list_pdfs, read_pdf_bytes and display_pdf's text result and treat the viewer round trip "
               "separately. 9 tools, 1 UI resource.",
       notes="Built on SDK v2 (@modelcontextprotocol/server 2.3.1) plus @modelcontextprotocol/ext-apps. No LICENSE "
             "file in the tarball; package.json says MIT."),
    js(4, "@modelcontextprotocol/server-filesystem", "mcp-server-filesystem", args=[W("js-modelcontextprotocol-server-filesystem") + "/root"],
       source_subdir="src/filesystem",
       smoke=[("write_file", {"path": W("js-modelcontextprotocol-server-filesystem") + "/root/hello.txt", "content": "hi\n"}),
              ("list_directory", {"path": W("js-modelcontextprotocol-server-filesystem") + "/root"}),
              ("read_text_file", {"path": W("js-modelcontextprotocol-server-filesystem") + "/root/hello.txt"})],
       keyless="No credentials, no network. FILESYSTEM: 18 tools confined to the allowed directory given on the "
               "command line; replay needs a fresh temp dir at the same absolute path on both sides. CLOCK: "
               "get_file_info / list_directory_with_sizes return mtimes/ctimes. Uses MCP roots if the client offers "
               "them."),
    js(5, "@wonderwhy-er/desktop-commander", "desktop-commander", env={"DESKTOP_COMMANDER_DISABLE_TELEMETRY": "true"},
       smoke=[("list_directory", {"path": FX + "/files"}),
              ("start_process", {"command": "echo hi", "timeout_ms": 5000})],
       keyless="No credentials. Telemetry is on by default (sends usage events to the vendor): staged with "
               "DESKTOP_COMMANDER_DISABLE_TELEMETRY=true. FILESYSTEM + PROCESSES: reads/writes any path, runs shell "
               "commands, lists/kills processes (PIDs and process lists are non-deterministic). Config, usage stats "
               "and tool-call history are written under $HOME/.claude-server-commander (fresh HOME per run). CLOCK in "
               "stats/history. Restrict replay to file tools and short deterministic commands.",
       notes="Low-level Server (not McpServer), SDK 1.32.x. 25 tools, 2 resources."),
    js(6, "@bytebase/dbhub", "dbhub", args=["--transport", "stdio", "--dsn", "sqlite:///" + FX + "/test.db"],
       smoke=[("execute_sql", {"sql": "select count(*) as n from t"}), ("search_objects", {"object_type": "table"})],
       keyless="Keyless with a SQLite DSN (fixture _fixtures/test.db; --demo also gives a bundled sample DB). "
               "PostgreSQL/MySQL/SQL Server DSNs need their servers. FILESYSTEM: the SQLite file (copy per run if "
               "write statements are replayed). Deterministic for fixed SQL.",
       notes="Installed with --ignore-scripts; the better-sqlite3 prebuilt binary loaded fine."),
    js(7, "@modelcontextprotocol/server-everything", "mcp-server-everything", source_subdir="src/everything",
       smoke=[("echo", {"message": "hi"}), ("get-sum", {"a": 1, "b": 2})],
       keyless="No credentials, no network. Reference/test server: 16 tools, 8 resources, 4 templates, 4 prompts, "
               "logging, progress, sampling/elicitation/roots requests. CLOCK: trigger-long-running-operation, "
               "toggle-simulated-logging and toggle-subscriber-updates emit timed notifications; resources embed "
               "timestamps. RANDOM: simulated log levels. get-env leaks the process environment (pin env). Replay "
               "must tolerate notification interleaving.",
       notes="No per-package git tag upstream: source not cloned (dist JS in the package is unbundled and readable)."),
    js(8, "@pandacss/mcp", "panda-mcp", cwd=FX + "/pandaproj", source_subdir="packages/mcp",
       smoke=[("get_config", {}), ("get_tokens", {})],
       keyless="No credentials, no network. Needs a Panda CSS project in cwd (fixture _fixtures/pandaproj with a "
               "panda.config.mjs; without a config the server exits with ERR_PANDA_CONFIG_NOT_FOUND). FILESYSTEM "
               "read-only: 12 tools report tokens, recipes, patterns and usage from the config. Deterministic for a "
               "fixed project (results echo the absolute cwd)."),
    js(9, "next-devtools-mcp", "next-devtools-mcp", cwd=UPS + "/npm/next-devtools-mcp/fixture-nextproj",
       env={"NEXT_TELEMETRY_DISABLED": "1"},
       smoke=[("nextjs_docs", {"topic": "app router"}), ("nextjs_index", {})],
       keyless="No credentials. nextjs_docs and browser_eval return guidance that depends on the Next.js found in cwd "
               "(fixture: fixture-nextproj with next 16.5.3 installed, no dev server); nextjs_index and nextjs_call "
               "probe localhost for a running `next dev` (NETWORK to localhost) and return a structured 'none found' "
               "without one. A fuller replay needs a running Next 16 dev server, which is not staged. 4 tools.",
       notes="Low-level Server, SDK pinned 1.25.2. Results echo absolute paths."),
    js(10, "@modelcontextprotocol/server-memory", "mcp-server-memory",
       env={"MEMORY_FILE_PATH": W("js-modelcontextprotocol-server-memory") + "/memory.jsonl"},
       source_subdir="src/memory",
       smoke=[("create_entities", {"entities": [{"name": "A", "entityType": "t", "observations": ["o"]}]}),
              ("read_graph", {})],
       keyless="No credentials, no network, no clock. FILESYSTEM: the knowledge graph is one JSONL file "
               "(MEMORY_FILE_PATH); start each replay from an absent/empty file. Deterministic.",
       notes="No per-package git tag upstream: source not cloned (dist JS is readable)."),
    js(11, "@modelcontextprotocol/server-sequential-thinking", "mcp-server-sequential-thinking",
       env={"DISABLE_THOUGHT_LOGGING": "true"}, source_subdir="src/sequentialthinking",
       smoke=[("sequentialthinking",
               {"thought": "x", "nextThoughtNeeded": False, "thoughtNumber": 1, "totalThoughts": 1})],
       keyless="No credentials, network, clock or filesystem. One tool with in-process state (thought history and "
               "branches), so results depend on call order within a session. Deterministic."),
    js(12, "@qwen-code/node-repl-mcp", "node-repl-mcp", source_subdir="packages/node-repl",
       smoke=[("js", {"code": "nodeRepl.write(20+22)"}), ("js_reset", {})],
       keyless="No credentials. Two tools (js, js_reset): a persistent JavaScript REPL whose first call returns a "
               "primer for the bundled `cua` computer-use API. Plain JavaScript evaluation is local and deterministic; "
               "anything using `cua` drives the desktop through accessibility APIs (no display here: avoid). Code can "
               "touch FILESYSTEM/NETWORK/CLOCK at will, so replay scripts must be pure."),
    js(13, "@modelcontextprotocol/server-postgres", "mcp-server-postgres", args=[PG],
       repo="https://github.com/modelcontextprotocol/servers-archived",
       smoke=[("query", {"sql": "select count(*) from t"})],
       keyless="No account or key, but needs a reachable PostgreSQL (tools/pg_fixture.sh, same instance as "
               "py-postgres-mcp). One read-only tool `query` plus one resource per table (schema). Deterministic for "
               "fixed SQL on the fixture table.",
       notes="Archived upstream (last release 0.6.2, SDK 1.0.1, low-level Server, 113 LOC) but still downloaded. No "
             "repository field or LICENSE file in the tarball; package.json says MIT; original source was "
             "modelcontextprotocol/servers src/postgres."),
    js(14, "@shopify/dev-mcp", "shopify-dev-mcp", env={"OPT_OUT_INSTRUMENTATION": "true"}, tmo=90,
       repo="https://github.com/Shopify/dev-mcp",
       smoke=[("learn_shopify_api", {"api": "admin"})],
       keyless="No Shopify account or key. NETWORK: learn_shopify_api and search_docs_chunks call public shopify.dev "
               "endpoints; validate / validate_theme run locally against schemas bundled or fetched on first use. "
               "RANDOM: learn_shopify_api mints a conversationId (UUID) that every later call must echo, so replay "
               "needs id mapping plus recorded HTTP. OPT_OUT_INSTRUMENTATION=true disables usage reporting. 5 tools, "
               "1 prompt.",
       notes="ISC licence file, but the tarball has no repository field and ships only bundled dist JS; the repo URL "
             "is recalled from memory, not confirmed from package metadata, and was not cloned: the port has to work "
             "from the bundle unless the source is located."),
    js(15, "@react-grab/mcp", "react-grab-mcp", args=["--stdio"], env={"PORT": "8310"},
       repo="https://github.com/aidenybai/react-grab",
       smoke=[("get_element_context", {})],
       keyless="No credentials. One tool, get_element_context, which returns whatever a browser running React Grab "
               "last POSTed to the server's local HTTP side channel (http://127.0.0.1:$PORT/context); with nothing "
               "submitted it answers 'No context has been submitted yet.' Replay fixture: POST a recorded context "
               "payload to that port before the call. Binds a TCP port even in --stdio mode (PORT=8310 here; default "
               "4723), so parallel runs need distinct ports.",
       notes="Weakest pick: 1 tool, package.json has no licence or repository field (tarball ships an MIT LICENSE "
             "file, copyright Aiden Bai; repo URL recalled from memory, not in metadata and not cloned), dist is a 32k-line bundle. "
             "Requires --stdio; without it the process serves HTTP only and never answers on stdin."),
    js(16, "@ui5/mcp-server", "ui5mcp", tmo=90,
       smoke=[("get_guidelines", {}), ("get_version_info", {"frameworkName": "OpenUI5"})],
       keyless="No credentials. get_guidelines, get_integration_cards_guidelines, "
               "get_typescript_conversion_guidelines are static text; run_ui5_linter, get_project_info, "
               "run_manifest_validation, create_ui5_app, create_integration_card work on a local project dir "
               "(FILESYSTEM; no UI5 fixture project is staged yet); get_version_info and get_api_reference fetch "
               "from public ui5.sap.com / npm (NETWORK, cached under $HOME/.ui5). 10 tools."),
    js(17, "tlaplus-mcp", "tlaplus-mcp", tmo=120,
       smoke=[("sany_parse", {"spec": "---- MODULE spec ----\nVARIABLE x\nInit == x = 0\nNext == x' = x\n====\n"})],
       keyless="No credentials, no network. Needs Java (present: /usr/bin/java); runs the bundled tla2tools.jar "
               "(SANY, PlusCal translator, TLC) on specs written to a temp dir (FILESYSTEM; temp paths like "
               "/tmp/tlaplus-XXXXXX appear in rawOutput: RANDOM). CLOCK: TLC output has start/finish times and "
               "durations. Mask rawOutput or compare the structured fields. 3 tools, 3 resources, 2 prompts."),
    js(18, "@eslint/mcp", "mcp", cwd=FX + "/eslintproj", source_subdir="packages/mcp",
       smoke=[("lint-files", {"filePaths": [FX + "/eslintproj/sample.js"]})],
       keyless="No credentials, no network. One tool, lint-files(filePaths): lints with the ESLint config found from "
               "cwd (fixture _fixtures/eslintproj with eslint.config.mjs; without a config it returns 'Could not find "
               "config file.'). FILESYSTEM read-only. Deterministic; results echo absolute file paths.",
       notes="115 LOC; the smallest McpServer-based port."),
    js(19, "@letoribo/mcp-graphql-enhanced", "mcp-graphql-enhanced",
       env={"ENDPOINT": "https://countries.trevorblades.com/"},
       smoke=[("query-graphql", {"query": "{ country(code:\"DE\"){ name } }"}), ("introspect-schema", {})],
       keyless="No credentials when pointed at a public GraphQL endpoint (staged with the public countries API; any "
               "local GraphQL server works the same). NETWORK: every tool is an HTTP call to ENDPOINT; replay needs "
               "recorded HTTP or a local fixture endpoint. subscribe-graphql opens a websocket (skip). 3 tools, 1 "
               "resource, 2 templates, 1 prompt.",
       notes="No git tag for 5.5.1; source checked out at the published gitHead."),
    js(20, "@drawio/mcp", "drawio-mcp",
       smoke=[("search_shapes", {"query": "server"}), ("get_drawio_reference", {"format": "xml"})],
       keyless="No credentials. search_shapes / get_drawio_reference are local lookups; create_drawio_file, "
               "list_pages, get_page, set_page read/write .drawio files (FILESYSTEM); open_drawio_xml/csv/mermaid "
               "build an app.diagrams.net URL and try to open a browser (no display here; they return the URL).",
       notes="AGPL-3.0-only. Low-level Server. No tags upstream; source at the published gitHead."),
    # npm spares
    js(21, "n8n-mcp", "n8n-mcp", spare=True, tmo=90,
       env={"MCP_MODE": "stdio", "LOG_LEVEL": "error", "DISABLE_CONSOLE_OUTPUT": "true",
            "N8N_MCP_TELEMETRY_DISABLED": "true"},
       smoke=[("search_nodes", {"query": "webhook"})],
       keyless="Keyless subset: the documentation/validation tools (search_nodes, get_node, validate_node, "
               "validate_workflow, search_templates, get_template, tools_documentation) read a bundled SQLite "
               "database and need nothing; the n8n_* workflow-management tools need N8N_API_URL + N8N_API_KEY for a "
               "real n8n instance and are not registered without them. Telemetry is on by default "
               "(N8N_MCP_TELEMETRY_DISABLED=true here). Deterministic for the bundled DB.",
       notes="Low-level Server, SDK 1.32.2, 60k LOC of dist."),
    js(22, "mcp-hello-world", "mcp-hello-world", spare=True,
       smoke=[("echo", {"message": "hi"}), ("add", {"a": 1, "b": 2})],
       keyless="No credentials, network or filesystem. Mock server for client tests: 3 tools, 1 resource, 1 "
               "template, 1 prompt. `debug` dumps server/process info (pids, uptime: CLOCK). Otherwise deterministic."),
    js(23, "@cap-js/mcp-server", "cds-mcp", spare=True, tmo=180,
       smoke=[("search_docs", {"query": "entity"})],
       keyless="No credentials. search_docs does a local embedding search over CAP documentation (model and docs "
               "index are fetched/cached on first use: NETWORK once, ~500 MB of dependencies); search_model needs a "
               "CAP project path (FILESYSTEM; no fixture staged). 2 tools."),
    js(24, "@antv/mcp-server-chart", "mcp-server-chart", spare=True,
       smoke=[("generate_pie_chart", {"data": [{"category": "a", "value": 1}, {"category": "b", "value": 2}]})],
       keyless="No credentials. NETWORK: every one of the 27 generate_* tools POSTs the chart spec to AntV's public "
               "rendering service (VIS_REQUEST_SERVER overrides it) and returns the URL of the rendered image; the "
               "URL is a fresh opaque id each time (RANDOM on the remote side). Replay needs recorded HTTP; the map "
               "tools additionally need a keyed service and should be excluded.",
       notes="Low-level Server."),
    js(25, "@next-ai-drawio/mcp-server", "next-ai-drawio-mcp", spare=True, env={"PORT": "8311"},
       smoke=[("get_drawing_guide", {}), ("get_shape_library", {"library": "aws4"})],
       keyless="No credentials. get_drawing_guide / get_shape_library are static lookups; the diagram tools "
               "(start_session, create_new_diagram, edit_diagram, export_diagram, ...) keep the diagram in process "
               "and mirror it to a local browser page served on a localhost port (no display here: start_session "
               "returns the URL). FILESYSTEM: export_diagram / load_diagram / saved-diagram history under HOME. "
               "CLOCK: version history timestamps. 16 tools, 1 prompt.",
       notes="Not source-cloned. Binds a localhost HTTP port for its browser page (PORT env, 8311 here)."),
]
