<script lang="ts">
	import { languageName } from '#lib/languages.ts';
	import { t, type Schemas } from '@kinovna/core';
	import { Badge } from '@kinovna/ui';

	/** Subtitles and audio found next to a video file; `selected` holds the chosen `rel_path`s. */
	let {
		candidates,
		selected = $bindable([])
	}: { candidates: Schemas['ExternalCandidate'][]; selected?: string[] } = $props();

	function toggle(path: string) {
		selected = selected.includes(path) ? selected.filter((p) => p !== path) : [...selected, path];
	}
</script>

<div class="flex flex-col gap-2">
	{#each candidates as track (track.rel_path)}
		<label class="flex items-center gap-3 text-sm">
			<input
				type="checkbox"
				class="size-4 accent-[var(--color-accent)]"
				checked={selected.includes(track.rel_path)}
				onchange={() => toggle(track.rel_path)}
			/>
			<span class="truncate text-text">{track.rel_path.split('/').at(-1)}</span>
			<span class="text-muted">{languageName(track.language)}</span>
			{#if track.is_forced}<Badge tone="accent">{t('item.forced')}</Badge>{/if}
			{#if track.is_sdh}<Badge>{t('item.sdh')}</Badge>{/if}
		</label>
	{/each}
</div>
