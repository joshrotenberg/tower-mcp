export interface SanyResult {
    valid: boolean;
    errors: Array<{
        line: number;
        message: string;
    }>;
    rawOutput: string;
}
export interface PlusCalResult {
    success: boolean;
    translated: string;
    errors: string[];
    rawOutput: string;
}
export interface TlcViolation {
    type: "invariant" | "deadlock" | "property";
    name?: string | undefined;
}
export interface TlcTraceState {
    stateNum: number;
    label?: string | undefined;
    variables: Record<string, string>;
}
export interface TlcResult {
    success: boolean;
    states: {
        found: number;
        distinct: number;
        depth: number;
    } | null;
    violation: TlcViolation | null;
    trace: TlcTraceState[];
    rawOutput: string;
}
export interface TlcConfig {
    init?: string | undefined;
    next?: string | undefined;
    specification?: string | undefined;
    checkDeadlock?: boolean | undefined;
    invariants?: string[] | undefined;
    properties?: string[] | undefined;
    constants?: Record<string, string> | undefined;
    symmetry?: string | undefined;
    stateConstraint?: string | undefined;
}
export declare function extractModuleName(spec: string): string;
export declare function executeSanyParse(spec: string): SanyResult;
export declare function executePlusCalTranslate(spec: string): PlusCalResult;
export declare function generateCfg(config: TlcConfig): string;
export declare function parseTlcOutput(rawOutput: string): {
    states: TlcResult["states"];
    violation: TlcResult["violation"];
    trace: TlcTraceState[];
};
export declare function executeTlcCheck(spec: string, config: TlcConfig, workers: number, dumpTrace: boolean): TlcResult;
