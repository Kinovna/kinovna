<script lang="ts">
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, cardText, errorMessage, formatDateTime, i18n, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Spinner, confirm, toast } from '@kinovna/ui';
	import { RotateCcw, Trash2 } from '@lucide/svelte';

	/**
	 * What needs attention: failed jobs in the last 24 h, or missing and unavailable versions
	 * (with `root` only from one storage - link from the storage card).
	 */
	let {
		show = $bindable(null),
		root = null,
		onchange
	}: {
		show?: 'jobs' | 'files' | null;
		root?: { id: string; name: string } | null;
		/** Something was removed from the library (refresh counts). */
		onchange?: () => void;
	} = $props();

	type Attention = Schemas['AttentionDto'];
	type Summary = Schemas['ItemSummaryDto'];

	let data = $state<Attention | null>(null);
	let retrying = $state<string | null>(null);
	let canRetry = $derived(session.can(PERMISSIONS.tasksRun));
	let canRemove = $derived(session.can(PERMISSIONS.libraryDelete));
	/** Versions currently being removed. */
	let removing = $state<string[]>([]);
	let open = $derived(show !== null);

	async function load() {
		data = null;
		try {
			data = await unwrap(session.client.GET('/api/v1/admin/overview/attention', { params: { query: { root: root?.id } } }));
		} catch (e) {
			toast.error(errorMessage(e));
			show = null;
		}
	}

	/** Fresh data on open. */
	function init(_node: HTMLElement) {
		void load();
	}

	async function retry(id: string) {
		retrying = id;
		try {
			await unwrap(session.client.POST('/api/v1/admin/jobs/{id}/retry', { params: { path: { id } } }));
			toast.success(t('overview.attention.retried'));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			retrying = null;
		}
	}

	/** Removes versions from the library (files on disk are not touched). */
	async function remove(ids: string[]) {
		const ok = await confirm(
			ids.length === 1
				? { title: t('item.file.remove'), message: t('item.file.removeConfirm'), confirmLabel: t('common.remove'), danger: true }
				: {
						title: t('overview.attention.removeAll', { count: ids.length }),
						message: t('overview.attention.removeAllConfirm', { count: ids.length }),
						confirmLabel: t('common.remove'),
						danger: true
					}
		);
		if (!ok) return;
		removing = ids;
		let removed = 0;
		for (const id of ids) {
			try {
				await unwrap(session.client.DELETE('/api/v1/admin/files/{id}', { params: { path: { id } } }));
				removed++;
			} catch (e) {
				toast.error(errorMessage(e));
				break;
			}
		}
		removing = [];
		if (removed) {
			toast.success(t('overview.attention.removed', { count: removed }));
			onchange?.();
		}
		await load();
	}

	function kindLabel(kind: string): string {
		const key = `overview.attention.job.${kind}`;
		return i18n.has(key) ? t(key) : kind;
	}
</script>

{#snippet title(item: Summary | null | undefined)}
	{#if item}
		{@const text = cardText(item)}
		<a href="/items/{item.id}" class="font-medium text-text hover:text-accent" onclick={() => (show = null)}>{text.title}</a>
		{#if item.kind === 'episode'}<span class="text-sm text-muted"> · {text.subtitle}</span>{:else if item.year}<span class="text-sm text-muted"> ({item.year})</span>{/if}
	{:else}
		<span class="text-muted">{t('overview.attention.noItem')}</span>
	{/if}
{/snippet}

<Dialog
	{open}
	size="lg"
	title={show === 'jobs' ? t('overview.failedJobs') : root ? `${t('overview.missingFiles')} · ${root.name}` : t('overview.missingFiles')}
	onclose={() => (show = null)}
>
	<div {@attach init}>
		{#if !data}
			<div class="flex justify-center py-8"><Spinner /></div>
		{:else if show === 'jobs'}
			{#if data.failed_jobs.length === 0}
				<p class="text-sm text-muted">{t('overview.attention.none')}</p>
			{:else}
				<p class="mb-3 text-sm text-muted">{t('overview.attention.jobsHint')}</p>
				<ul class="flex flex-col divide-y divide-line">
					{#each data.failed_jobs as job (job.id)}
						<li class="flex items-start gap-3 py-3">
							<div class="min-w-0 flex-1">
								<p>{@render title(job.item)}</p>
								<p class="mt-0.5 text-xs text-faint">{kindLabel(job.kind)} · {formatDateTime(job.failed_at)} · {t('overview.attention.attempts', { count: job.attempts })}</p>
								{#if job.error}<p class="mt-1 text-sm break-words text-danger">{job.error}</p>{/if}
							</div>
							{#if canRetry}
								<Button size="sm" variant="ghost" loading={retrying === job.id} onclick={() => retry(job.id)}>
									{#snippet icon()}<RotateCcw size={14} />{/snippet}
									{t('overview.attention.retry')}
								</Button>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		{:else if data.unavailable_files.length === 0}
			<p class="text-sm text-muted">{t('overview.attention.none')}</p>
		{:else}
			{@const files = data.unavailable_files}
			<div class="mb-3 flex flex-wrap items-start gap-3">
				<p class="min-w-0 flex-1 text-sm text-muted">{t('overview.attention.filesHint')}</p>
				{#if canRemove && files.length > 1}
					<Button size="sm" variant="danger" loading={removing.length > 1} disabled={removing.length > 0} onclick={() => remove(files.map((f) => f.id))}>
						{#snippet icon()}<Trash2 size={14} />{/snippet}
						{t('overview.attention.removeAll', { count: files.length })}
					</Button>
				{/if}
			</div>
			<ul class="flex flex-col divide-y divide-line">
				{#each files as file (file.id)}
					<li class="flex items-start gap-3 py-3">
						<div class="min-w-0 flex-1">
							<p>{@render title(file.item)}{#if file.label}<span class="text-sm text-muted"> · {file.label}</span>{/if}</p>
							<p class="mt-0.5 text-xs font-semibold text-danger">{t(`overview.attention.status.${file.status}`)}</p>
							{#if file.path}
								<p class="mt-1 font-mono text-xs break-all text-muted">{file.root ? `${file.root}: ` : ''}{file.path}</p>
							{:else}
								<p class="mt-1 text-xs text-muted">{t('overview.attention.httpSource')}</p>
							{/if}
						</div>
						{#if canRemove}
							<Button size="sm" variant="ghost" loading={removing.length === 1 && removing[0] === file.id} disabled={removing.length > 0} onclick={() => remove([file.id])}>
								{#snippet icon()}<Trash2 size={14} />{/snippet}
								{t('item.file.remove')}
							</Button>
						{/if}
					</li>
				{/each}
			</ul>
		{/if}
	</div>
</Dialog>
