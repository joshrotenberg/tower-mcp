import { toJsonSchemaCompat } from "@tower-mcp/server/sdk/server/zod-json-schema-compat.js";
import { z } from "zod";
export function toolInputSchema(shape) {
    // Describe inputs before transforms (e.g. string OR numeric ports).
    return toJsonSchemaCompat(z.object(shape), { pipeStrategy: "input" });
}
