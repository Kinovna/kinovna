<script lang="ts">
	import type { HTMLSelectAttributes } from 'svelte/elements';
	import Field from './Field.svelte';

	interface Option {
		value: string;
		label: string;
	}

	interface Props extends Omit<HTMLSelectAttributes, 'value'> {
		label?: string;
		hint?: string;
		error?: string;
		options: Option[];
		value?: string;
	}

	const uid = $props.id();
	let { label, hint, error, options, value = $bindable(''), id: idProp, class: className, ...rest }: Props = $props();
	let id = $derived(idProp ?? uid);
</script>

<Field {label} {hint} {error} {id}>
	<select
		{id}
		bind:value
		class={[
			'h-10 w-full rounded-lg border bg-surface-2 px-3 text-sm text-text',
			'focus:border-accent focus:outline-none focus:ring-2 focus:ring-accent/30',
			error ? 'border-danger' : 'border-line',
			className
		]}
		{...rest}
	>
		{#each options as option (option.value)}
			<option value={option.value}>{option.label}</option>
		{/each}
	</select>
</Field>
