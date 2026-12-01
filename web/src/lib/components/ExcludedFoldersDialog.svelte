<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, Spinner, toast } from '@kinovna/ui';
	import { ArrowUp, EyeOff, Folder, X } from '@lucide/svelte';

	/** Storage folders that the scan and change watching skip (Temp, work in progress...). */
	let {
		root,
		open = $bindable(false),
		onsaved
	}: { root: Schemas['RootDto']; open?: boolean; onsaved: () => void } = $props();

	// svelte-ignore state_referenced_locally
	let excluded = $state<string[]>([...root.excluded_paths]);
	let listing = $state.raw<Schemas['BrowseResponse'] | null>(null);
	let loading = $state(false);
	let saving = $state(false);

	async function browse(path: string) {
		loading = true;
		try {
			listing = await unwrap(
				session.client.GET('/api/v1/admin/roots/{id}/browse', { params: { path: { id: root.id }, query: { path } } })
			);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			loading = false;
		}
	}

	/** On open: the current list and the storage root. */
	function start(_node: HTMLElement) {
		excluded = [...root.excluded_paths];
		void browse('');
	}

	let folders = $derived((listing?.entries ?? []).filter((e) => e.kind === 'dir'));

	/** Is the folder inside an excluded one (then it cannot be excluded separately)? */
	function insideExcluded(path: string) {
		return excluded.some((dir) => path !== dir && path.startsWith(`${dir}/`));
	}

	function toggle(path: string) {
		excluded = excluded.includes(path) ? excluded.filter((p) => p !== path) : [...excluded, path].sort();
	}

	async function save() {
		saving = true;
		try {
			await unwrap(
				session.client.PUT('/api/v1/admin/roots/{id}', { params: { path: { id: root.id } }, body: { excluded_paths: excluded } })
			);
			toast.success(t('storage.excluded.saved'));
			open = false;
			onsaved();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			saving = false;
		}
	}
</script>

<Dialog bind:open title={t('storage.excluded.title', { name: root.name })} size="lg">
	<div class="flex flex-col gap-5" {@attach start}>
		<p class="text-sm text-muted">{t('storage.excluded.hint')}</p>

		<section>
			<h3 class="mb-2 text-xs font-semibold tracking-wider text-faint uppercase">{t('storage.excluded.list')}</h3>
			{#if excluded.length === 0}
				<p class="text-sm text-faint">{t('storage.excluded.none')}</p>
			{:else}
				<ul class="flex flex-wrap gap-2">
					{#each excluded as dir (dir)}
						<li class="flex items-center gap-1.5 rounded-lg border border-line bg-surface-2 py-1 pr-1 pl-2.5 font-mono text-sm text-text">
							{dir}
							<button
								type="button"
								class="rounded-md p-1 text-muted hover:bg-surface-3 hover:text-text"
								aria-label={t('storage.excluded.remove', { path: dir })}
								onclick={() => toggle(dir)}
							>
								<X size={14} />
							</button>
						</li>
					{/each}
				</ul>
			{/if}
		</section>

		<section>
			<div class="mb-2 flex items-center gap-2">
				<Button size="sm" variant="ghost" disabled={listing?.parent == null} onclick={() => browse(listing?.parent ?? '')}>
					{#snippet icon()}<ArrowUp size={16} />{/snippet}
					{t('storage.excluded.up')}
				</Button>
				<p class="truncate font-mono text-xs text-faint">{root.mount_path}{listing?.path ? `/${listing.path}` : ''}</p>
			</div>
			<div class="max-h-80 overflow-y-auto rounded-xl border border-line">
				{#if loading}
					<div class="flex justify-center py-8 text-accent"><Spinner /></div>
				{:else if folders.length === 0}
					<p class="py-6 text-center text-sm text-faint">{t('storage.excluded.noFolders')}</p>
				{:else}
					<ul class="divide-y divide-line">
						{#each folders as folder (folder.rel_path)}
							{@const isExcluded = excluded.includes(folder.rel_path)}
							{@const inherited = insideExcluded(folder.rel_path)}
							<li class="flex items-center gap-3 px-3 py-2">
								<button
									type="button"
									class="flex min-w-0 flex-1 items-center gap-2 text-left text-sm text-text hover:text-accent"
									onclick={() => browse(folder.rel_path)}
								>
									<Folder size={16} class="shrink-0 text-muted" />
									<span class={['truncate', (isExcluded || inherited) && 'text-faint line-through']}>{folder.name}</span>
								</button>
								{#if !inherited}
									<Button size="sm" variant={isExcluded ? 'secondary' : 'ghost'} onclick={() => toggle(folder.rel_path)}>
										{#snippet icon()}<EyeOff size={14} />{/snippet}
										{isExcluded ? t('storage.excluded.included') : t('storage.excluded.exclude')}
									</Button>
								{/if}
							</li>
						{/each}
					</ul>
				{/if}
			</div>
		</section>
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={saving} onclick={save}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
