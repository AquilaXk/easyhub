export const MAX_RATE_KEYS = 10_000;

function toBucket(entry) {
  return Array.isArray(entry) ? { stamps: entry, head: 0 } : entry;
}

function pruneBucket(bucket, cutoff) {
  const { stamps } = bucket;
  let { head } = bucket;
  while (head < stamps.length && stamps[head] <= cutoff) head += 1;
  if (head === stamps.length) {
    stamps.length = 0;
    bucket.head = 0;
    return 0;
  }
  if (head >= 32 && head * 2 >= stamps.length) {
    stamps.copyWithin(0, head);
    stamps.length -= head;
    bucket.head = 0;
  } else {
    bucket.head = head;
  }
  return stamps.length - bucket.head;
}

export class RateLimiter {
  constructor(limit, windowMs, maxKeys = MAX_RATE_KEYS) {
    this.limit = limit;
    this.windowMs = windowMs;
    this.maxKeys = Math.max(1, Number(maxKeys) || MAX_RATE_KEYS);
    this.hits = new Map();
  }

  allow(key) {
    const id = String(key || 'unknown');
    const now = Date.now();
    const cutoff = now - this.windowMs;
    const rawPrior = this.hits.get(id);
    if (rawPrior) this.hits.delete(id);
    if (!rawPrior && this.hits.size >= this.maxKeys) {
      for (const [existing, entry] of this.hits) {
        const bucket = toBucket(entry);
        if (pruneBucket(bucket, cutoff) === 0) this.hits.delete(existing);
        else if (bucket !== entry) this.hits.set(existing, bucket);
      }
      // An attacker can keep every key live. Enforce the cap after the expiry
      // sweep as an LRU: bounded memory outranks retaining an old bucket.
      while (this.hits.size >= this.maxKeys) {
        const oldest = this.hits.keys().next().value;
        if (oldest === undefined) break;
        this.hits.delete(oldest);
      }
    }
    const bucket = rawPrior ? toBucket(rawPrior) : { stamps: [], head: 0 };
    const live = pruneBucket(bucket, cutoff);
    if (live >= this.limit) {
      this.hits.set(id, bucket);
      return false;
    }
    bucket.stamps.push(now);
    this.hits.set(id, bucket);
    return true;
  }

  /** Milliseconds until `allow(key)` would admit again: 0 while the key is under
   *  its limit. A hit stops counting once a full window has passed, so the key
   *  is admitted again when the oldest of its last `limit` hits ages out. */
  retryAfterMs(key) {
    if (this.limit <= 0) return 0;
    const entry = this.hits.get(String(key || 'unknown'));
    if (!entry) return 0;
    const stamps = Array.isArray(entry) ? entry : entry.stamps;
    const head = Array.isArray(entry) ? 0 : entry.head;
    const live = stamps.length - head;
    if (live < this.limit) return 0;
    return Math.max(0, stamps[stamps.length - this.limit] + this.windowMs - Date.now());
  }
}
