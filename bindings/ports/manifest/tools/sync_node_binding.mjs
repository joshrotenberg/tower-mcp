#!/usr/bin/env node
// Makes DEST hold exactly what bindings/node would publish now, plus this machine's addon:
//
//     node sync_node_binding.mjs DEST        (DEST: .../node_modules/@tower-mcp/server)
//
// Five npm ports run from a generated tree in which @tower-mcp/server is a COPY, as `npm install`
// would leave it (a link would make the package resolve its peer zod from bindings/node instead
// of from the server's own install). A copy goes stale when the binding is edited or rebuilt, so
// it is not made by hand: each of those ports names this script as "prepare" in port.json, and
// the replay harness runs that before every start of the server. Files already equal are left
// alone; a changed file is replaced by rename, never written into (a running server has the
// addon mapped).
import { existsSync, mkdirSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

const dest = process.argv[2]
if (!dest) {
  console.error('usage: sync_node_binding.mjs DEST')
  process.exit(2)
}
const source = resolve(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'node')
const published = JSON.parse(readFileSync(join(source, 'package.json'), 'utf8')).files
const addons = readdirSync(source).filter(name => /^tower-mcp\..+\.node$/.test(name))
if (!addons.length) {
  console.error(`${source} has no built addon: run \`npm run build\` there first`)
  process.exit(1)
}
const wanted = [...new Set([...published, 'package.json', ...addons])]
mkdirSync(dest, { recursive: true })
let changed = 0
for (const name of wanted) {
  const now = readFileSync(join(source, name))
  const to = join(dest, name)
  if (existsSync(to) && readFileSync(to).equals(now)) continue
  writeFileSync(`${to}.new`, now)
  renameSync(`${to}.new`, to)
  changed++
}
for (const name of readdirSync(dest)) {
  if (!wanted.includes(name)) {
    rmSync(join(dest, name), { recursive: true, force: true })
    changed++
  }
}
console.error(`@tower-mcp/server in ${dest}: ${changed ? `${changed} file(s) brought up to date` : 'already current'}`)
