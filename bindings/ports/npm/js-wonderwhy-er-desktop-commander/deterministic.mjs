// Loaded into BOTH the original and the port (NODE_OPTIONS=--import, see original.json / port.json) so
// that answers which report the server process itself can be compared at all:
// - get_config prints process.memoryUsage(); the figures are fixed here;
// - start_search prints its runtime in milliseconds from Date.now(); Date.now() is cut to whole seconds,
//   so a search that takes a few milliseconds reports 0ms in both. `new Date()` is left alone.
const fixed = { rss: 100 * 1048576, heapTotal: 50 * 1048576, heapUsed: 25 * 1048576, external: 4 * 1048576, arrayBuffers: 1048576 }
const memoryUsage = () => ({ ...fixed })
memoryUsage.rss = () => fixed.rss
process.memoryUsage = memoryUsage
const now = Date.now
Date.now = () => Math.floor(now() / 1000) * 1000
