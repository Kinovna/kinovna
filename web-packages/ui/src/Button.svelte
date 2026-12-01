<script lang="ts">
	import type { Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';
	import Spinner from './Spinner.svelte';

	interface Props extends HTMLButtonAttributes {
		variant?: 'primary' | 'secondary' | 'ghost' | 'danger';
		size?: 'sm' | 'md' | 'lg';
		loading?: boolean;
		/** Renders as a link when set. */
		href?: string;
		icon?: Snippet;
		children?: Snippet;
	}

	let {
		variant = 'secondary',
		size = 'md',
		loading = false,
		href,
		icon,
		children,
		class: className,
		disabled,
		type = 'button',
		...rest
	}: Props = $props();

	let classes = $derived([
		'inline-flex items-center justify-center gap-2 rounded-lg font-medium transition-colors select-none',
		'focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent',
		'disabled:cursor-not-allowed disabled:opacity-50',
		{
			'bg-accent text-accent-ink hover:bg-accent-strong': variant === 'primary',
			'bg-surface-2 text-text hover:bg-surface-3 border border-line': variant === 'secondary',
			'text-muted hover:bg-surface-2 hover:text-text': variant === 'ghost',
			'bg-danger/15 text-danger hover:bg-danger/25 border border-danger/30': variant === 'danger',
			'h-8 px-3 text-sm': size === 'sm',
			'h-10 px-4 text-sm': size === 'md',
			'h-12 px-6 text-base': size === 'lg'
		},
		className
	]);
</script>

{#if href}
	<a {href} class={classes}>
		{#if icon}{@render icon()}{/if}
		{@render children?.()}
	</a>
{:else}
	<button {type} class={classes} disabled={disabled || loading} {...rest}>
		{#if loading}
			<Spinner size={16} />
		{:else if icon}
			{@render icon()}
		{/if}
		{@render children?.()}
	</button>
{/if}
