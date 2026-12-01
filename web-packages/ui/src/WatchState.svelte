<script lang="ts">
	import { Check } from '@lucide/svelte';

	/** Watch-state overlay shared by poster and landscape cards. */
	let {
		progress = null,
		watched = false,
		unwatched = null,
		badge = null
	}: {
		progress?: number | null;
		watched?: boolean;
		unwatched?: number | null;
		badge?: string | null;
	} = $props();
</script>

<div class="absolute top-2 right-2 flex gap-1">
	{#if badge}
		<span class="rounded-full bg-black/75 px-2 py-0.5 text-xs font-semibold text-text backdrop-blur">{badge}</span>
	{/if}
	{#if watched}
		<span class="flex size-6 items-center justify-center rounded-full bg-accent text-accent-ink shadow"><Check size={14} strokeWidth={3} /></span>
	{:else if unwatched}
		<span class="flex h-6 min-w-6 items-center justify-center rounded-full bg-accent px-1.5 text-xs font-bold text-accent-ink shadow">{unwatched}</span>
	{/if}
</div>
{#if progress && progress > 0 && !watched}
	<div class="absolute inset-x-0 bottom-0 z-10 h-1 bg-black/60">
		<div class="h-full bg-accent" style:width="{Math.round(progress * 100)}%"></div>
	</div>
{/if}
