#!/bin/bash
# Regenerates the local fixtures the staged upstream servers are probed against.
# Output goes to bindings/ports/upstream/_fixtures (git-ignored). Idempotent: wipes and rebuilds.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
FX=${1:-$HERE/../../upstream/_fixtures}
rm -rf "$FX"; mkdir -p "$FX"/{files,vault,dbtproj/models,eslintproj,pandaproj/src}
cd "$FX"

printf 'hi\n' > files/hello.txt
printf '<!doctype html><title>Fixture</title><h1>Fixture page</h1><p>hello</p><a href="#x">link</a>\n' > files/page.html
printf 'var x = 1;\nconsole.log(x)\n' > files/sample.js
printf -- "---- MODULE spec ----\nVARIABLE x\nInit == x = 0\nNext == x' = x\n====\n" > files/spec.tla
python3 -I - "$FX/files/sample.pdf" <<'PY'
import sys
content=b"BT /F1 24 Tf 72 720 Td (Hello PDF fixture) Tj ET"
objs=[b"<< /Type /Catalog /Pages 2 0 R >>",b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
 b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
 b"<< /Length %d >>\nstream\n"%len(content)+content+b"\nendstream",
 b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
out=b"%PDF-1.4\n";offs=[]
for i,o in enumerate(objs):
    offs.append(len(out)); out+=b"%d 0 obj\n"%(i+1)+o+b"\nendobj\n"
x=len(out); out+=b"xref\n0 %d\n"%(len(objs)+1)+b"0000000000 65535 f \n"
for o in offs: out+=b"%010d 00000 n \n"%o
out+=b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n"%(len(objs)+1,x)
open(sys.argv[1],'wb').write(out)
PY

# git repo with fixed identity and dates so commit hashes are stable across regenerations
mkdir repo && (cd repo && git init -q -b main && printf 'hello\n' > a.txt &&
  printf 'def add(a, b):\n    return a + b\n' > calc.py && git add . &&
  GIT_AUTHOR_DATE='2026-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-01-01T00:00:00Z' \
  git -c user.name=fixture -c user.email=fixture@example.invalid commit -qm init)

python3 -I -c "
import sqlite3,sys
c=sqlite3.connect(sys.argv[1]);c.execute('create table t(id integer primary key, name text)');c.execute(\"insert into t(name) values('a')\");c.commit()" "$FX/test.db"

printf '# Note\n' > vault/a.md

printf 'name: fixture\nversion: "1.0"\nprofile: fixture\nmodel-paths: ["models"]\n' > dbtproj/dbt_project.yml
printf 'fixture:\n  target: dev\n  outputs:\n    dev:\n      type: duckdb\n      path: ":memory:"\n' > dbtproj/profiles.yml
printf 'select 1 as id\n' > dbtproj/models/one.sql

cp files/sample.js eslintproj/
printf 'export default [{ rules: { "no-var": "error" } }];\n' > eslintproj/eslint.config.mjs

printf 'export default { preflight: true, include: ["./src/**/*.{js,jsx}"], outdir: "styled-system" };\n' > pandaproj/panda.config.mjs
echo "fixtures written to $FX"
