<script lang="ts">
	import type { PlayerAdapter, SubtitleTrack } from '@kinovna/player';
	import { t, trackName } from '@kinovna/core';
	import { Captions } from '@lucide/svelte';
	import PlayerMenu from './PlayerMenu.svelte';
	import SubtitleStyleSettings from './SubtitleStyleSettings.svelte';

	/** Subtitle picker for any adapter with the look of subtitles (with mpv also their timing). */
	let {
		adapter,
		subtitles,
		placement = 'up'
	}: { adapter: PlayerAdapter; subtitles: SubtitleTrack[]; placement?: 'up' | 'down' } = $props();

	let selected = $state<string | null>(null);
	let delayMs = $state(0);
	let extras = $derived(adapter.extras());
	let available = $derived(subtitles.filter((s) => s.available));
	let options = $derived([
		{ value: null, label: t('player.subtitlesOff') },
		...available.map((s) => ({ value: s.id, label: label(s) }))
	]);

	function label(s: SubtitleTrack): string {
		const name = trackName(s);
		return s.is_forced ? `${name} (${t('player.forced')})` : name;
	}

	/** Follows the adapter (plan default, the player's own menu, style changes). */
	function subscribe(_node: HTMLElement) {
		const sync = () => {
			selected = adapter.subtitle()?.id ?? null;
			const current = adapter.extras();
			if (current) delayMs = current.subtitleDelay();
		};
		sync();
		const offTracks = adapter.on('tracks', sync);
		const offExtras = adapter.on('extras', sync);
		return () => {
			offTracks();
			offExtras();
		};
	}

	function choose(id: string | null) {
		adapter.setSubtitle(available.find((s) => s.id === id) ?? null);
	}
</script>

{#snippet settings()}
	<SubtitleStyleSettings {extras} {delayMs} />
{/snippet}

{#if available.length > 0}
	<div {@attach subscribe}>
		<PlayerMenu
			icon={Captions}
			title={t('player.subtitles')}
			{options}
			{selected}
			highlight={selected !== null}
			{placement}
			onchoose={choose}
			footer={selected ? settings : undefined}
		/>
	</div>
{/if}
