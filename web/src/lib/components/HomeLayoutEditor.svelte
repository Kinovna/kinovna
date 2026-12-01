<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, Spinner, toast } from '@kinovna/ui';
	import { ArrowDown, ArrowUp, Eye, EyeOff, RotateCcw } from '@lucide/svelte';
	import { invalidate } from '$app/navigation';

	/** Order and visibility of the user's home screen rows (saved on the server, per user). */
	type Block = Schemas['HomeLayoutBlockDto'];

	let blocks = $state<Block[] | null>(null);
	let saving = $state(false);
	let dirty = $state(false);

	async function load() {
		try {
			blocks = await unwrap(session.client.GET('/api/v1/me/home-layout'));
			dirty = false;
		} catch (e) {
			toast.error(errorMessage(e));
		}
	}

	function init(_node: HTMLElement) {
		void load();
	}

	function move(index: number, step: -1 | 1) {
		if (!blocks) return;
		const target = index + step;
		if (target < 0 || target >= blocks.length) return;
		[blocks[index], blocks[target]] = [blocks[target], blocks[index]];
		dirty = true;
	}

	function toggle(block: Block) {
		block.hidden = !block.hidden;
		dirty = true;
	}

	async function save(layout: Schemas['HomeLayout']) {
		saving = true;
		try {
			await unwrap(session.client.PUT('/api/v1/me/home-layout', { body: layout }));
			await invalidate('kinovna:home');
			await load();
			toast.success(t('homeLayout.saved'));
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			saving = false;
		}
	}

	const saveCurrent = () =>
		blocks && save({ order: blocks.map((b) => b.id), hidden: blocks.filter((b) => b.hidden).map((b) => b.id) });
	const reset = () => save({ order: [], hidden: [] });
</script>

<div {@attach init}>
	{#if blocks === null}
		<div class="flex justify-center py-6"><Spinner /></div>
	{:else if blocks.length === 0}
		<p class="text-sm text-muted">{t('homeLayout.empty')}</p>
	{:else}
		<ul class="flex flex-col gap-1.5">
			{#each blocks as block, i (block.id)}
				<li class={['flex items-center gap-2 rounded-xl border border-line bg-surface-2 px-3 py-2', block.hidden && 'opacity-50']}>
					<span class="min-w-0 flex-1 truncate text-sm text-text">{block.title ?? block.id}</span>
					<Button size="sm" variant="ghost" disabled={i === 0} onclick={() => move(i, -1)} aria-label={t('homeLayout.up')}>
						{#snippet icon()}<ArrowUp size={16} />{/snippet}
					</Button>
					<Button size="sm" variant="ghost" disabled={i === blocks.length - 1} onclick={() => move(i, 1)} aria-label={t('homeLayout.down')}>
						{#snippet icon()}<ArrowDown size={16} />{/snippet}
					</Button>
					<Button
						size="sm"
						variant="ghost"
						onclick={() => toggle(block)}
						aria-label={block.hidden ? t('homeLayout.show') : t('homeLayout.hide')}
						title={block.hidden ? t('homeLayout.show') : t('homeLayout.hide')}
					>
						{#snippet icon()}{#if block.hidden}<EyeOff size={16} />{:else}<Eye size={16} />{/if}{/snippet}
					</Button>
				</li>
			{/each}
		</ul>
		<div class="mt-4 flex flex-wrap gap-2">
			<Button variant="primary" loading={saving} disabled={!dirty} onclick={saveCurrent}>{t('common.save')}</Button>
			<Button variant="ghost" disabled={saving} onclick={reset}>
				{#snippet icon()}<RotateCcw size={16} />{/snippet}
				{t('homeLayout.reset')}
			</Button>
		</div>
		<p class="mt-3 text-xs text-faint">{t('homeLayout.hint')}</p>
	{/if}
</div>
