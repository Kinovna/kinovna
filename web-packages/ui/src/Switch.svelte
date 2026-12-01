<script lang="ts">
	const uid = $props.id();
	let {
		checked = $bindable(false),
		label,
		hint,
		disabled = false,
		id = uid,
		onchange
	}: {
		checked?: boolean;
		label: string;
		hint?: string;
		disabled?: boolean;
		id?: string;
		onchange?: (checked: boolean) => void;
	} = $props();
</script>

<label for={id} class={['flex items-start gap-3', disabled ? 'opacity-50' : 'cursor-pointer']}>
	<span class="relative mt-0.5 inline-flex shrink-0">
		<input
			{id}
			type="checkbox"
			role="switch"
			bind:checked
			{disabled}
			class="peer sr-only"
			onchange={() => onchange?.(checked)}
		/>
		<span
			class="h-6 w-11 rounded-full border border-line bg-surface-3 transition-colors peer-checked:border-accent peer-checked:bg-accent peer-focus-visible:outline-2 peer-focus-visible:outline-accent"
		></span>
		<span
			class="absolute top-1 left-1 size-4 rounded-full bg-text transition-transform peer-checked:translate-x-5 peer-checked:bg-accent-ink"
		></span>
	</span>
	<span class="flex flex-col">
		<span class="text-sm font-medium text-text">{label}</span>
		{#if hint}<span class="text-sm text-muted">{hint}</span>{/if}
	</span>
</label>
