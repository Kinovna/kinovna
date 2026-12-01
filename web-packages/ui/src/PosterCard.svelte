<script lang="ts">
	import { Film, Tv } from '@lucide/svelte';
	import MediaBadges from './MediaBadges.svelte';
	import LockOverlay from './LockOverlay.svelte';
	import WatchState from './WatchState.svelte';

	/** Poster tile for library grids. `poster` is a signed relative URL from the API. */
	let {
		href,
		title,
		subtitle,
		poster,
		kind = 'movie',
		badges = [],
		dimmed = false,
		progress = null,
		watched = false,
		unwatched = null,
		badge = null,
		locked = false
	}: {
		href: string;
		title: string;
		subtitle?: string;
		poster?: string | null;
		kind?: string;
		badges?: string[];
		dimmed?: boolean;
		/** 0–1 for a started title. */
		progress?: number | null;
		watched?: boolean;
		/** Unwatched episodes of a series. */
		unwatched?: number | null;
		/** Free text badge (e.g. from an extension's home block). */
		badge?: string | null;
		/** Locked by the profile's parental lock: blurred image with a lock. */
		locked?: boolean;
	} = $props();

	let src = $derived(poster ? `${poster}&w=400` : null);
</script>

<a {href} class={['group flex flex-col gap-2 outline-none', { 'opacity-50': dimmed }]}>
	<div
		class="relative aspect-[2/3] overflow-hidden rounded-xl border border-line bg-surface-2 shadow-lg transition-all duration-200 group-hover:-translate-y-1 group-hover:border-accent/60 group-hover:shadow-accent/10 group-focus-visible:ring-2 group-focus-visible:ring-accent"
	>
		{#if src}
			<img {src} alt="" loading="lazy" class={['size-full object-cover', { 'scale-110 blur-xl': locked }]} />
		{:else}
			<div class="flex size-full flex-col items-center justify-center gap-3 p-4 text-center text-faint">
				{#if kind === 'series'}<Tv size={36} />{:else}<Film size={36} />{/if}
				<span class="line-clamp-3 text-sm font-medium text-muted">{title}</span>
			</div>
		{/if}
		<WatchState {progress} {watched} {unwatched} {badge} />
		{#if locked}<LockOverlay />{/if}
		{#if badges.length > 0}
			<div class="absolute inset-x-0 bottom-0 bg-gradient-to-t from-black/90 to-transparent p-2 pt-8">
				<MediaBadges badges={badges.slice(0, 3)} />
			</div>
		{/if}
	</div>
	<div class="px-0.5">
		<p class="truncate text-sm font-medium text-text group-hover:text-accent">{title}</p>
		{#if subtitle}<p class="truncate text-xs text-muted">{subtitle}</p>{/if}
	</div>
</a>
