<script lang="ts">
	import { candidateKey, sourceBody } from '#lib/metadata-sources.svelte.ts';
	import IdentifyProgress from '#lib/components/IdentifyProgress.svelte';
	import MovedFileCard from '#lib/components/MovedFileCard.svelte';
	import PendingOverview from '#lib/components/PendingOverview.svelte';
	import PendingGroupCard, { groupPending, type Candidate, type Pending, type PendingGroup } from '#lib/components/PendingGroup.svelte';
	import TmdbSearch from '#lib/components/TmdbSearch.svelte';
	import { liveReload } from '#lib/live.svelte.ts';
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, EmptyState, PageHeader, Switch, toast } from '@kinovna/ui';
	import { ScanSearch, Sparkles } from '@lucide/svelte';
	import { goto, invalidateAll } from '$app/navigation';
	import { page } from '$app/state';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	/** Moved library files are confirmed separately (path update instead of adding). */
	let moved = $derived(data.files.filter((f) => f.moved_file && !f.dismissed).map((f) => ({ ...f, moved_file: f.moved_file! })));
	let groups = $derived(groupPending(data.files.filter((f) => !(f.moved_file && !f.dismissed))));
	/** Overview counts only what still waits (not dismissed, not moved). */
	let waiting = $derived(data.files.filter((f) => !f.dismissed && !f.moved_file));
	let waitingGroups = $derived(groupPending(waiting));

	liveReload(['pending_added', 'scan_finished', 'file_status_changed', 'file_added', 'item_added'], 'kinovna:pending');
	let busyKey = $state<string | null>(null);
	let choosing = $state<PendingGroup | null>(null);
	let chooseOpen = $state(false);
	let chooseBusy = $state<string | null>(null);

	/** Continues in the regular "add files" flow with the found files preselected. */
	async function openSources(group: PendingGroup, itemId: string) {
		const query = new URLSearchParams({ root: group.rootId });
		for (const file of group.files.filter((f) => !f.dismissed)) query.append('path', file.rel_path);
		await goto(`/items/${itemId}/sources?${query}`);
	}

	async function addWith(group: PendingGroup, candidate: Candidate) {
		const itemId =
			candidate.existing_item_id ??
			(await unwrap(session.client.POST('/api/v1/admin/items', { body: { kind: candidate.kind, ...sourceBody(candidate) } }))).id;
		await openSources(group, itemId);
	}

	async function add(group: PendingGroup) {
		if (!group.suggestion) return;
		busyKey = group.key;
		try {
			await addWith(group, group.suggestion);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busyKey = null;
		}
	}

	function choose(group: PendingGroup) {
		choosing = group;
		chooseOpen = true;
	}

	async function pick(candidate: Candidate) {
		if (!choosing) return;
		chooseBusy = candidateKey(candidate);
		try {
			await addWith(choosing, candidate);
			chooseOpen = false;
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			chooseBusy = null;
		}
	}

	async function createManual() {
		const group = choosing;
		if (!group) return;
		try {
			const item = await unwrap(
				session.client.POST('/api/v1/admin/items', { body: { kind: group.kind, title: group.title, year: group.year } })
			);
			chooseOpen = false;
			await openSources(group, item.id);
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function setDismissed(files: Pending[], dismissed: boolean) {
		const path = dismissed ? '/api/v1/admin/pending/{id}/dismiss' : '/api/v1/admin/pending/{id}/restore';
		try {
			await Promise.all(files.map((f) => unwrap(session.client.POST(path, { params: { path: { id: f.id } } }))));
			await invalidateAll();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	/** Identifying the queue is a scheduled job (Scheduled tasks); the page starts it and follows the progress. */
	const IDENTIFY_TASK = 'identify_found';
	let identify = $state.raw<Schemas['TaskDto'] | null>(null);
	let starting = $state(false);
	let identifying = $derived(identify?.running != null);

	async function loadIdentify() {
		try {
			const previous = identify;
			identify = await unwrap(session.client.GET('/api/v1/admin/tasks/{id}', { params: { path: { id: IDENTIFY_TASK } } }));
			// just finished: result of the last run and a fresh queue
			if (previous?.running && !identify.running) {
				const result = (identify.last_run?.result ?? {}) as { imported?: number; suggested?: number; remaining?: number };
				toast.success(
					t('pending.identifyDone', { imported: result.imported ?? 0, suggested: result.suggested ?? 0, remaining: result.remaining ?? 0 })
				);
				await invalidateAll();
			}
		} catch {
			// progress is just extra information; the page works without it
		}
	}

	/** State on page open (the job may have run on schedule or from another window). */
	function watchIdentify(_node: HTMLElement) {
		void loadIdentify();
	}

	// while running, progress every two seconds
	$effect(() => {
		if (!identifying) return;
		const timer = setInterval(loadIdentify, 2000);
		return () => clearInterval(timer);
	});

	async function startIdentify() {
		starting = true;
		try {
			identify = await unwrap(session.client.POST('/api/v1/admin/tasks/{id}/run', { params: { path: { id: IDENTIFY_TASK } } }));
			toast.info(t('pending.identifyStarted'));
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			starting = false;
		}
	}

	function toggleDismissed(show: boolean) {
		const url = new URL(page.url.href);
		if (show) url.searchParams.set('dismissed', '1');
		else url.searchParams.delete('dismissed');
		goto(url, { replace: true });
	}
</script>

<svelte:head><title>{t('pending.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('pending.title')} description={t('pending.description')}>
	{#snippet actions()}
		<Button
			variant="secondary"
			loading={starting || identifying}
			disabled={starting || identifying}
			onclick={startIdentify}
			title={t('pending.identifyHint')}
		>
			{#snippet icon()}<Sparkles size={16} />{/snippet}
			{#if identify?.running}
				{t('pending.identifyProgress', { percent: Math.round((identify.running.progress ?? 0) * 100) })}
			{:else}
				{t('pending.identify')}
			{/if}
		</Button>
		<Switch label={t('pending.showDismissed')} checked={data.dismissed} onchange={toggleDismissed} />
	{/snippet}
</PageHeader>

<div class="contents" {@attach watchIdentify}></div>
{#if identify?.running}
	<IdentifyProgress progress={identify.running.progress} />
{/if}

{#if waiting.length > 0 || moved.length > 0}
	<PendingOverview files={waiting} groups={waitingGroups} moved={moved.length} rootId={data.rootId ?? null} />
{/if}

{#if moved.length > 0}
	<section class="mb-8">
		<h2 class="text-xs font-semibold tracking-wider text-faint uppercase">{t('pending.moved.title')}</h2>
		<p class="mt-1 mb-3 text-sm text-muted">{t('pending.moved.hint')}</p>
		<div class="grid gap-4 xl:grid-cols-2">
			{#each moved as file (file.id)}
				<MovedFileCard {file} onchange={() => invalidateAll()} ondismiss={() => setDismissed([file], true)} />
			{/each}
		</div>
	</section>
{/if}

{#if groups.length === 0 && moved.length === 0}
	<EmptyState title={t('pending.empty')} message={t('pending.emptyHint')}>
		{#snippet icon()}<ScanSearch size={40} />{/snippet}
		<Button variant="primary" href="/admin/storage">{t('nav.storage')}</Button>
	</EmptyState>
{:else}
	<div class="grid gap-4 xl:grid-cols-2">
		{#each groups as group (group.key)}
			<PendingGroupCard
				{group}
				busy={busyKey === group.key}
				onadd={() => add(group)}
				onchoose={() => choose(group)}
				ondismiss={(files) => setDismissed(files, true)}
				onrestore={(file) => setDismissed([file], false)}
			/>
		{/each}
	</div>
{/if}

<Dialog bind:open={chooseOpen} title={t('pending.chooseTitle')} size="lg">
	{#if choosing}
		{#key choosing.key}
			<TmdbSearch
				kind={choosing.kind === 'series' ? 'tv' : 'movie'}
				initialQuery={choosing.title}
				initialYear={choosing.year ?? null}
				autoSearch
				actionLabel={t('add.addThis')}
				busyKey={chooseBusy}
				pickExisting
				onpick={pick}
			/>
		{/key}
	{/if}
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (chooseOpen = false)}>{t('common.cancel')}</Button>
		{#if choosing}
			<Button onclick={createManual}>{t('pending.createManual', { title: choosing.title })}</Button>
		{/if}
	{/snippet}
</Dialog>
