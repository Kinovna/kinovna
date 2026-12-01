<script lang="ts">
	import { copyText } from '#lib/clipboard.ts';
	import { pluginPages } from '#lib/plugin-pages.svelte.ts';
	import { t } from '@kinovna/core';
	import { toast } from '@kinovna/ui';
	import { Copy, FolderOpen } from '@lucide/svelte';

	/**
	 * Full server path of a file (`/media/MEDIA3/Movies/...`) for the administrator:
	 * copy it and open it in the file manager (the folder containing the file, file highlighted).
	 */
	let {
		fullPath,
		rootId = null,
		relPath = null,
		class: className = ''
	}: {
		fullPath: string;
		rootId?: string | null;
		/** Path within the storage (for opening in the file manager). */
		relPath?: string | null;
		class?: string;
	} = $props();

	let filesHref = $derived(rootId && relPath ? pluginPages.fileManagerHref(rootId, relPath) : null);

	async function copy() {
		try {
			await copyText(fullPath);
			toast.success(t('common.pathCopied'));
		} catch {
			toast.error(t('errors.unknown'));
		}
	}
</script>

<span class={['flex min-w-0 items-center gap-1', className]}>
	<span class="min-w-0 flex-1 truncate font-mono text-xs text-muted" title={fullPath}>{fullPath}</span>
	<button class="shrink-0 rounded p-1 text-faint hover:bg-surface-3 hover:text-text" title={t('common.copyPath')} aria-label={t('common.copyPath')} onclick={copy}>
		<Copy size={13} />
	</button>
	{#if filesHref}
		<a class="shrink-0 rounded p-1 text-faint hover:bg-surface-3 hover:text-accent" href={filesHref} title={t('common.openInFiles')} aria-label={t('common.openInFiles')}>
			<FolderOpen size={13} />
		</a>
	{/if}
</span>
