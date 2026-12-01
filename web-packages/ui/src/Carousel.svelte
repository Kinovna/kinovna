<script lang="ts">
	import { ChevronLeft, ChevronRight } from '@lucide/svelte';
	import type { Snippet } from 'svelte';
	import type { ClassValue } from 'svelte/elements';

	/**
	 * Horizontal carousel without a scrollbar: arrows on hover move by a page and snap to cards,
	 * edges fade out where more content continues. Touch and touchpads keep swiping.
	 */
	let {
		children,
		label,
		previousLabel,
		nextLabel,
		class: className
	}: {
		children: Snippet;
		/** Accessible name of the carousel (e.g. the row title). */
		label: string;
		previousLabel: string;
		nextLabel: string;
		/** Extra classes of the track (spacing, bleeding into page padding…). */
		class?: ClassValue;
	} = $props();

	// not reactive: the attachment sets it, reading it there must not re-run the attachment
	let track: HTMLElement | null = null;
	let canPrev = $state(false);
	let canNext = $state(false);

	function update() {
		if (!track) return;
		canPrev = track.scrollLeft > 4;
		canNext = track.scrollLeft + track.clientWidth < track.scrollWidth - 4;
	}

	/**
	 * Watches size changes of the track and its cards (window resize, images, cards added later).
	 * Writes no state itself: the observer reports the initial size right after `observe`.
	 */
	function observe(node: HTMLElement) {
		track = node;
		const resize = new ResizeObserver(update);
		const watch = (children: Iterable<Node>) => {
			for (const child of children) if (child instanceof Element) resize.observe(child);
		};
		resize.observe(node);
		watch(node.children);
		const added = new MutationObserver((records) => {
			for (const r of records) watch(r.addedNodes);
			update();
		});
		added.observe(node, { childList: true });
		return () => {
			resize.disconnect();
			added.disconnect();
			track = null;
		};
	}

	function move(direction: -1 | 1) {
		if (!track) return;
		track.scrollBy({ left: direction * track.clientWidth * 0.85, behavior: 'smooth' });
	}

	/** Fades the edges where the row continues. */
	let mask = $derived(
		`linear-gradient(to right, ${canPrev ? 'transparent, black 4rem' : 'black'}, ${canNext ? 'black calc(100% - 4rem), transparent' : 'black'})`
	);
</script>

{#snippet arrow(direction: -1 | 1, label: string, side: string)}
	<button
		class={[
			'absolute top-[42%] z-10 flex size-11 -translate-y-1/2 items-center justify-center rounded-full border border-line bg-surface/90 text-text opacity-0 shadow-xl backdrop-blur transition-opacity group-hover/carousel:opacity-100 hover:bg-surface-2 focus-visible:opacity-100',
			side
		]}
		aria-label={label}
		onclick={() => move(direction)}
	>
		{#if direction < 0}<ChevronLeft size={22} />{:else}<ChevronRight size={22} />{/if}
	</button>
{/snippet}

<div class="group/carousel relative" role="region" aria-roledescription="carousel" aria-label={label}>
	<div
		{@attach observe}
		onscroll={update}
		class={[
			'flex snap-x snap-mandatory gap-4 overflow-x-auto scroll-smooth pb-3 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden [&>*]:snap-start',
			className
		]}
		style:mask-image={mask}
		style:-webkit-mask-image={mask}
	>
		{@render children()}
	</div>
	{#if canPrev}{@render arrow(-1, previousLabel, 'left-2')}{/if}
	{#if canNext}{@render arrow(1, nextLabel, 'right-2')}{/if}
</div>
