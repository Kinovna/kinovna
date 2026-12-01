<script lang="ts">
	interface Tab {
		id: string;
		label: string;
	}

	let { tabs, active = $bindable() }: { tabs: Tab[]; active: string } = $props();
</script>

<!-- the base line is an inset shadow: the active underline lies on it without overflowing (no scrollbar) -->
<div
	class="mb-6 flex gap-1 overflow-x-auto overflow-y-hidden shadow-[inset_0_-1px_0_var(--color-line)] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
	role="tablist"
>
	{#each tabs as tab (tab.id)}
		<button
			type="button"
			role="tab"
			aria-selected={active === tab.id}
			class={[
				'border-b-2 px-4 py-2.5 text-sm font-medium whitespace-nowrap transition-colors',
				active === tab.id ? 'border-accent text-text' : 'border-transparent text-muted hover:text-text'
			]}
			onclick={() => (active = tab.id)}
		>
			{tab.label}
		</button>
	{/each}
</div>
