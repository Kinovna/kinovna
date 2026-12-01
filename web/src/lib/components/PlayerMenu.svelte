<script lang="ts" generics="T">
	import { Check } from '@lucide/svelte';
	import type { Component, Snippet } from 'svelte';
	import { playerMenu } from '#lib/player-menu.svelte.ts';

	/** Pop-up picker (player tracks and versions); the default trigger is an icon button. */
	let {
		icon: Icon,
		title,
		options,
		selected,
		highlight = false,
		placement = 'up',
		onchoose,
		footer,
		trigger
	}: {
		icon: Component<{ size?: number }>;
		title: string;
		/** hint = second, smaller line (size, quality…). */
		options: { value: T; label: string; hint?: string }[];
		selected: T;
		/** Accent colour on the button (e.g. subtitles are on). */
		highlight?: boolean;
		placement?: 'up' | 'down';
		onchoose: (value: T) => void;
		/** Extra settings below the options (e.g. subtitle size). */
		footer?: Snippet;
		/** Own trigger instead of the icon button (receives the open state and the toggle). */
		trigger?: Snippet<[{ open: boolean; toggle: () => void }]>;
	} = $props();

	// identity of this menu instance, the label is only for debugging
	const id = Symbol('player-menu');
	let root: HTMLElement | null = null;
	let open = $derived(playerMenu.open === id);

	function toggle() {
		playerMenu.open = open ? null : id;
	}

	function close() {
		if (open) playerMenu.open = null;
	}

	function choose(value: T) {
		onchoose(value);
		close();
	}

	/** Clicks outside the menu close it. */
	function outside(event: PointerEvent) {
		if (open && root && !root.contains(event.target as Node)) close();
	}

	/**
	 * Places the open list relative to the window (fixed), so that no parent with
	 * `overflow: hidden` (the detail hero, the player) clips it. Aligned to the trigger's right
	 * edge, kept inside the window; follows scrolling and resizing.
	 */
	function place(list: HTMLElement) {
		const MARGIN = 8;
		function update() {
			if (!root) return;
			const anchor = root.getBoundingClientRect();
			const width = list.offsetWidth;
			const left = Math.min(Math.max(anchor.right - width, MARGIN), window.innerWidth - width - MARGIN);
			list.style.left = `${left}px`;
			if (placement === 'up') {
				list.style.top = '';
				list.style.bottom = `${window.innerHeight - anchor.top + MARGIN}px`;
				list.style.maxHeight = `${Math.max(anchor.top - 2 * MARGIN, 120)}px`;
			} else {
				list.style.bottom = '';
				list.style.top = `${anchor.bottom + MARGIN}px`;
				list.style.maxHeight = `${Math.max(window.innerHeight - anchor.bottom - 2 * MARGIN, 120)}px`;
			}
		}
		update();
		window.addEventListener('resize', update);
		window.addEventListener('scroll', update, { capture: true, passive: true });
		return () => {
			window.removeEventListener('resize', update);
			window.removeEventListener('scroll', update, { capture: true });
		};
	}

	/** Closing on unmount, so that the bar does not stay pinned by a vanished menu. */
	function track(node: HTMLElement) {
		root = node;
		return () => close();
	}
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && close()} onpointerdown={outside} />

<div class="relative" {@attach track}>
	{#if trigger}
		{@render trigger({ open, toggle })}
	{:else}
		<button class={['rounded-full p-2 hover:bg-white/10', highlight && 'text-accent']} onclick={toggle} aria-label={title} aria-expanded={open}>
			<Icon size={22} />
		</button>
	{/if}
	{#if open}
		<ul
			{@attach place}
			class="fixed z-50 min-w-56 overflow-y-auto rounded-xl border border-line bg-surface/95 p-1 text-sm text-text shadow-xl backdrop-blur"
		>
			<li class="px-3 pt-2 pb-1 text-xs font-semibold tracking-wide text-muted uppercase">{title}</li>
			{#each options as option, i (i)}
				<li>
					<button class="flex w-full items-center gap-2 rounded-lg px-3 py-2 text-left hover:bg-white/10" onclick={() => choose(option.value)}>
						<span class="w-4 shrink-0">{#if option.value === selected}<Check size={16} class="text-accent" />{/if}</span>
						<span class="flex min-w-0 flex-col">
							<span>{option.label}</span>
							{#if option.hint}<span class="text-xs text-muted">{option.hint}</span>{/if}
						</span>
					</button>
				</li>
			{/each}
			{#if footer}
				<li class="mt-1 border-t border-line px-3 pt-2 pb-2">{@render footer()}</li>
			{/if}
		</ul>
	{/if}
</div>
