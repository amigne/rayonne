import { writable } from 'svelte/store';
import { api, type SourceModule } from './api';

/** The names of the source modules, by their identifiers among the sources. */
export const modules = writable<Record<string, SourceModule | undefined>>({});

export async function loadModules(): Promise<void> {
  const { modules: all } = await api.sourceModules();
  modules.set(Object.fromEntries(all.map((module) => [module.id, module])));
}

/** Those already looked for: one that nobody knows is not asked about again. */
const looked = new Set<string>();

/** Finds the names of these sources, for those that are modules. */
export function nameModules(sources: string[]): void {
  const unknown = sources.filter((id) => id.startsWith('module-') && !looked.has(id));
  if (!unknown.length) return;
  for (const id of unknown) looked.add(id);
  // Their identifiers are shown until then.
  loadModules().catch(() => unknown.forEach((id) => looked.delete(id)));
}
