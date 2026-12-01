<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Dialog, toast } from '@kinovna/ui';
	import { ArrowRightLeft, Check } from '@lucide/svelte';

	/**
	 * Converts titles taken over by a plugin from another server (Jellyfin...) into regular titles that are
	 * refreshed from TMDB/IMDb. `decide` = the question after disabling or uninstalling the plugin (keep as
	 * a copy / convert), otherwise conversion from the copies overview.
	 */
	let {
		copy,
		open = $bindable(false),
		decide = false,
		onconverted
	}: {
		copy: Schemas['CopySourceDto'];
		open?: boolean;
		decide?: boolean;
		onconverted?: () => void;
	} = $props();

	let busy = $state(false);
	let total = $derived(copy.movies + copy.series);

	async function convert() {
		busy = true;
		try {
			const result = await unwrap(
				session.client.POST('/api/v1/admin/metadata/copies/{source}/convert', { params: { path: { source: copy.source } } })
			);
			toast.success(t('plugins.copies.converted', { tmdb: result.tmdb, imdb: result.imdb, kept: result.kept }));
			if (result.refresh_started) toast.info(t('plugins.copies.refreshStarted'));
			open = false;
			onconverted?.();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<Dialog bind:open title={t('plugins.copies.title', { name: copy.name })}>
	<div class="flex flex-col gap-4 text-sm">
		<p class="text-text">
			{t('plugins.copies.question', { name: copy.name, movies: copy.movies, series: copy.series, total })}
		</p>
		<ul class="flex flex-col gap-2 text-muted">
			<li class="flex gap-2"><Check size={16} class="mt-0.5 shrink-0 text-accent" />{t('plugins.copies.benefit')}</li>
			<li class="flex gap-2"><Check size={16} class="mt-0.5 shrink-0 text-accent" />{t('plugins.copies.locked')}</li>
		</ul>
		<p class="text-xs text-faint">{t('plugins.copies.keepHint', { name: copy.name })}</p>
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (open = false)}>
			{decide ? t('plugins.copies.keep') : t('common.cancel')}
		</Button>
		<Button variant="primary" loading={busy} onclick={convert}>
			{#snippet icon()}<ArrowRightLeft size={16} />{/snippet}
			{t('plugins.copies.convert')}
		</Button>
	{/snippet}
</Dialog>
