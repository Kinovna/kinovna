<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Spinner } from '@kinovna/ui';
	import { ArrowUp, Folder } from '@lucide/svelte';

	/** Browses folders under KINOVNA_MEDIA_BASE and picks one (absolute path). */
	let { onpick }: { onpick: (absolute: string, name: string) => void } = $props();


	let listing = $state.raw<Schemas['SystemBrowseResponse'] | null>(null);
	let error = $state<string | null>(null);
	let loading = $state(false);

	async function open(path: string) {
		loading = true;
		error = null;
		try {
			listing = await unwrap(session.client.GET('/api/v1/admin/system/browse', { params: { query: { path } } }));
		} catch (e) {
			error = errorMessage(e);
		} finally {
			loading = false;
		}
	}
	open('');
</script>

<div class="flex flex-col gap-3">
	<div class="flex items-center gap-2">
		<Button
			size="sm"
			variant="ghost"
			disabled={listing?.parent == null}
			onclick={() => listing?.parent != null && open(listing.parent)}
			aria-label={t('sources.up')}
		>
			{#snippet icon()}<ArrowUp size={16} />{/snippet}
		</Button>
		<code class="flex-1 truncate rounded-lg bg-surface-2 px-3 py-1.5 text-xs text-muted">{listing?.absolute ?? '…'}</code>
	</div>
	<div class="h-64 overflow-y-auto rounded-xl border border-line bg-bg/60">
		{#if loading}
			<div class="flex h-full items-center justify-center text-accent"><Spinner /></div>
		{:else if error}
			<p class="p-4 text-sm text-danger">{error}</p>
		{:else if listing}
			{#each listing.dirs as dir (dir.path)}
				<button
					type="button"
					class="flex w-full items-center gap-3 px-4 py-2.5 text-left text-sm text-text hover:bg-surface-2"
					onclick={() => open(dir.path)}
				>
					<Folder size={16} class="shrink-0 text-accent" />
					<span class="truncate">{dir.name}</span>
				</button>
			{:else}
				<p class="p-4 text-sm text-muted">{t('common.none')}</p>
			{/each}
		{/if}
	</div>
	{#if listing && listing.path !== ''}
		<Button variant="primary" onclick={() => listing && onpick(listing.absolute, listing.path.split('/').at(-1) ?? '')}>
			{t('storage.chooseThis')}
		</Button>
	{/if}
</div>
