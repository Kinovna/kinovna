<script lang="ts">
	import type { HTMLInputAttributes } from 'svelte/elements';
	import Field from './Field.svelte';

	interface Props extends Omit<HTMLInputAttributes, 'value'> {
		label?: string;
		hint?: string;
		error?: string;
		value?: string | number | null;
	}

	const uid = $props.id();
	let { label, hint, error, value = $bindable(''), id: idProp, class: className, ...rest }: Props = $props();
	let id = $derived(idProp ?? uid);
</script>

<Field {label} {hint} {error} {id}>
	<input
		{id}
		bind:value
		aria-invalid={error ? true : undefined}
		aria-describedby={error ? `${id}-error` : undefined}
		class={[
			'h-10 w-full rounded-lg border bg-surface-2 px-3 text-sm text-text placeholder:text-faint',
			'focus:border-accent focus:outline-none focus:ring-2 focus:ring-accent/30',
			error ? 'border-danger' : 'border-line',
			className
		]}
		{...rest}
	/>
</Field>
