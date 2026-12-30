import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const packageInfo = require("../package.json");
export const SERVER_INFO = {
    name: packageInfo.name,
    version: packageInfo.version,
    description: packageInfo.description ?? "A TLA+ model checking MCP server"
};
//# sourceMappingURL=package-info.js.map