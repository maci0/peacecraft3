import { discoverIso, sliceIsoFile } from '../iso.js';
import { directEngineFile, demandedModule, checkedMemberPath, beginClientImport, stageClientSources } from './engine-member.js';

export function defaultIsoCandidates(candidates) {
  const names = candidates.map(candidate => candidate.path.split(/[\\/:]/).at(-1).replace(/;\d+$/, '').normalize('NFC').replace(/[A-Z]/g, c => c.toLowerCase()));
  const bases = candidates.filter((_, index) => names[index] === 'war3.mpq');
  if (bases.length !== 1 || bases[0].archiveSize > 512 * 1024 * 1024) return [];
  return bases;
}

// Resource budgets, not measured game data. Each archive is copied separately.
export async function importIsoCandidates(file, discovery, selected, api, {
  signal, onProgress, maxArchiveBytes = 512 * 1024 * 1024,
  maxTotalBytes = 5 * 256 * 1024 * 1024,
} = {}) {
  if (!selected.length) throw new Error('NO_SELECTION: select at least one content-validated MPQ');
  let total = 0;
  for (const candidate of selected) {
    if (!discovery.candidates.includes(candidate)) throw new Error('INVALID_SELECTION: candidate is not from this discovery');
    if (candidate.archiveSize > maxArchiveBytes) throw new Error(`${candidate.path}: archive exceeds ${maxArchiveBytes} byte memory budget`);
    total += candidate.archiveSize;
  }
  if (total > maxTotalBytes) throw new Error(`selected archives exceed ${maxTotalBytes} byte memory budget`);
  signal?.throwIfAborted(); const tx = beginClientImport(api);
  try {
    let imported = 0;
    for (const candidate of selected) {
      signal?.throwIfAborted();
      const bytes = new Uint8Array(await sliceIsoFile(file, { offset: candidate.offset, size: candidate.archiveSize }).arrayBuffer());
      signal?.throwIfAborted();
      const summary = tx.stage_archive(`${discovery.provenance.sourceName ?? 'local Blob'}:${candidate.path}@${candidate.offset}`, bytes);
      imported += bytes.length;
      onProgress?.({ phase: 'archives', imported, total, path: candidate.path, summary });
      // Yield for cancel and relative UI progress before the next archive.
      await new Promise(resolve => setTimeout(resolve, 0));
    }
    const engine = directEngineFile(discovery.files);
    let clientImageSource = null;
    if (engine.file) {
      signal?.throwIfAborted();
      const image = new Uint8Array(await sliceIsoFile(file, engine.file).arrayBuffer());
      if (image.byteLength !== engine.file.size) throw new Error('ISO client image length does not match its directory record');
      clientImageSource = `${discovery.provenance.sourceName ?? 'local Blob'}:${engine.file.path}@${engine.file.offset}`;
      signal?.throwIfAborted();
      const request = api.client_module_request ? JSON.parse(api.client_module_request(image)) : null;
      const picked = demandedModule(discovery.files, engine.file.path, request, { iso: true });
      let module = null;
      if (picked) {
        if (total + image.byteLength + picked.size > maxTotalBytes) throw new Error('Selected client sources exceed total byte budget');
        module = new Uint8Array(await sliceIsoFile(file, picked).arrayBuffer());
        signal?.throwIfAborted();
        if (module.byteLength !== picked.size) throw new Error('ISO auxiliary length changed');
      }
      if (total + image.byteLength > maxTotalBytes) throw new Error('Selected client image exceeds total byte budget');
      stageClientSources(tx, clientImageSource, image, { kind: 'iso',
        container: discovery.provenance.sourceName ?? 'local ISO', main_member: checkedMemberPath(engine.file.path, true),
        module_member: picked ? checkedMemberPath(picked.path, true) : null,
        module_source: picked ? `${discovery.provenance.sourceName ?? 'local Blob'}:${picked.path}@${picked.offset}` : null,
      }, module);
    }
    signal?.throwIfAborted();
    onProgress?.({ phase: 'hydrate', imported, total });
    await new Promise(resolve => setTimeout(resolve, 0));
    signal?.throwIfAborted();
    const diagnostics = tx.commit();
    return { provenance: discovery.provenance, archives: selected.map(({ path, offset, archiveSize }) => ({ path, offset, size: archiveSize })),
      canonicalPaths: api.stored_assets(), revision: api.asset_revision(), diagnostics,
      clientImageStatus: engine.status, clientImageSource, clientImageRole: engine.role };
  } catch (error) { tx.cancel(); throw error; }
}
export { discoverIso };
