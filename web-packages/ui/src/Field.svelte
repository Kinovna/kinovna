<script lang="ts">
	import type { Snippet } from 'svelte';

	/** Label, hint and error around any form control. */
	let {
		label,
		hint,
		error,
		id,
		children
	}: { label?: string; hint?: string; error?: string; id: string; children: Snippet } = $props();
</script>

<div class="flex flex-col gap-1.5">
	{#if label}
		<label for={id} class="text-sm font-medium text-text">{label}</label>
	{/if}
	{@render children()}
	{#if error}
		<p class="text-sm text-danger" id="{id}-error">{error}</p>
	{:else if hint}
		<p class="text-sm text-muted">{hint}</p>
	{/if}
</div>
