export function scrubLoaderVars<T extends Record<string, string | undefined>>(env: T): T;
export function scrubProviderSecrets<T extends Record<string, string | undefined>>(env: T): T;
export function scrubRuntimeRootVars<T extends Record<string, string | undefined>>(env: T): T;
