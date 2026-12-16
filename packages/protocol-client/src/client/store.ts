// The protocol client's fold store: thread folds, section entries and snapshot announcement iterators.
import type { FeedStamp, FoldStore, Json, SectionEntry, SectionUpdate, StoreChange, ThreadFold } from '../api.ts';
import { isolated } from './support.ts';

class Store implements FoldStore<Json> {
  readonly threads = new Map<string, ThreadFold<Json>>();
  sectionMap = new Map<string, Map<string, SectionEntry>>();
  app: FeedStamp | undefined;
  /** Announcements the committed store still owes its listeners (a snapshot swapped in, its changes not all emitted yet); in order. */
  owed: Array<Iterator<SectionEntry | null>> | null = null;
  /** The current app subscription's first live seq (its `liveSeq`; `startSeq` from a core that predates it). */
  liveSeq: number | undefined;
  private readonly listeners = new Set<(c: StoreChange) => void>();

  thread(threadId: string): ThreadFold<Json> | undefined {
    return this.threads.get(threadId);
  }
  section(section: string, key: string | null = null): SectionEntry | undefined {
    return this.sectionMap.get(section)?.get(key ?? '');
  }
  sections(section: string): readonly SectionEntry[] {
    return [...(this.sectionMap.get(section)?.values() ?? [])];
  }
  appFeed(): FeedStamp | undefined {
    return this.app;
  }
  appLive(): boolean {
    return this.app !== undefined && this.liveSeq !== undefined && this.app.seq >= this.liveSeq;
  }
  subscribe(listener: (c: StoreChange) => void): () => void {
    this.listeners.add(listener);
    return () => void this.listeners.delete(listener);
  }
  emit(c: StoreChange): void {
    isolated(this.listeners, c);
  }
  applySection(u: SectionUpdate): void {
    if (putSection(this.sectionMap, u)) this.emit({ type: 'section', section: u.section, key: u.key ?? null });
  }
}

function* indices(n: number): Generator<string, void, void> {
  for (let i = 0; i < n; i++) yield String(i);
}
/** `for...in` as an iterable: no array of the keys is built. */
function* ownKeys(o: object): Generator<string, void, void> {
  for (const k in o) yield k;
}

/** The section changes a swap owes its listeners, one unit per step: `null` is an old entry looked at that needs no announcement,
 * otherwise the sections the new snapshot removed, then every section it holds. Lazy, so neither the scan nor the list is built in one go. */
function* changesOf(
  old: Map<string, Map<string, SectionEntry>>,
  staged: Map<string, Map<string, SectionEntry>>
): Generator<SectionEntry | null, void, void> {
  for (const [section, bucket] of old) {
    for (const [k, entry] of bucket) yield staged.get(section)?.has(k) ? null : entry;
  }
  for (const bucket of staged.values()) yield* bucket.values();
}

/** `store[section][key] = value` iff `revision > stored.revision`; `removed` deletes. True when the update applied. */
function putSection(sections: Map<string, Map<string, SectionEntry>>, u: SectionUpdate): boolean {
  const bucket = sections.get(u.section) ?? new Map<string, SectionEntry>();
  sections.set(u.section, bucket);
  const k = u.key ?? '';
  const cur = bucket.get(k);
  if (cur && cur.revision >= u.revision) return false;
  if (u.removed === true) bucket.delete(k);
  else bucket.set(k, { section: u.section, key: u.key ?? null, revision: u.revision, value: u.value ?? null });
  return true;
}

export { Store, changesOf, indices, ownKeys, putSection };
