<script lang="ts">
	import type { AudioOption, PlayerAdapter } from '@kinovna/player';
	import { t, trackName } from '@kinovna/core';
	import { AudioLines } from '@lucide/svelte';
	import PlayerMenu from './PlayerMenu.svelte';

	/** Audio track picker (only tracks the device plays without conversion). */
	let {
		adapter,
		audio,
		current
	}: { adapter: PlayerAdapter; audio: AudioOption[]; current: number | null } = $props();

	let playable = $derived(audio.filter((a) => a.playable === 'direct' || a.playable === 'generated'));
	// svelte-ignore state_referenced_locally
	let selected = $state(current);
	let options = $derived(playable.map((a) => ({ value: a.stream as number | null, label: label(a) })));

	function label(a: AudioOption): string {
		const parts = [trackName(a), a.codec.toUpperCase()];
		if (a.channels) parts.push(a.channels > 2 ? `${a.channels - 1}.1` : `${a.channels}.0`);
		if (a.is_commentary) parts.push(t('item.commentary'));
		return parts.join(' · ');
	}

	function choose(stream: number | null) {
		const option = playable.find((a) => a.stream === stream);
		if (!option) return;
		selected = stream;
		void adapter.setAudio(option);
	}
</script>

{#if playable.length > 1}
	<PlayerMenu icon={AudioLines} title={t('item.audio')} {options} {selected} onchoose={choose} />
{/if}
