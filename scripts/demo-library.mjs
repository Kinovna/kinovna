// Fills the demo server (https://app.kinovna.com) library with the Blender open movies stored
// in the "Demo" storage root: creates each film from TMDB (the server attaches the matching file
// itself), attaches external subtitles lying next to the file, and appends the CC BY attribution
// to the description. Idempotent: safe to run again.
//   node scripts/demo-library.mjs <admin access token>   (or env KINOVNA_DEMO_TOKEN)
const BASE = process.env.KINOVNA_DEMO_URL ?? 'https://app.kinovna.com/api/v1';
const TOKEN = process.argv[2] ?? process.env.KINOVNA_DEMO_TOKEN;
if (!TOKEN) throw new Error('admin access token required');

const FILMS = [
  { tmdb: 10378, license: 'CC BY 3.0' }, // Big Buck Bunny
  { tmdb: 45745, license: 'CC BY 3.0' }, // Sintel
  { tmdb: 133701, license: 'CC BY 3.0' }, // Tears of Steel
  { tmdb: 9761, license: 'CC BY 2.5' }, // Elephants Dream
];

async function api(method, path, body) {
  const res = await fetch(BASE + path, {
    method,
    headers: { Authorization: `Bearer ${TOKEN}`, 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok) throw new Error(`${method} ${path}: ${res.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

const listing = await api('GET', '/items?limit=200');
const existing = new Map((listing.items ?? listing).map((i) => [i.tmdb_id, i.id]));

for (const film of FILMS) {
  const id = existing.get(film.tmdb) ?? (await api('POST', '/admin/items', { kind: 'movie', tmdb_id: film.tmdb })).id;
  const item = await api('GET', `/items/${id}`);

  for (const version of item.versions) {
    const candidates = await api('GET', `/admin/files/${version.id}/external-candidates`);
    const missing = candidates.filter((c) => c.kind === 'subtitle' && !version.subtitle_languages.length);
    if (missing.length) {
      await api('POST', `/admin/files/${version.id}/external-tracks`, {
        tracks: missing.map((c) => ({
          type: 'local', root_id: c.root_id, rel_path: c.rel_path, language: c.language, forced: c.is_forced,
        })),
      });
    }
    console.log(`${item.title} ${version.label}: +${missing.length} subtitles`);
  }

  const credit = `© Blender Foundation, ${film.license}`;
  if (!(item.overview ?? '').includes(credit)) {
    await api('PATCH', `/admin/items/${id}`, { overview: `${item.overview ?? ''}\n\n${credit}`.trim() });
  }
}
