<script lang="ts">
	import FileBrowser from '#lib/components/FileBrowser.svelte';
	import PreviewCard, { NEW_EPISODE, SPECIAL, type PreviewChoice } from '#lib/components/PreviewCard.svelte';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Card, EmptyState, PageHeader, SchemaForm, SelectField, Spinner, Switch, Tabs, TextField, toast } from '@kinovna/ui';
	import { ArrowLeft, Plus, ScanSearch, Trash2 } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';

	type Preview = Schemas['SourcePreview'];

	let id = $derived(page.params.id!);

	let item = $state.raw<Schemas['ItemDto'] | null>(null);
	let roots = $state.raw<Schemas['RootDto'][]>([]);
	let transforms = $state.raw<Schemas['TransformInfo'][]>([]);
	/** Sources from plugin services: a tab for each. */
	let linkSources = $state.raw<Schemas['LinkSourceDto'][]>([]);
	let targets = $state.raw<{ value: string; label: string }[]>([]);

	let tab = $state('local');
	let rootId = $state('');
	let selected = $state<string[]>([]);
	let urls = $state('');
	let headers = $state<{ name: string; value: string }[]>([]);
	let deliveryMode = $state('proxy');
	let linkUrls = $state('');
	let linkPassword = $state('');
	/** The player downloads a service file itself (saves the server). */
	let linkDelivery = $state('redirect');
	let transformId = $state('');
	let transformConfig = $state<Record<string, unknown>>({});

	let analyzing = $state(false);
	let previews = $state.raw<Preview[] | null>(null);
	let choices = $state<Record<string, PreviewChoice>>({});
	let lock = $state(false);
	let committing = $state(false);

	let included = $derived((previews ?? []).filter((p) => p.preview_id && choices[p.preview_id]?.include));

	/** "Move to library": the choice and the last chosen storage are remembered by the browser. */
	const MOVE_KEY = 'kinovna.sources.move';
	const MOVE_ROOT_KEY = 'kinovna.sources.moveRoot';
	let moveToLibrary = $state(globalThis.localStorage?.getItem(MOVE_KEY) === '1');
	let moveRoot = $state('');
	let writableRoots = $derived(roots.filter((r) => r.active && r.writable));
	/** Only files from a storage can be moved. */
	let hasLocal = $derived(included.some((p) => p.source.kind === 'local'));

	/** Default target: the storage where the title already is, otherwise the last chosen, otherwise one other than the source. */
	function defaultMoveRoot(found: Preview[]) {
		const writable = (id: string | null | undefined) => (id && writableRoots.some((r) => r.id === id) ? id : null);
		moveRoot =
			writable(found.find((p) => p.library_root_id)?.library_root_id) ??
			writable(globalThis.localStorage?.getItem(MOVE_ROOT_KEY)) ??
			writableRoots.find((r) => r.id !== rootId)?.id ??
			writableRoots[0]?.id ??
			'';
	}

	/** Series seasons (for creating a new episode or special). */
	let seasons = $state.raw<{ id: string; season_number?: number | null }[]>([]);

	async function loadTargets(current: Schemas['ItemDto']) {
		if (current.kind === 'movie' || current.kind === 'episode') {
			targets = [{ value: current.id, label: current.title }];
			return;
		}
		const list =
			current.kind === 'series'
				? await unwrap(session.client.GET('/api/v1/items/{id}/children', { params: { path: { id: current.id } } }))
				: [{ id: current.id, title: current.title } as Schemas['ItemSummaryDto']];
		if (current.kind === 'series') seasons = list;
		const all = [];
		for (const season of list) {
			const episodes = await unwrap(session.client.GET('/api/v1/items/{id}/children', { params: { path: { id: season.id } } }));
			all.push(
				...episodes.map((e) => ({
					value: e.id,
					label: `${t('item.seasonShort', { number: e.season_number ?? '?' })}${t('item.episodeShort', { number: e.episode_number ?? '?' })} · ${e.title}`
				}))
			);
		}
		if (current.kind === 'series') {
			all.push({ value: NEW_EPISODE, label: t('sources.newEpisode') }, { value: SPECIAL, label: t('sources.special') });
		}
		targets = all;
	}

	/** Series season by number (creates it when missing). */
	async function seasonOf(seriesId: string, number: number): Promise<string> {
		const existing = seasons.find((s) => s.season_number === number);
		if (existing) return existing.id;
		const title = number === 0 ? t('sources.specialsSeason') : t('sources.newSeasonTitle', { number });
		const created = await unwrap(
			session.client.POST('/api/v1/admin/items', { body: { kind: 'season', parent_id: seriesId, season_number: number, title } })
		);
		seasons = [...seasons, { id: created.id, season_number: number }];
		return created.id;
	}

	/** New episode for a file: entered season and episode, or a special (season 0, next free number). */
	async function createEpisode(seriesId: string, choice: PreviewChoice, fileName: string): Promise<string> {
		const fallback = fileName.replace(/\.[^.]+$/, '').trim();
		let season = 0;
		let number = 1;
		let title = fallback || t('sources.special');
		if (choice.target === NEW_EPISODE && choice.episode) {
			season = Number(choice.episode.season);
			number = Number(choice.episode.number);
			title = choice.episode.title.trim() || title;
			if (!Number.isInteger(season) || season < 0 || !Number.isInteger(number) || number < 1) {
				throw new Error(t('sources.newEpisodeInvalid', { file: fileName }));
			}
		}
		const seasonId = await seasonOf(seriesId, season);
		if (choice.target === SPECIAL) {
			const episodes = await unwrap(session.client.GET('/api/v1/items/{id}/children', { params: { path: { id: seasonId } } }));
			number = Math.max(0, ...episodes.map((e) => e.episode_number ?? 0)) + 1;
		}
		const episode = await unwrap(
			session.client.POST('/api/v1/admin/items', {
				body: { kind: 'episode', parent_id: seasonId, season_number: season, episode_number: number, title }
			})
		);
		return episode.id;
	}

	async function load() {
		try {
			[item, roots, transforms, linkSources] = await Promise.all([
				unwrap(session.client.GET('/api/v1/items/{id}', { params: { path: { id } } })),
				unwrap(session.client.GET('/api/v1/admin/roots')),
				unwrap(session.client.GET('/api/v1/admin/transforms')),
				unwrap(session.client.GET('/api/v1/admin/link-sources'))
			]);
			rootId = roots.find((r) => r.active)?.id ?? '';
			await loadTargets(item);
		} catch (e) {
			toast.error(errorMessage(e));
			return;
		}
		// files handed over from the scan queue (`?root=…&path=…`): analyze them right away
		const params = page.url.searchParams;
		const paths = params.getAll('path');
		const root = params.get('root');
		if (root && paths.length > 0 && roots.some((r) => r.id === root)) {
			tab = 'local';
			rootId = root;
			selected = paths;
			await analyze();
		}
	}
	load();

	let transform = $derived(
		transformId ? { transform_id: transformId, config: $state.snapshot(transformConfig) as Record<string, unknown> } : null
	);
	let schema = $derived(transforms.find((t) => t.id === transformId)?.schema);

	/** Service source on the active tab (`null` = disk or direct links). */
	let linkSource = $derived(linkSources.find((s) => tab === `link:${s.id}`) ?? null);

	const lines = (text: string) =>
		text
			.split('\n')
			.map((u) => u.trim())
			.filter(Boolean);

	let sources = $derived.by((): Schemas['SourceInput'][] => {
		if (tab === 'local') {
			return selected.map((rel_path) => ({ type: 'local' as const, root_id: rootId, rel_path, transform }));
		}
		if (linkSource) {
			const password = linkPassword.trim() || null;
			return lines(linkUrls).map((link) => ({
				type: 'link' as const,
				source: linkSource.id,
				input: { link, password },
				delivery_mode: linkDelivery,
				transform
			}));
		}
		const headerMap = Object.fromEntries(headers.filter((h) => h.name.trim()).map((h) => [h.name.trim(), h.value]));
		return lines(urls).map((url) => ({ type: 'http' as const, url, headers: headerMap, delivery_mode: deliveryMode, transform }));
	});

	async function analyze() {
		analyzing = true;
		previews = null;
		try {
			const result = await unwrap(
				session.client.POST('/api/v1/admin/items/{id}/sources/analyze', { params: { path: { id } }, body: { sources } })
			);
			choices = Object.fromEntries(
				result
					.filter((p) => p.preview_id)
					.map((p) => [
						p.preview_id!,
						{
							include: p.ok && p.existing_file_id == null,
							target:
								p.suggested_target?.item_id ??
								// episode S01E10 missing from the series metadata: straight as a new episode
								(item?.kind === 'series' && p.parsed?.season != null && p.parsed?.episode != null
									? NEW_EPISODE
									: targets.length === 1 && targets[0].value !== SPECIAL
										? targets[0].value
										: ''),
							episode:
								item?.kind === 'series'
									? {
											season: String(p.parsed?.season ?? 1),
											number: String(p.parsed?.episode ?? 1),
											title: (p.file_name ?? '').replace(/\.[^.]+$/, '').trim()
										}
									: undefined,
							label: p.suggested_label ?? '',
							external: p.external_tracks.map((e) => e.rel_path),
							forced: [...p.suggested_forced],
							generateAudio: p.warnings.includes('no_compatible_audio')
						}
					])
			);
			previews = result;
			defaultMoveRoot(result);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			analyzing = false;
		}
	}


	async function commit() {
		committing = true;
		try {
			// new episodes and specials: create first (in sequence, special numbers go consecutively)
			const targetsOf: Record<string, string | null> = {};
			for (const p of included) {
				const c = choices[p.preview_id!];
				targetsOf[p.preview_id!] =
					c.target === SPECIAL || c.target === NEW_EPISODE ? await createEpisode(id, c, p.file_name ?? '') : c.target || null;
			}
			const move = moveToLibrary && hasLocal && moveRoot ? moveRoot : null;
			globalThis.localStorage?.setItem(MOVE_KEY, moveToLibrary ? '1' : '0');
			if (move) globalThis.localStorage?.setItem(MOVE_ROOT_KEY, move);
			const body: Schemas['CommitRequest'] = {
				lock_metadata: lock,
				move_to_root: move,
				sources: included.map((p) => {
					const c = choices[p.preview_id!];
					return {
						preview_id: p.preview_id!,
						target_item_id: targetsOf[p.preview_id!],
						label: c.label.trim() || null,
						generate_compat_audio: c.generateAudio,
						forced_streams: c.forced,
						external_tracks: p.external_tracks
							.filter((e) => c.external.includes(e.rel_path))
							.map((e) => ({ type: 'local' as const, root_id: e.root_id, rel_path: e.rel_path, language: e.language, forced: e.is_forced }))
					};
				})
			};
			const result = await unwrap(session.client.POST('/api/v1/admin/items/{id}/sources/commit', { params: { path: { id } }, body }));
			toast.success(t('sources.committed', { count: result.length }));
			if (move) toast.success(t('sources.moving', { root: roots.find((r) => r.id === move)?.name ?? '' }));
			await goto(`/items/${id}`, { invalidateAll: true });
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			committing = false;
		}
	}

	let tabs = $derived([
		{ id: 'local', label: t('sources.local') },
		{ id: 'http', label: t('sources.http') },
		...linkSources.map((s) => ({ id: `link:${s.id}`, label: s.name }))
	]);
	let deliveryOptions = $derived([
		{ value: 'proxy', label: t('item.file.proxy') },
		{ value: 'redirect', label: t('item.file.redirect') }
	]);
</script>

{#snippet linksField(placeholder: string, value: string, set: (v: string) => void)}
	<label class="flex flex-col gap-1.5">
		<span class="text-sm font-medium">{t('sources.urls')}</span>
		<textarea
			bind:value={() => value, set}
			rows="5"
			{placeholder}
			class="w-full rounded-lg border border-line bg-surface-2 p-3 font-mono text-xs text-text focus:border-accent focus:outline-none"
		></textarea>
	</label>
{/snippet}

<svelte:head><title>{t('sources.title')} · {session.serverName}</title></svelte:head>

{#if !item}
	<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
{:else}
	<a href="/items/{id}" class="mb-4 inline-flex items-center gap-1.5 text-sm text-muted hover:text-accent"><ArrowLeft size={16} />{item.title}</a>
	<PageHeader title={t('sources.for', { title: item.title })} />

	{#if previews === null}
		<div class="grid gap-6 xl:grid-cols-3">
			<Card class="xl:col-span-2">
				<Tabs {tabs} bind:active={tab} />
				{#if tab === 'local'}
					{#if roots.length === 0}
						<EmptyState title={t('sources.noRoots')}>
							<Button href="/admin/storage">{t('nav.storage')}</Button>
						</EmptyState>
					{:else}
						<div class="mb-4 max-w-xs">
							<SelectField
								label={t('sources.root')}
								options={roots.filter((r) => r.active).map((r) => ({ value: r.id, label: r.name }))}
								bind:value={() => rootId, (v) => ((rootId = v), (selected = []))}
							/>
						</div>
						{#if rootId}
							{#key rootId}<FileBrowser {rootId} bind:selected />{/key}
						{/if}
					{/if}
				{:else if linkSource}
					<div class="flex flex-col gap-4">
						{#if linkSource.description}<p class="text-sm text-muted">{linkSource.description}</p>{/if}
						{@render linksField(linkSource.placeholder || 'https://', linkUrls, (v) => (linkUrls = v))}
						{#if linkSource.password}
							<div class="max-w-xs">
								<TextField
									label={t('sources.filePassword')}
									hint={t('sources.filePasswordHint')}
									type="password"
									autocomplete="new-password"
									data-1p-ignore
									data-lpignore="true"
									data-bwignore
									bind:value={linkPassword}
								/>
							</div>
						{/if}
						<div class="max-w-xs">
							<SelectField label={t('sources.deliveryMode')} options={deliveryOptions} bind:value={linkDelivery} />
						</div>
					</div>
				{:else}
					<div class="flex flex-col gap-4">
						{@render linksField('https://', urls, (v) => (urls = v))}
						<div>
							<p class="mb-2 text-sm font-medium">{t('sources.headers')}</p>
							{#each headers as header, i (i)}
								<div class="mb-2 flex gap-2">
									<TextField aria-label={t('sources.headerName')} placeholder="Authorization" bind:value={header.name} />
									<TextField aria-label={t('sources.headerValue')} type="password" placeholder={t('sources.headerValue')} bind:value={header.value} />
									<Button variant="ghost" aria-label={t('common.remove')} onclick={() => headers.splice(i, 1)}>
										{#snippet icon()}<Trash2 size={16} />{/snippet}
									</Button>
								</div>
							{/each}
							<Button size="sm" variant="ghost" onclick={() => headers.push({ name: '', value: '' })}>
								{#snippet icon()}<Plus size={16} />{/snippet}
								{t('sources.addHeader')}
							</Button>
						</div>
						<div class="max-w-xs">
							<SelectField label={t('sources.deliveryMode')} options={deliveryOptions} bind:value={deliveryMode} />
						</div>
					</div>
				{/if}
			</Card>

			<div class="flex flex-col gap-6">
				<Card title={t('sources.transform')}>
					<SelectField
						options={[{ value: '', label: t('sources.transformAuto') }, ...transforms.map((tr) => ({ value: tr.id, label: tr.id }))]}
						bind:value={() => transformId, (v) => ((transformId = v), (transformConfig = {}))}
					/>
					{#if schema}
						<div class="mt-4"><SchemaForm schema={schema as never} bind:values={transformConfig} /></div>
					{/if}
				</Card>
				<Card>
					<p class="mb-4 text-sm text-muted">{t('sources.selected', { count: sources.length })}</p>
					<Button variant="primary" size="lg" class="w-full" disabled={sources.length === 0} loading={analyzing} onclick={analyze}>
						{#snippet icon()}<ScanSearch size={18} />{/snippet}
						{analyzing ? t('sources.analyzing') : t('sources.analyze')}
					</Button>
				</Card>
			</div>
		</div>
	{:else}
		<div class="flex flex-col gap-4">
			{#each previews as preview, i (preview.preview_id ?? `failed-${i}`)}
				{#if preview.preview_id && choices[preview.preview_id]}
					<PreviewCard {preview} {targets} bind:choice={choices[preview.preview_id]} />
				{:else}
					<PreviewCard {preview} {targets} choice={{ include: false, target: '', label: '', external: [], forced: [], generateAudio: false }} />
				{/if}
			{/each}
		</div>
		<div class="sticky bottom-4 mt-6 flex flex-wrap items-center justify-between gap-4 rounded-2xl border border-line bg-surface/95 p-4 shadow-2xl backdrop-blur">
			<div class="flex flex-wrap items-center gap-x-6 gap-y-3">
				<Switch label={t('sources.lockMetadata')} bind:checked={lock} />
				{#if hasLocal && writableRoots.length > 0}
					<Switch label={t('sources.moveToLibrary')} hint={t('sources.moveToLibraryHint')} bind:checked={moveToLibrary} />
					{#if moveToLibrary}
						<div class="w-48">
							<SelectField label={t('sources.moveRoot')} options={writableRoots.map((r) => ({ value: r.id, label: r.name }))} bind:value={moveRoot} />
						</div>
					{/if}
				{/if}
			</div>
			<div class="flex gap-2">
				<Button variant="ghost" onclick={() => (previews = null)}>{t('common.back')}</Button>
				<Button variant="primary" disabled={included.length === 0} loading={committing} onclick={commit}>
					{t('sources.commit', { count: included.length })}
				</Button>
			</div>
		</div>
	{/if}
{/if}
