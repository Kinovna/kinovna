<script lang="ts">
	import type { Snippet } from 'svelte';

	let {
		title,
		message,
		icon,
		children
	}: { title: string; message?: string; icon?: Snippet; children?: Snippet } = $props();
</script>

<div class="flex flex-col items-center justify-center gap-3 rounded-2xl border border-dashed border-line px-6 py-16 text-center">
	{#if icon}<div class="text-faint">{@render icon()}</div>{/if}
	<h3 class="text-base font-semibold text-text">{title}</h3>
	{#if message}<p class="max-w-md text-sm text-muted">{message}</p>{/if}
	{#if children}<div class="mt-2 flex gap-2">{@render children()}</div>{/if}
</div>
