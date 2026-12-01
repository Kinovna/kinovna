<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Tabs, TextField, toast } from '@kinovna/ui';
	import FileBrowser from './FileBrowser.svelte';
	import LocateFile from './LocateFile.svelte';

	/** New location of a missing or unreachable version: a file in the storage folder, or a new URL. */
	let {
		fileId,
		source,
		open = $bindable(false),
		onrelinked
	}: { fileId: string; source: Schemas['SourceDto']; open?: boolean; onrelinked: () => void } = $props();

	let picked = $state<string[]>([]);
	// svelte-ignore state_referenced_locally
	let url = $state(source.url ?? '');
	let busy = $state(false);

	let local = $derived(source.kind === 'local' && source.root_id != null);
	let folder = $derived(source.rel_path?.split('/').slice(0, -1).join('/') ?? '');
	/** Search all storages, or browse the storage of the original file. */
	let mode = $state<'search' | 'browse'>('search');
	let found = $state<{ root_id: string; rel_path: string } | null>(null);
	let target = $derived(
		mode === 'search' ? found : picked.length === 1 && source.root_id ? { root_id: source.root_id, rel_path: picked[0] } : null
	);
	let ready = $derived(local ? target !== null : url.trim() !== '' && url.trim() !== source.url);
	/** Searches by the original file name without extension and extras (`Film (1981) - BIG.mkv` -> `Film`). */
	let query = $derived(
		(source.rel_path?.split('/').pop() ?? '')
			.replace(/\.[^.]+$/, '')
			.split(/ - |\(|\[/)[0]
			.trim()
	);

	async function save() {
		busy = true;
		try {
			const body =
				local && target
					? { type: 'local' as const, root_id: target.root_id, rel_path: target.rel_path }
					: { type: 'http' as const, url: url.trim() };
			await unwrap(session.client.POST('/api/v1/admin/files/{id}/relink', { params: { path: { id: fileId } }, body }));
			toast.success(t('pending.moved.relinked'));
			open = false;
			onrelinked();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open title={t('item.file.fixPath')} size="lg">
	<div class="flex flex-col gap-4">
		<p class="text-sm text-muted">{t('item.file.fixPathHint')}</p>
		<p class="truncate font-mono text-xs text-faint line-through" title={source.rel_path ?? source.url ?? ''}>
			{source.rel_path ?? source.url}
		</p>
		{#if local && source.root_id}
			<Tabs
				tabs={[
					{ id: 'search', label: t('item.file.locateTab') },
					{ id: 'browse', label: t('item.file.browseTab') }
				]}
				bind:active={() => mode, (v) => (mode = v as 'search' | 'browse')}
			/>
			<!-- both stay loaded: switching the tab does not start the search again -->
			<div class:hidden={mode !== 'search'}><LocateFile {fileId} {query} bind:selected={found} /></div>
			<div class:hidden={mode !== 'browse'}>
				<FileBrowser rootId={source.root_id} start={folder} single bind:selected={picked} />
			</div>
		{:else}
			<TextField label={t('item.file.newUrl')} type="url" placeholder="https://" bind:value={url} />
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} disabled={!ready} onclick={save}>{t('item.file.fixPath')}</Button>
	{/snippet}
</Dialog>
