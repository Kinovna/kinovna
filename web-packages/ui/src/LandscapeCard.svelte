<script lang="ts">
	import { Film, Play, Tv } from '@lucide/svelte';
	import LockOverlay from './LockOverlay.svelte';
	import WatchState from './WatchState.svelte';

	/** 16:9 tile for "continue watching" style rows. `image` is a signed relative URL. */
	let {
		href,
		playHref = null,
		playLabel = '',
		title,
		subtitle,
		image,
		kind = 'movie',
		progress = null,
		watched = false,
		badge = null,
		locked = false
	}: {
		href: string;
		/** Shows a play button over the image. */
		playHref?: string | null;
		playLabel?: string;
		title: string;
		subtitle?: string;
		image?: string | null;
		kind?: string;
		progress?: number | null;
		watched?: boolean;
		badge?: string | null;
		/** Locked by the profile's parental lock: blurred image with a lock. */
		locked?: boolean;
	} = $props();

	let src = $derived(image ? `${image}&w=800` : null);
</script>

<div class="group relative flex w-72 shrink-0 flex-col gap-2">
	<a
		{href}
		class="relative aspect-video overflow-hidden rounded-xl border border-line bg-surface-2 shadow-lg transition-all duration-200 outline-none group-hover:border-accent/60 focus-visible:ring-2 focus-visible:ring-accent"
	>
		{#if src}
			<img {src} alt="" loading="lazy" class={['size-full object-cover', { 'scale-110 blur-xl': locked }]} />
		{:else}
			<div class="flex size-full items-center justify-center text-faint">
				{#if kind === 'movie'}<Film size={36} />{:else}<Tv size={36} />{/if}
			</div>
		{/if}
		<WatchState {progress} {watched} {badge} />
		{#if locked}<LockOverlay />{/if}
	</a>
	{#if playHref}
		<a
			href={playHref}
			aria-label={playLabel}
			class="absolute top-[calc((18rem*9/16)/2)] left-1/2 flex size-12 -translate-x-1/2 -translate-y-1/2 items-center justify-center rounded-full bg-black/60 text-text opacity-0 backdrop-blur transition-opacity group-hover:opacity-100 focus-visible:opacity-100"
		>
			<Play size={22} class="fill-current" />
		</a>
	{/if}
	<a {href} class="px-0.5">
		<p class="truncate text-sm font-medium text-text group-hover:text-accent">{title}</p>
		{#if subtitle}<p class="truncate text-xs text-muted">{subtitle}</p>{/if}
	</a>
</div>
