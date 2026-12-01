<script lang="ts">
	import { t, type Schemas } from '@kinovna/core';
	import { SkipForward } from '@lucide/svelte';

	/**
	 * "Skip intro / recap / credits..." button when playback is inside a segment from a plugin.
	 * For end credits followed by another episode it offers the next episode directly.
	 */
	let {
		segments,
		positionMs,
		onseek,
		onnext
	}: {
		segments: Schemas['SegmentDto'][];
		/** Position in media time. */
		positionMs: number;
		onseek: (ms: number) => void;
		onnext?: () => void;
	} = $props();

	/** The button is not shown during the last second of the segment (the end would come on its own anyway). */
	let active = $derived(segments.find((s) => positionMs >= s.start_ms && positionMs < s.end_ms - 1000) ?? null);
	let next = $derived(active?.kind === 'credits' && onnext ? onnext : null);
	let label = $derived.by(() => {
		if (!active) return '';
		if (next) return t('player.segment.next');
		switch (active.kind) {
			case 'intro':
				return t('player.segment.intro');
			case 'recap':
				return t('player.segment.recap');
			case 'credits':
				return t('player.segment.credits');
			case 'preview':
				return t('player.segment.preview');
			default:
				return t('player.segment.other');
		}
	});
</script>

{#if active}
	<button
		type="button"
		class="absolute right-6 bottom-28 z-20 flex items-center gap-2 rounded-xl border border-white/30 bg-black/70 px-5 py-3 font-semibold text-white shadow-2xl backdrop-blur transition-colors hover:border-accent hover:bg-accent hover:text-accent-ink"
		onclick={() => (next ? next() : onseek(active.end_ms))}
	>
		<SkipForward size={18} />{label}
	</button>
{/if}
