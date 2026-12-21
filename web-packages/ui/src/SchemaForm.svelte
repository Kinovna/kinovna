<script lang="ts">
	import { t } from '@kinovna/core';
	import Field from './Field.svelte';
	import SelectField from './SelectField.svelte';
	import Switch from './Switch.svelte';
	import TextField from './TextField.svelte';

	/**
	 * Form generated from a JSON schema (settings groups, extension settings, transform configs).
	 * Secret properties (`writeOnly`) never show their value: empty input = keep the stored one.
	 */
	interface Property {
		type?: string;
		title?: string;
		description?: string;
		enum?: (string | number)[];
		format?: string;
		writeOnly?: boolean;
		minimum?: number;
		maximum?: number;
		maxLength?: number;
		default?: unknown;
		items?: { type?: string; enum?: (string | number)[] };
		/** The field starts a new section (heading and description above it). */
		'x-section'?: { title: string; description?: string };
		/** Shown only while the field `key` has one of `values` (e.g. the fields of the chosen provider). */
		'x-visible-if'?: { key: string; values: string[] };
		/** Display labels of `enum` values (same order). */
		'x-enum-labels'?: string[];
		/** Longer text: a multi-line field instead of a single line. */
		'x-multiline'?: boolean;
	}

	interface Schema {
		properties?: Record<string, Property>;
		'x-order'?: string[];
	}

	let {
		schema,
		values = $bindable({}),
		secrets = {},
		errors = {},
		disabled = false
	}: {
		schema: Schema;
		values?: Record<string, unknown>;
		/** Secret keys that already have a stored value. */
		secrets?: Record<string, boolean>;
		errors?: Record<string, string>;
		disabled?: boolean;
	} = $props();

	let keys = $derived(schema['x-order'] ?? Object.keys(schema.properties ?? {}));

	function toggle(key: string, option: string | number) {
		const current = Array.isArray(values[key]) ? (values[key] as (string | number)[]) : [];
		values[key] = current.includes(option) ? current.filter((v) => v !== option) : [...current, option];
	}

	function asText(value: unknown): string {
		return value == null ? '' : String(value);
	}

	/** Fields whose condition does not hold are hidden; their values stay and are saved. */
	function visible(key: string): boolean {
		const cond = schema.properties?.[key]?.['x-visible-if'];
		if (!cond) return true;
		const current = values[cond.key] ?? schema.properties?.[cond.key]?.default;
		return cond.values.includes(asText(current));
	}
</script>

<div class="flex flex-col gap-5">
	{#each keys.filter(visible) as key (key)}
		{@const prop = schema.properties?.[key] ?? {}}
		{@const label = prop.title ?? key}
		{@const error = errors[key]}
		{@const section = prop['x-section']}
		{#if section}
			<div class="mt-4 border-t border-line pt-5 first:mt-0 first:border-t-0 first:pt-0">
				<h3 class="text-base font-semibold text-text">{section.title}</h3>
				{#if section.description}<p class="mt-1 text-sm text-muted">{section.description}</p>{/if}
			</div>
		{/if}
		{#if prop.writeOnly}
			<TextField
				{label}
				hint={prop.description}
				{error}
				{disabled}
				type="password"
				autocomplete="new-password"
				data-1p-ignore
				data-lpignore="true"
				data-bwignore
				data-form-type="other"
				placeholder={secrets[key] ? t('schema.secretSet') : t('schema.secretNotSet')}
				bind:value={() => asText(values[key]), (v) => (values[key] = v)}
			/>
		{:else if prop.type === 'boolean'}
			<Switch
				label={label}
				hint={prop.description}
				{disabled}
				bind:checked={() => values[key] === true, (v) => (values[key] = v)}
			/>
		{:else if prop.type === 'string' && prop.enum}
			<SelectField
				{label}
				hint={prop.description}
				{error}
				{disabled}
				options={prop.enum.map((v, i) => ({ value: String(v), label: prop['x-enum-labels']?.[i] ?? String(v) }))}
				bind:value={() => asText(values[key]), (v) => (values[key] = v)}
			/>
		{:else if prop.type === 'integer' || prop.type === 'number'}
			<TextField
				{label}
				hint={prop.description}
				{error}
				{disabled}
				type="number"
				min={prop.minimum}
				max={prop.maximum}
				bind:value={() => asText(values[key]), (v) => (values[key] = v === '' || v == null ? null : Number(v))}
			/>
		{:else if prop.type === 'array' && prop.items?.enum}
			{@const selected = Array.isArray(values[key]) ? (values[key] as (string | number)[]) : []}
			<Field {label} hint={prop.description} {error} id="field-{key}">
				<div class="flex flex-wrap gap-2" id="field-{key}">
					{#each prop.items.enum as option (option)}
						{@const index = selected.indexOf(option)}
						<button
							type="button"
							{disabled}
							aria-pressed={index >= 0}
							class={[
								'rounded-lg border px-3 py-1.5 text-sm transition-colors',
								index >= 0 ? 'border-accent bg-accent/15 text-text' : 'border-line bg-surface-2 text-muted hover:text-text'
							]}
							onclick={() => toggle(key, option)}
						>
							{option}
							{#if index >= 0 && prop.items.type === 'string'}<span class="ml-1 text-xs text-accent">{index + 1}</span>{/if}
						</button>
					{/each}
				</div>
			</Field>
		{:else if prop.type === 'string' && prop['x-multiline']}
			<Field {label} hint={prop.description} {error} id="field-{key}">
				<textarea
					id="field-{key}"
					rows="4"
					{disabled}
					maxlength={prop.maxLength}
					aria-invalid={error ? true : undefined}
					class={[
						'w-full resize-y rounded-lg border bg-surface-2 p-3 text-sm text-text placeholder:text-faint',
						'focus:border-accent focus:outline-none focus:ring-2 focus:ring-accent/30',
						error ? 'border-danger' : 'border-line'
					]}
					bind:value={() => asText(values[key]), (v) => (values[key] = v)}
				></textarea>
			</Field>
		{:else if prop.type === 'object'}
			<Field {label} hint={prop.description} {error} id="field-{key}">
				<textarea
					id="field-{key}"
					rows="6"
					{disabled}
					class="w-full rounded-lg border border-line bg-surface-2 p-3 font-mono text-xs text-text focus:border-accent focus:outline-none"
					value={JSON.stringify(values[key] ?? {}, null, 2)}
					onchange={(e) => {
						try {
							values[key] = JSON.parse(e.currentTarget.value);
						} catch {
							// invalid JSON stays in the textarea; the server reports the error on save
						}
					}}
				></textarea>
			</Field>
		{:else}
			<TextField
				{label}
				hint={prop.description}
				{error}
				{disabled}
				type={prop.format === 'uri' ? 'url' : 'text'}
				class={prop.format?.startsWith('x-') ? 'font-mono' : undefined}
				bind:value={() => asText(values[key]), (v) => (values[key] = v)}
			/>
		{/if}
	{/each}
</div>
