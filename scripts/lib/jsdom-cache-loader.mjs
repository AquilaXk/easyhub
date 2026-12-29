// Lightweight opt-in test worker preload for --cache-jsdom / EASYHUB_TEST_CACHE_JSDOM=1.
// Enables Node's V8 compile cache and memoizes resolved `jsdom` module URLs inside
// each worker process. Fails open cleanly in packages where jsdom is not installed.
import module from 'node:module';

const cacheDir = process.env.EASYHUB_TEST_JSDOM_CACHE_DIR || process.env.NODE_COMPILE_CACHE;
if (cacheDir && typeof module.enableCompileCache === 'function') {
  try {
    module.enableCompileCache(cacheDir);
  } catch {
    // Fail open when compile cache directory is unavailable or unsupported.
  }
}

if (typeof module.registerHooks === 'function') {
  const resolvedJsdom = new Map();
  module.registerHooks({
    resolve(specifier, context, nextResolve) {
      if (specifier !== 'jsdom') return nextResolve(specifier, context);
      const parentKey = context.parentURL ?? '';
      const cached = resolvedJsdom.get(parentKey);
      if (cached) return cached;
      const result = nextResolve(specifier, context);
      if (result && typeof result === 'object' && typeof result.url === 'string') {
        const entry = { url: result.url, shortCircuit: true };
        resolvedJsdom.set(parentKey, entry);
      }
      return result;
    },
  });
}
