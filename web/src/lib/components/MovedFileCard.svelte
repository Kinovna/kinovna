<script lang="ts">
	import { session } from '#lib/session.ts';
	import { errorMessage, formatBytes, t, unwrap, type Schemas } from '@kinovna/core';
	import { Button, toast } from '@kinovna/ui';
	import { ArrowRight, Ban, FileSymlink } from '@lucide/svelte';

	type Pending = Schemas['PendingDto'];

	/** A found file that is most likely a moved library file: confirm to update its path. */
	let {
		file,
		onchange,
		ondismiss
	}: { file: Pending & { moved_file: NonNullable<Pending['moved_file']> }; onchange: () => void; ondismiss: () => void } =
		$props();

	let busy = $state(false);

	async function relink() {
		busy = true;
		try {
			await unwrap(
				session.client.POST('/api/v1/admin/files/{id}/relink', {
					params: { path: { id: file.moved_file.file_id } },
					body: { type: 'local', root_id: file.root_id, rel_path: file.rel_path }
				})
			);
			toast.success(t('pending.moved.relinked'));
			onchange();
		} catch (e) {
			toast.error(errorMessage(e));
		} finally {
			busy = false;
		}
	}
</script>

<article class="flex flex-col gap-3 rounded-2xl border border-accent/40 bg-surface p-4">
	<div class="flex items-center gap-2">
		<FileSymlink size={18} class="shrink-0 text-accent" />
		<a class="min-w-0 truncate font-semibold text-text hover:text-accent" href={`/items/${file.moved_file.item_id}`}>
			{t('pending.moved.of', { title: file.moved_file.item_title })}
		</a>
		<span class="ml-auto shrink-0 text-xs text-faint">{formatBytes(file.size)}</span>
	</div>
	<div class="grid grid-cols-[auto_1fr] items-center gap-x-3 gap-y-1 font-mono text-xs">
		<span class="text-faint">{t('pending.moved.from')}</span>
		<span class="truncate text-muted line-through" title={file.moved_file.old_path ?? ''}>{file.moved_file.old_path}</span>
		<span class="text-faint"><ArrowRight size={12} /></span>
		<span class="truncate text-text" title={file.rel_path}>{file.root_name} / {file.rel_path}</span>
	</div>
	<div class="flex flex-wrap gap-2">
		<Button size="sm" variant="primary" loading={busy} onclick={relink}>
			{#snippet icon()}<FileSymlink size={16} />{/snippet}
			{t('pending.moved.relink')}
		</Button>
		<Button size="sm" variant="ghost" disabled={busy} onclick={ondismiss}>
			{#snippet icon()}<Ban size={16} />{/snippet}
			{t('pending.dismiss')}
		</Button>
	</div>
</article>
