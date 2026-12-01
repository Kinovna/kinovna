<script lang="ts">
	import type { Snippet } from 'svelte';

	let {
		tone = 'neutral',
		children
	}: { tone?: 'neutral' | 'accent' | 'success' | 'danger' | 'info'; children: Snippet } = $props();
</script>

<span
	class={[
		'inline-flex items-center gap-1 rounded-md border px-1.5 py-0.5 text-xs font-semibold tracking-wide whitespace-nowrap',
		{
			'border-line bg-surface-2 text-muted': tone === 'neutral',
			'border-accent/40 bg-accent/10 text-accent': tone === 'accent',
			'border-success/40 bg-success/10 text-success': tone === 'success',
			'border-danger/40 bg-danger/10 text-danger': tone === 'danger',
			'border-info/40 bg-info/10 text-info': tone === 'info'
		}
	]}
>
	{@render children()}
</span>
