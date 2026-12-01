<script lang="ts">
	import { candidateKey, sourceBody } from '#lib/metadata-sources.svelte.ts';
	import TmdbSearch from '#lib/components/TmdbSearch.svelte';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Card, PageHeader, SelectField, Spinner, TextField, toast } from '@kinovna/ui';
	import { FileVideo } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';

	/** Files handed over to add (`?root=…&path=…`, e.g. from the file manager plugin). */
	const handover = (() => {
		const q = page.url.searchParams;
		const root = q.get('root');
		const paths = q.getAll('path').filter(Boolean);
		return root && paths.length > 0 ? { root, paths } : null;
	})();

	let kind = $state<'movie' | 'tv'>('movie');
	let busyKey = $state<string | null>(null);
	/** Name parsed from the handed-over file (pre-fills the search), `undefined` = still parsing. */
	let parsed = $state.raw<Schemas['ParsedNameDto'] | null | undefined>(handover ? undefined : null);

	let manualKind = $state('movie');
	let manualTitle = $state('');
	let manualYear = $state('');
	let manualBusy = $state(false);

	/** Title, year and kind from the file name for the TMDB search and the manual form. */
	function parseHandover(_node: HTMLElement) {
		if (!handover) return;
		void (async () => {
			try {
				const result = await unwrap(session.client.GET('/api/v1/admin/parse-name', { params: { query: { path: handover.paths[0] } } }));
				if (result.kind === 'tv') kind = 'tv';
				manualKind = result.kind === 'tv' ? 'series' : 'movie';
				manualTitle = result.title;
				manualYear = result.year ? String(result.year) : '';
				parsed = result;
			} catch {
				parsed = null;
			}
		})();
	}

	/** Straight to adding files (passed files are analyzed immediately). */
	async function addFilesTo(itemId: string) {
		const query = new URLSearchParams();
		if (handover) {
			query.set('root', handover.root);
			for (const path of handover.paths) query.append('path', path);
		}
		await goto(`/items/${itemId}/sources${handover ? `?${query}` : ''}`);
	}

	async function create(body: Schemas['CreateItem']) {
		const item = await unwrap(session.client.POST('/api/v1/admin/items', { body }));
		await addFilesTo(item.id);
	}

	async function pick(candidate: Schemas['TmdbCandidate']) {
		busyKey = candidateKey(candidate);
		try {
			// the title is already in the library: files go to it, no new one is created
			if (candidate.existing_item_id) await addFilesTo(candidate.existing_item_id);
			else await create({ kind: candidate.kind, ...sourceBody(candidate) });
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busyKey = null;
		}
	}

	async function createManual(event: SubmitEvent) {
		event.preventDefault();
		manualBusy = true;
		try {
			await create({ kind: manualKind, title: manualTitle.trim(), year: manualYear ? Number(manualYear) : null });
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			manualBusy = false;
		}
	}
</script>

<svelte:head><title>{t('add.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('add.title')} description={t('add.description')} />

{#if handover}
	<div class="mb-6 flex items-start gap-3 rounded-2xl border border-line bg-surface p-4" {@attach parseHandover}>
		<FileVideo size={20} class="mt-0.5 shrink-0 text-accent" />
		<div class="min-w-0">
			<p class="font-semibold text-text">{t('add.fromFiles', { count: handover.paths.length })}</p>
			{#each handover.paths as path (path)}<p class="truncate text-sm text-muted">{path}</p>{/each}
			<p class="mt-1 text-xs text-faint">{t('add.fromFilesHint')}</p>
		</div>
	</div>
{/if}

<div class="grid gap-6 xl:grid-cols-3">
	<Card class="xl:col-span-2">
		{#if parsed === undefined}
			<div class="flex justify-center py-10"><Spinner size={28} /></div>
		{:else}
			<TmdbSearch
				bind:kind
				initialQuery={parsed?.title ?? ''}
				initialYear={parsed?.year ?? null}
				autoSearch={Boolean(parsed)}
				actionLabel={t('add.addThis')}
				{busyKey}
				pickExisting={handover !== null}
				onpick={pick}
			/>
		{/if}
	</Card>
	<Card title={t('add.manual')} description={t('add.manualHint')}>
		<form class="flex flex-col gap-4" onsubmit={createManual}>
			<SelectField
				label={t('add.type')}
				options={[
					{ value: 'movie', label: t('item.kind.movie') },
					{ value: 'series', label: t('item.kind.series') }
				]}
				bind:value={manualKind}
			/>
			<TextField label={t('item.title')} bind:value={manualTitle} required />
			<TextField label={t('item.year')} type="number" bind:value={manualYear} />
			<Button type="submit" loading={manualBusy}>{t('add.manualCreate')}</Button>
		</form>
	</Card>
</div>
