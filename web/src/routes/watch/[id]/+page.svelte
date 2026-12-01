<script lang="ts">
	import ItemActions from '#lib/components/ItemActions.svelte';
	import NextUpOverlay from '#lib/components/NextUpOverlay.svelte';
	import VersionPicker from '#lib/components/VersionPicker.svelte';
	import VideoPlayer from '#lib/components/VideoPlayer.svelte';
	import { session } from '#lib/session.ts';
	import { i18n, isDesktop, t } from '@kinovna/core';
	import { mpvEmbedded } from '@kinovna/player';
	import { Button } from '@kinovna/ui';
	import { ArrowLeft, Download, MonitorX } from '@lucide/svelte';
	import { goto } from '$app/navigation';
	import type { PageProps } from './$types';

	let { data }: PageProps = $props();

	let item = $derived(data.item);
	let plan = $derived(data.plan);
	let back = $derived(`/items/${item.id}`);
	/** Item whose playback just ended (offers the next episode). */
	let endedItem = $state<string | null>(null);
	let heading = $derived(
		item.kind === 'episode'
			? `${t('item.seasonShort', { number: item.season_number ?? '?' })}${t('item.episodeShort', { number: item.episode_number ?? '?' })} · ${item.title}`
			: item.title
	);

	/** mpv in its own window (desktop outside Windows): its OSD offers the next episode. */
	const external = isDesktop() && !mpvEmbedded();
	/** mpv draws the video below this page. */
	const embedded = mpvEmbedded();

	function ended() {
		// nothing follows: the idle mpv would only show black, go back to the title
		if (embedded && !plan.next_item_id) void goto(back, { replace: true, invalidateAll: true });
		else endedItem = item.id;
	}

	/** Plays the same version again from a position (after the player failed). */
	function retry(positionMs: number) {
		const query = new URLSearchParams({ file: plan.media_file_id, t: String(Math.round(positionMs)) });
		void goto(`/watch/${item.id}?${query}`, { replace: true, invalidateAll: true });
	}

	/** Plays again with the remembered version (after choosing another one) from a position. */
	function restart(positionMs: number) {
		void goto(`/watch/${item.id}?t=${Math.round(positionMs)}`, { replace: true, invalidateAll: true });
	}

	/** `video_codec:vc1` → translated sentence when known, otherwise the raw code. */
	function reasonText(reason: string): string {
		const [code, value = ''] = reason.split(/:(.*)/s);
		const key = `player.reason.${code}`;
		return i18n.has(key) ? t(key, { value: value.toUpperCase() }) : reason;
	}
</script>

<svelte:head><title>{item.title} · {session.serverName}</title></svelte:head>

<main class={['fixed inset-0', !embedded && 'bg-black']}>
	{#if plan.url}
		<VideoPlayer
			{plan}
			itemId={item.id}
			title={heading}
			poster={item.images.backdrop ? `${item.images.backdrop}&w=1920` : null}
			{back}
			onended={ended}
			onnext={() => plan.next_item_id && goto(`/watch/${plan.next_item_id}`, { replace: true })}
			onclosed={() => goto(back, { replace: true, invalidateAll: true })}
			onretry={retry}
		>
			{#snippet toolbar(positionMs: number, pause: () => void)}
				<ItemActions itemId={item.id} actions={data.actions} variant="player" onform={pause} />
				<VersionPicker itemId={item.id} versions={item.versions} selected={item.preferred_version_id ?? null} variant="player" onchosen={() => restart(positionMs)} />
			{/snippet}
		</VideoPlayer>
		{#if !external && endedItem === item.id && plan.next_item_id}
			<NextUpOverlay nextId={plan.next_item_id} ondismiss={() => (endedItem = null)} />
		{/if}
	{:else}
		<div class="flex size-full items-center justify-center p-6">
			{#if item.images.backdrop}
				<img src="{item.images.backdrop}&w=1920" alt="" class="absolute inset-0 size-full object-cover opacity-20" />
			{/if}
			<div class="relative flex max-w-lg flex-col items-center gap-4 rounded-2xl border border-line bg-surface/90 p-8 text-center shadow-2xl backdrop-blur">
				<MonitorX size={40} class="text-accent" />
				<h1 class="text-xl font-semibold text-text">
					{plan.method === 'unsupported' ? t('player.unsupported') : t('player.needsConversion')}
				</h1>
				<p class="text-sm text-muted">
					{plan.method === 'unsupported' ? t('player.unsupportedHint') : t('player.needsConversionHint')}
				</p>
				{#if plan.reasons.length > 0}
					<ul class="w-full space-y-1 rounded-lg bg-surface-2 p-3 text-left text-sm text-muted">
						{#each plan.reasons as reason (reason)}
							<li>• {reasonText(reason)}</li>
						{/each}
					</ul>
				{/if}
				<div class="flex flex-wrap justify-center gap-2">
					<VersionPicker itemId={item.id} versions={item.versions} selected={item.preferred_version_id ?? null} onchosen={() => restart(plan.resume_ms)} />
					<Button href={back}>
						{#snippet icon()}<ArrowLeft size={16} />{/snippet}
						{t('common.back')}
					</Button>
					{#if plan.download_url}
						<Button variant="primary" href={plan.download_url}>
							{#snippet icon()}<Download size={16} />{/snippet}
							{t('player.download')}
						</Button>
					{/if}
				</div>
			</div>
		</div>
	{/if}
</main>
