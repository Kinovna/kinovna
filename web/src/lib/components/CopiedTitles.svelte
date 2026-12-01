<script lang="ts">
	import ConvertCopiesDialog from '#lib/components/ConvertCopiesDialog.svelte';
	import { session } from '#lib/session.ts';
	import { t, unwrap, type Schemas } from '@kinovna/core';
	import { Badge, Button } from '@kinovna/ui';
	import { ArrowRightLeft, Copy } from '@lucide/svelte';

	/** Titles taken over by plugins from other servers, with conversion to regular ones (even after the plugin is uninstalled). */
	let copies = $state.raw<Schemas['CopySourceDto'][]>([]);
	let chosen = $state.raw<Schemas['CopySourceDto'] | null>(null);
	let open = $state(false);

	async function load() {
		try {
			copies = await unwrap(session.client.GET('/api/v1/admin/metadata/copies'));
		} catch {
			copies = [];
		}
	}

	function start(_node: HTMLElement) {
		void load();
	}

	function choose(copy: Schemas['CopySourceDto']) {
		chosen = copy;
		open = true;
	}
</script>

<div {@attach start}>
	{#if copies.length > 0}
		<section class="mb-6 rounded-2xl border border-line bg-surface p-5">
			<h2 class="flex items-center gap-2 font-semibold text-text"><Copy size={18} class="text-accent" />{t('plugins.copies.heading')}</h2>
			<p class="mt-1 text-sm text-muted">{t('plugins.copies.hint')}</p>
			<ul class="mt-4 flex flex-col divide-y divide-line">
				{#each copies as copy (copy.source)}
					<li class="flex flex-wrap items-center gap-3 py-3">
						<div class="min-w-0 flex-1">
							<p class="font-medium text-text">
								{copy.name}
								{#if copy.active}<Badge tone="success">{t('plugins.copies.syncing')}</Badge>{/if}
							</p>
							<p class="text-sm text-muted">{t('plugins.copies.counts', { movies: copy.movies, series: copy.series })}</p>
						</div>
						<Button size="sm" variant="secondary" onclick={() => choose(copy)}>
							{#snippet icon()}<ArrowRightLeft size={14} />{/snippet}
							{t('plugins.copies.convert')}
						</Button>
					</li>
				{/each}
			</ul>
		</section>
	{/if}
</div>

{#if chosen}
	{#key chosen.source}
		<ConvertCopiesDialog copy={chosen} bind:open onconverted={load} />
	{/key}
{/if}
