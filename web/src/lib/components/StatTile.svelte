<script lang="ts">
	import type { Component } from 'svelte';

	/** One number of the server overview (optionally a link, or a button opening details). */
	let {
		label,
		value,
		icon: Icon,
		href = null,
		onclick = null,
		tone = 'default'
	}: {
		label: string;
		value: string;
		icon: Component<{ size?: number; class?: string }>;
		href?: string | null;
		onclick?: (() => void) | null;
		tone?: 'default' | 'warning';
	} = $props();

	let classes = $derived([
		'flex items-center gap-3 rounded-2xl border bg-surface p-4 transition-colors',
		tone === 'warning' ? 'border-accent/50' : 'border-line'
	]);
</script>

{#snippet content()}
	<div class={['flex size-10 shrink-0 items-center justify-center rounded-xl', tone === 'warning' ? 'bg-accent/15 text-accent' : 'bg-surface-2 text-muted']}>
		<Icon size={20} />
	</div>
	<div class="min-w-0">
		<p class="text-2xl leading-tight font-semibold text-text tabular-nums">{value}</p>
		<p class="truncate text-xs text-muted">{label}</p>
	</div>
{/snippet}

{#if href}
	<a {href} class={[classes, 'hover:border-accent']}>{@render content()}</a>
{:else if onclick}
	<button type="button" {onclick} class={[classes, 'cursor-pointer text-left hover:border-accent']}>{@render content()}</button>
{:else}
	<div class={classes}>{@render content()}</div>
{/if}
