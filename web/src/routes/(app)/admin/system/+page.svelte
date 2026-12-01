<script lang="ts">
	import { session } from '#lib/session.ts';
	import { PERMISSIONS, errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Card, PageHeader, Spinner, toast } from '@kinovna/ui';
	import { CircleCheck, CircleX, RefreshCw } from '@lucide/svelte';

	let info = $state.raw<Schemas['SystemInfo'] | null>(null);
	let logs = $state.raw<Record<string, unknown>[]>([]);
	let loading = $state(false);
	let loaded = $state(false);
	/** Information and logs are separate permissions. */
	const canInfo = $derived(session.can(PERMISSIONS.systemInfo));
	const canLogs = $derived(session.can(PERMISSIONS.systemLogs));

	async function load() {
		loading = true;
		try {
			[info, logs] = await Promise.all([
				canInfo ? unwrap(session.client.GET('/api/v1/admin/system/info')) : null,
				canLogs
					? (unwrap(session.client.GET('/api/v1/admin/system/logs', { params: { query: { limit: 200 } } })) as Promise<Record<string, unknown>[]>)
					: []
			]);
			loaded = true;
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			loading = false;
		}
	}
	load();

	function field(entry: Record<string, unknown>, key: string): string {
		const fields = entry.fields as Record<string, unknown> | undefined;
		return String(fields?.[key] ?? entry[key] ?? '');
	}

	const LEVEL: Record<string, string> = { ERROR: 'text-danger', WARN: 'text-accent', INFO: 'text-info', DEBUG: 'text-muted', TRACE: 'text-faint' };
</script>

<svelte:head><title>{t('system.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('system.title')}>
	{#snippet actions()}
		<Button {loading} onclick={load}>
			{#snippet icon()}<RefreshCw size={16} />{/snippet}
			{t('common.refresh')}
		</Button>
	{/snippet}
</PageHeader>

{#if !loaded}
	<div class="flex justify-center py-24 text-accent"><Spinner size={32} /></div>
{:else}
	<div class="grid gap-6 lg:grid-cols-3">
		{#if info}
		<Card title={t('system.version')}>
			<p class="font-mono text-2xl text-text">{info.version}</p>
			<p class="mt-4 text-sm text-muted">{t('system.database')}</p>
			<p class={['flex items-center gap-2 text-sm', info.database.ok ? 'text-success' : 'text-danger']}>
				{#if info.database.ok}<CircleCheck size={16} />{:else}<CircleX size={16} />{/if}
				{info.database.version ?? '–'}
			</p>
		</Card>
		<Card title={t('system.tools')}>
			<ul class="flex flex-col gap-2">
				{#each info.tools as tool (tool.name)}
					<li class={['flex items-start gap-2 text-sm', tool.ok ? 'text-success' : 'text-danger']}>
						{#if tool.ok}<CircleCheck size={16} class="mt-0.5 shrink-0" />{:else}<CircleX size={16} class="mt-0.5 shrink-0" />{/if}
						<span><span class="font-medium">{tool.name}</span> <span class="text-muted">{tool.message}</span></span>
					</li>
				{/each}
			</ul>
		</Card>
		<Card title={t('system.dataDir')}>
			{#each [info.data_dir, info.media_base] as dir, i (i)}
				<p class="text-sm text-muted">{i === 0 ? t('system.dataDir') : t('system.mediaBase')}</p>
				<p class="mb-3 truncate font-mono text-xs text-text">{dir.path}</p>
				{#if dir.disk}<p class="-mt-2 mb-3 text-xs text-faint">{t('storage.free', { free: formatBytes(dir.disk.free_bytes), total: formatBytes(dir.disk.total_bytes) })}</p>{/if}
			{/each}
		</Card>
		{/if}
		{#if canLogs}
		<Card title={t('system.logs')} class="lg:col-span-3">
			{#if logs.length === 0}
				<p class="text-sm text-muted">{t('system.noLogs')}</p>
			{:else}
				<div class="max-h-[32rem] overflow-auto rounded-xl bg-bg/60 p-3 font-mono text-xs">
					{#each logs as entry, i (i)}
						{@const level = String(entry.level ?? '')}
						<div class="flex gap-3 py-0.5 whitespace-nowrap">
							<span class="text-faint">{String(entry.timestamp ?? '').slice(11, 19)}</span>
							<span class={['w-12 shrink-0', LEVEL[level] ?? 'text-muted']}>{level}</span>
							<span class="text-muted">{String(entry.target ?? '')}</span>
							<span class="text-text">{field(entry, 'message')}</span>
						</div>
					{/each}
				</div>
			{/if}
		</Card>
		{/if}
	</div>
{/if}
