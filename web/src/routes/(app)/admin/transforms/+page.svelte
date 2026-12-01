<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import {
		Badge,
		Button,
		Card,
		Dialog,
		EmptyState,
		MediaBadges,
		PageHeader,
		SchemaForm,
		SelectField,
		Spinner,
		Switch,
		TextField,
		confirm,
		toast
	} from '@kinovna/ui';
	import { CircleCheck, CircleX, Pencil, Plus, ShieldEllipsis, Trash2 } from '@lucide/svelte';

	type Rule = Schemas['RuleDto'];


	let transforms = $state.raw<Schemas['TransformInfo'][]>([]);
	let rules = $state.raw<Rule[] | null>(null);
	let roots = $state.raw<Schemas['RootDto'][]>([]);

	let editing = $state<Rule | null>(null);
	let ruleOpen = $state(false);
	let form = $state({
		name: '',
		transform_id: '',
		scope: 'global' as Schemas['RuleScopeDto'],
		scope_value: '',
		priority: '0',
		auto_detect: false,
		enabled: true
	});
	let config = $state<Record<string, unknown>>({});
	let busy = $state(false);

	let testForm = $state({ root_id: '', rel_path: '', rule_id: '' });
	let testing = $state(false);
	let result = $state.raw<Schemas['TransformTestResult'] | null>(null);

	async function load() {
		try {
			[transforms, rules, roots] = await Promise.all([
				unwrap(session.client.GET('/api/v1/admin/transforms')),
				unwrap(session.client.GET('/api/v1/admin/transforms/rules')),
				unwrap(session.client.GET('/api/v1/admin/roots'))
			]);
			testForm.root_id ||= roots[0]?.id ?? '';
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}
	load();

	let schema = $derived(transforms.find((tr) => tr.id === form.transform_id)?.schema);

	function openRule(rule: Rule | null) {
		editing = rule;
		form = {
			name: rule?.name ?? '',
			transform_id: rule?.transform_id ?? transforms[0]?.id ?? '',
			scope: rule?.scope ?? 'global',
			scope_value: rule?.scope_value ?? '',
			priority: String(rule?.priority ?? 0),
			auto_detect: rule?.auto_detect ?? false,
			enabled: rule?.enabled ?? true
		};
		config = {};
		ruleOpen = true;
	}

	async function saveRule() {
		busy = true;
		const hasConfig = Object.values(config).some((v) => v !== '' && v != null);
		const body: Schemas['RuleInput'] = {
			name: form.name,
			transform_id: form.transform_id,
			scope: form.scope,
			scope_value: form.scope === 'global' ? null : form.scope_value,
			priority: Number(form.priority) || 0,
			auto_detect: form.auto_detect,
			enabled: form.enabled,
			config: hasConfig || !editing ? $state.snapshot(config) : null
		};
		try {
			if (editing) {
				await unwrap(session.client.PUT('/api/v1/admin/transforms/rules/{id}', { params: { path: { id: editing.id } }, body }));
			} else {
				await unwrap(session.client.POST('/api/v1/admin/transforms/rules', { body }));
			}
			ruleOpen = false;
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}

	async function removeRule(rule: Rule) {
		const ok = await confirm({
			title: t('common.delete'),
			message: t('transforms.deleteConfirm', { name: rule.name }),
			confirmLabel: t('common.delete'),
			danger: true
		});
		if (!ok) return;
		try {
			await unwrap(session.client.DELETE('/api/v1/admin/transforms/rules/{id}', { params: { path: { id: rule.id } } }));
			await load();
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	async function runTest(event: SubmitEvent) {
		event.preventDefault();
		testing = true;
		result = null;
		try {
			result = await unwrap(
				session.client.POST('/api/v1/admin/transforms/test', {
					body: { root_id: testForm.root_id, rel_path: testForm.rel_path.trim(), rule_id: testForm.rule_id || null }
				})
			);
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			testing = false;
		}
	}

	function scopeLabel(rule: Rule) {
		if (rule.scope === 'global') return t('transforms.scopeGlobal');
		if (rule.scope === 'root') return roots.find((r) => r.id === rule.scope_value)?.name ?? rule.scope_value;
		return rule.scope_value;
	}
</script>

<svelte:head><title>{t('transforms.title')} · {session.serverName}</title></svelte:head>

<PageHeader title={t('transforms.title')} description={t('transforms.description')}>
	{#snippet actions()}
		<Button variant="primary" disabled={transforms.length === 0} onclick={() => openRule(null)}>
			{#snippet icon()}<Plus size={18} />{/snippet}
			{t('transforms.addRule')}
		</Button>
	{/snippet}
</PageHeader>

<div class="grid gap-6 xl:grid-cols-3">
	<div class="flex flex-col gap-6 xl:col-span-2">
		<Card title={t('transforms.rules')}>
			{#if rules === null}
				<div class="flex justify-center py-8 text-accent"><Spinner /></div>
			{:else if rules.length === 0}
				<EmptyState title={t('transforms.noRules')}>
					{#snippet icon()}<ShieldEllipsis size={36} />{/snippet}
				</EmptyState>
			{:else}
				<ul class="flex flex-col divide-y divide-line">
					{#each rules as rule (rule.id)}
						<li class={['flex items-center gap-4 py-3', { 'opacity-50': !rule.enabled }]}>
							<div class="min-w-0 flex-1">
								<p class="font-medium text-text">{rule.name}</p>
								<p class="text-sm text-muted">{rule.transform_id} · {scopeLabel(rule)} · {t('transforms.priority')} {rule.priority}</p>
							</div>
							{#if rule.auto_detect}<Badge tone="info">{t('transforms.autoDetect')}</Badge>{/if}
							<Button size="sm" variant="ghost" aria-label={t('common.edit')} onclick={() => openRule(rule)}>
								{#snippet icon()}<Pencil size={16} />{/snippet}
							</Button>
							<Button size="sm" variant="ghost" aria-label={t('common.delete')} onclick={() => removeRule(rule)}>
								{#snippet icon()}<Trash2 size={16} />{/snippet}
							</Button>
						</li>
					{/each}
				</ul>
			{/if}
		</Card>

		<Card title={t('transforms.test')}>
			<form class="grid gap-4 md:grid-cols-3" onsubmit={runTest}>
				<SelectField label={t('sources.root')} options={roots.map((r) => ({ value: r.id, label: r.name }))} bind:value={testForm.root_id} />
				<TextField label={t('transforms.testFile')} placeholder="Movies/movie.mkv" bind:value={testForm.rel_path} required />
				<SelectField
					label={t('transforms.rules')}
					options={[{ value: '', label: t('sources.transformAuto') }, ...(rules ?? []).map((r) => ({ value: r.id, label: r.name }))]}
					bind:value={testForm.rule_id}
				/>
				<div class="md:col-span-3"><Button type="submit" loading={testing}>{t('common.test')}</Button></div>
			</form>
			{#if result}
				<div class={['mt-5 rounded-xl border p-4', result.ok ? 'border-success/40' : 'border-danger/40']}>
					<p class={['flex items-center gap-2 font-medium', result.ok ? 'text-success' : 'text-danger']}>
						{#if result.ok}<CircleCheck size={18} />{t('transforms.testOk')}{:else}<CircleX size={18} />{t('transforms.testFailed')}{/if}
					</p>
					{#if result.error}<p class="mt-1 text-sm text-danger">{result.error}</p>{/if}
					<p class="mt-2 text-sm text-muted">
						{t('item.transform')}: {result.transform_id ?? t('common.none')} · {t('item.size')}: {formatBytes(result.size)} ·
						{t('transforms.plainSize')}: {formatBytes(result.plain_size)}
					</p>
					{#if result.container}<p class="text-sm text-muted">{t('item.container')}: {result.container.toUpperCase()}</p>{/if}
					<div class="mt-2"><MediaBadges badges={result.badges} /></div>
				</div>
			{/if}
		</Card>
	</div>

	<Card title={t('transforms.available')}>
		<ul class="flex flex-col gap-2">
			{#each transforms as tr (tr.id)}
				<li class="rounded-lg bg-surface-2 px-3 py-2 font-mono text-sm text-text">{tr.id}</li>
			{/each}
		</ul>
	</Card>
</div>

<Dialog bind:open={ruleOpen} title={editing ? t('transforms.editRule') : t('transforms.addRule')} size="lg">
	<div class="flex flex-col gap-4">
		<TextField label={t('transforms.ruleName')} bind:value={form.name} required />
		<div class="grid gap-4 sm:grid-cols-2">
			<SelectField
				label={t('transforms.transform')}
				options={transforms.map((tr) => ({ value: tr.id, label: tr.id }))}
				bind:value={() => form.transform_id, (v) => ((form.transform_id = v), (config = {}))}
			/>
			<TextField label={t('transforms.priority')} type="number" bind:value={form.priority} />
		</div>
		<div class="grid gap-4 sm:grid-cols-2">
			<SelectField
				label={t('transforms.scope')}
				options={[
					{ value: 'global', label: t('transforms.scopeGlobal') },
					{ value: 'root', label: t('transforms.scopeRoot') },
					{ value: 'http_domain', label: t('transforms.scopeDomain') }
				]}
				bind:value={form.scope}
			/>
			{#if form.scope === 'root'}
				<SelectField label={t('transforms.scopeRoot')} options={roots.map((r) => ({ value: r.id, label: r.name }))} bind:value={form.scope_value} />
			{:else if form.scope === 'http_domain'}
				<TextField label={t('transforms.domain')} placeholder="cdn.example.com" bind:value={form.scope_value} />
			{/if}
		</div>
		<Switch label={t('transforms.autoDetect')} hint={t('transforms.autoDetectHint')} bind:checked={form.auto_detect} />
		<Switch label={t('transforms.enabled')} bind:checked={form.enabled} />
		{#if schema}
			<div class="rounded-xl border border-line p-4">
				<p class="mb-3 text-sm font-medium">{t('transforms.config')}</p>
				{#if editing}<p class="mb-3 text-sm text-muted">{t('transforms.configKeep')}</p>{/if}
				<SchemaForm schema={schema as never} bind:values={config} />
			</div>
		{/if}
	</div>
	{#snippet actions()}
		<Button variant="ghost" onclick={() => (ruleOpen = false)}>{t('common.cancel')}</Button>
		<Button variant="primary" loading={busy} onclick={saveRule}>{t('common.save')}</Button>
	{/snippet}
</Dialog>
